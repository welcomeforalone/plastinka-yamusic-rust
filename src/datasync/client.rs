//! REST API Yandex DataSync (спека `docs/api/datasync.md`, §3). Работаем
//! только с контекстом `app` и одной базой `plastinka_stats`; `user` не
//! трогаем никогда. Заголовок `Authorization: OAuth …` уходит только на
//! `cloud-api.yandex.net`: токен не попадает в адрес, `Debug` и тексты ошибок.

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ETAG, HeaderValue, IF_MATCH};
use reqwest::{Method, StatusCode};
use serde_json::{Map, Value};

use super::error::SyncError;
use crate::net::{self, NetError};

/// Адрес баз нашего приложения в контексте `app`.
const DATABASES_URL: &str = "https://cloud-api.yandex.net/v1/data/app/databases";
/// База статистики (YandexMusicTime).
const STATS_DATABASE: &str = "plastinka_stats";
/// База общей истории прослушиваний (`docs/api/history-sync.md`).
const HISTORY_DATABASE: &str = "plastinka_history";
/// Снимок и любой ответ больше — не наши (1 МиБ).
pub const MAX_BODY: usize = 1024 * 1024;

/// Значение поля записи. DataSync знает и другие типы (`double`, `boolean`,
/// …): мы пишем и читаем только эти два.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    Str(String),
    Int(i64),
}

/// Запись коллекции: поля по порядку.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub collection: String,
    pub id: String,
    pub fields: Vec<(String, FieldValue)>,
}

impl Record {
    pub fn text(&self, field: &str) -> Option<&str> {
        match self.value(field)? {
            FieldValue::Str(text) => Some(text),
            FieldValue::Int(_) => None,
        }
    }

    pub fn int(&self, field: &str) -> Option<i64> {
        match self.value(field)? {
            FieldValue::Int(number) => Some(*number),
            FieldValue::Str(_) => None,
        }
    }

    fn value(&self, field: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value)
    }
}

/// Снимок базы: ревизия и все записи.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub revision: Option<u64>,
    pub records: Vec<Record>,
}

/// Одно изменение: записать запись целиком или удалить её.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Set(Record),
    Delete { collection: String, id: String },
}

/// Набор изменений с идентификатором: повтор с тем же `id` безопасен.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub id: String,
    pub changes: Vec<Change>,
}

impl Delta {
    /// Тело запроса `POST …/deltas`.
    pub fn to_json(&self) -> Value {
        let changes = self
            .changes
            .iter()
            .map(|change| match change {
                Change::Set(record) => {
                    let fields = record
                        .fields
                        .iter()
                        .map(|(name, value)| {
                            let mut item = Map::new();
                            item.insert("change_type".into(), Value::from("set"));
                            item.insert("field_id".into(), Value::from(name.as_str()));
                            item.insert("value".into(), value_json(value));
                            Value::Object(item)
                        })
                        .collect();
                    let mut item = Map::new();
                    item.insert("change_type".into(), Value::from("set"));
                    item.insert(
                        "collection_id".into(),
                        Value::from(record.collection.as_str()),
                    );
                    item.insert("record_id".into(), Value::from(record.id.as_str()));
                    item.insert("changes".into(), Value::Array(fields));
                    Value::Object(item)
                }
                Change::Delete { collection, id } => {
                    let mut item = Map::new();
                    item.insert("change_type".into(), Value::from("delete"));
                    item.insert("collection_id".into(), Value::from(collection.as_str()));
                    item.insert("record_id".into(), Value::from(id.as_str()));
                    Value::Object(item)
                }
            })
            .collect();
        let mut root = Map::new();
        root.insert("delta_id".into(), Value::from(self.id.as_str()));
        root.insert("changes".into(), Value::Array(changes));
        Value::Object(root)
    }
}

fn value_json(value: &FieldValue) -> Value {
    let mut item = Map::new();
    match value {
        FieldValue::Str(text) => {
            item.insert("type".into(), Value::from("string"));
            item.insert("string".into(), Value::from(text.as_str()));
        }
        FieldValue::Int(number) => {
            item.insert("type".into(), Value::from("integer"));
            item.insert("integer".into(), Value::from(*number));
        }
    }
    Value::Object(item)
}

/// Что умеет сеть. Настоящая реализация — [`RealDataSync`]; в тестах и в
/// отладочном хуке — поддельные.
#[allow(async_fn_in_trait)]
pub trait DataSyncTransport {
    /// Ревизия базы. `None` — базы нет (404).
    async fn info(&self, token: &str) -> Result<Option<u64>, SyncError>;
    /// Создаёт базу. «Уже есть» — не ошибка.
    async fn create(&self, token: &str) -> Result<(), SyncError>;
    /// Все записи. `NotFound` — базы нет.
    async fn snapshot(&self, token: &str) -> Result<Snapshot, SyncError>;
    /// Записывает изменения при ревизии `revision`. `Conflict` — ревизия
    /// устарела. Ответ — новая ревизия, если сервер её прислал.
    async fn push(
        &self,
        token: &str,
        revision: u64,
        delta: &Delta,
    ) -> Result<Option<u64>, SyncError>;
}

/// Настоящий DataSync.
#[derive(Clone)]
pub struct RealDataSync {
    http: reqwest::Client,
    database: &'static str,
}

impl RealDataSync {
    /// База статистики.
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            database: STATS_DATABASE,
        }
    }

    /// База общей истории прослушиваний.
    pub fn history(http: reqwest::Client) -> Self {
        Self {
            http,
            database: HISTORY_DATABASE,
        }
    }

    /// Запрос к базе с токеном.
    async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        revision: Option<u64>,
        body: Option<&Value>,
    ) -> Result<reqwest::Response, SyncError> {
        // Токен с недопустимыми для заголовка символами — это не токен.
        let mut auth =
            HeaderValue::from_str(&format!("OAuth {token}")).map_err(|_| SyncError::Denied)?;
        auth.set_sensitive(true);
        let mut request = self
            .http
            .request(method, format!("{DATABASES_URL}/{}{path}", self.database))
            .header(AUTHORIZATION, auth)
            .header(ACCEPT, "application/json");
        if let Some(revision) = revision {
            request = request.header(IF_MATCH, revision.to_string());
        }
        if let Some(body) = body {
            let bytes = serde_json::to_vec(body).map_err(|_| SyncError::InvalidResponse)?;
            request = request.header(CONTENT_TYPE, "application/json").body(bytes);
        }
        request
            .send()
            .await
            .map_err(|err| SyncError::from(NetError::from(err)))
    }
}

impl DataSyncTransport for RealDataSync {
    async fn info(&self, token: &str) -> Result<Option<u64>, SyncError> {
        let response = self.call(Method::GET, "", token, None, None).await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(SyncError::from_status(status.as_u16()));
        }
        let etag = etag_revision(&response);
        let body = read_body(response).await?;
        let from_body = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|value| value.get("revision").and_then(lenient_u64));
        from_body
            .or(etag)
            .map(Some)
            .ok_or(SyncError::InvalidResponse)
    }

    async fn create(&self, token: &str) -> Result<(), SyncError> {
        let response = self.call(Method::PUT, "", token, None, None).await?;
        let status = response.status();
        // 201 — создана, 200 — уже есть.
        if status == StatusCode::OK || status == StatusCode::CREATED {
            Ok(())
        } else {
            Err(SyncError::from_status(status.as_u16()))
        }
    }

    async fn snapshot(&self, token: &str) -> Result<Snapshot, SyncError> {
        let response = self
            .call(Method::GET, "/snapshot", token, None, None)
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(SyncError::from_status(status.as_u16()));
        }
        parse_snapshot(&read_body(response).await?)
    }

    async fn push(
        &self,
        token: &str,
        revision: u64,
        delta: &Delta,
    ) -> Result<Option<u64>, SyncError> {
        let response = self
            .call(
                Method::POST,
                "/deltas",
                token,
                Some(revision),
                Some(&delta.to_json()),
            )
            .await?;
        let status = response.status();
        if status == StatusCode::OK || status == StatusCode::CREATED {
            Ok(etag_revision(&response))
        } else {
            Err(SyncError::from_status(status.as_u16()))
        }
    }
}

/// Тело ответа не больше 1 МиБ. Сетевой обрыв — «недоступен», слишком
/// большое — «непонятный ответ».
async fn read_body(response: reqwest::Response) -> Result<Vec<u8>, SyncError> {
    net::read_limited(response, MAX_BODY)
        .await
        .map_err(|err| match err {
            NetError::Other(_) => SyncError::InvalidResponse,
            _ => SyncError::Unavailable,
        })
}

/// Новая ревизия из заголовка `ETag` (возможно в кавычках).
fn etag_revision(response: &reqwest::Response) -> Option<u64> {
    let text = response.headers().get(ETAG)?.to_str().ok()?;
    text.trim()
        .trim_start_matches("W/")
        .trim_matches('"')
        .parse()
        .ok()
}

/// Число из JSON-числа или строки.
fn lenient_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn lenient_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// Снимок. Форма ответа не проверена вживую, поэтому разбор терпимый:
/// записи могут лежать в `records.items` или прямо в `records`. Запись или
/// поле, которых мы не понимаем, пропускаются. А вот ответ совсем без списка
/// записей — ошибка: принять его за пустую базу значит не восстановить свои
/// дни и затереть их выгрузкой.
pub fn parse_snapshot(body: &[u8]) -> Result<Snapshot, SyncError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| SyncError::InvalidResponse)?;
    let revision = value.get("revision").and_then(lenient_u64);
    let items = match value.get("records") {
        Some(Value::Array(items)) => Some(items),
        Some(Value::Object(object)) => object.get("items").and_then(Value::as_array),
        _ => None,
    }
    .ok_or(SyncError::InvalidResponse)?;
    let records = items.iter().filter_map(parse_record).collect();
    Ok(Snapshot { revision, records })
}

fn parse_record(value: &Value) -> Option<Record> {
    let collection = value.get("collection_id")?.as_str()?.to_owned();
    let id = value.get("record_id")?.as_str()?.to_owned();
    let fields = value
        .get("fields")
        .and_then(Value::as_array)
        .map(|fields| fields.iter().filter_map(parse_field).collect())
        .unwrap_or_default();
    Some(Record {
        collection,
        id,
        fields,
    })
}

fn parse_field(value: &Value) -> Option<(String, FieldValue)> {
    let name = value.get("field_id")?.as_str()?.to_owned();
    let value = value.get("value")?;
    let kind = value.get("type")?.as_str()?;
    let parsed = match kind {
        "string" => FieldValue::Str(value.get("string")?.as_str()?.to_owned()),
        "integer" => FieldValue::Int(lenient_i64(value.get("integer")?)?),
        _ => return None,
    };
    Some((name, parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ints_and_strings() -> Record {
        Record {
            collection: "devices".to_owned(),
            id: "abc".to_owned(),
            fields: vec![
                ("v".to_owned(), FieldValue::Int(1)),
                ("name".to_owned(), FieldValue::Str("ПК".to_owned())),
            ],
        }
    }

    #[test]
    fn snapshot_with_items_object() {
        let body = r#"{"revision": 7, "records": {"items": [
            {"collection_id":"devices","record_id":"abc","revision":3,"fields":[
                {"field_id":"v","value":{"type":"integer","integer":1}},
                {"field_id":"name","value":{"type":"string","string":"ПК"}}
            ]}
        ]}}"#;
        let snapshot = parse_snapshot(body.as_bytes()).unwrap();
        assert_eq!(snapshot.revision, Some(7));
        assert_eq!(snapshot.records, vec![ints_and_strings()]);
    }

    #[test]
    fn snapshot_with_plain_array_and_string_integers() {
        let body = r#"{"revision": "12", "records": [
            {"collection_id":"devices","record_id":"abc","fields":[
                {"field_id":"v","value":{"type":"integer","integer":"1"}},
                {"field_id":"name","value":{"type":"string","string":"ПК"}},
                {"field_id":"skip","value":{"type":"double","double":1.5}},
                {"field_id":"broken","value":{"type":"integer","integer":"x"}}
            ]}
        ]}"#;
        let snapshot = parse_snapshot(body.as_bytes()).unwrap();
        assert_eq!(snapshot.revision, Some(12));
        assert_eq!(snapshot.records, vec![ints_and_strings()]);
    }

    #[test]
    fn empty_or_odd_snapshots() {
        // Без списка записей — не пустая база, а непонятный ответ.
        assert_eq!(parse_snapshot(b"{}"), Err(SyncError::InvalidResponse));
        assert_eq!(
            parse_snapshot(br#"{"revision":1,"records":{"total":0}}"#),
            Err(SyncError::InvalidResponse)
        );
        let empty = parse_snapshot(br#"{"revision":1,"records":{"items":[]}}"#).unwrap();
        assert_eq!(empty.revision, Some(1));
        assert!(empty.records.is_empty());
        assert_eq!(parse_snapshot(b"<html>"), Err(SyncError::InvalidResponse));
        // Запись без идентификаторов пропускается, остальные остаются.
        let mixed = parse_snapshot(
            br#"{"records":[{"fields":[]},{"collection_id":"days","record_id":"x"}]}"#,
        )
        .unwrap();
        assert_eq!(mixed.records.len(), 1);
    }

    #[test]
    fn delta_body_has_the_documented_shape() {
        let delta = Delta {
            id: "id-1".to_owned(),
            changes: vec![
                Change::Set(ints_and_strings()),
                Change::Delete {
                    collection: "days".to_owned(),
                    id: "abc_2026".to_owned(),
                },
            ],
        };
        let json = delta.to_json();
        assert_eq!(json["delta_id"], "id-1");
        let set = &json["changes"][0];
        assert_eq!(set["change_type"], "set");
        assert_eq!(set["collection_id"], "devices");
        assert_eq!(set["record_id"], "abc");
        assert_eq!(set["changes"][0]["field_id"], "v");
        assert_eq!(set["changes"][0]["value"]["type"], "integer");
        assert_eq!(set["changes"][0]["value"]["integer"], 1);
        assert_eq!(set["changes"][1]["value"]["string"], "ПК");
        let delete = &json["changes"][1];
        assert_eq!(delete["change_type"], "delete");
        assert_eq!(delete["record_id"], "abc_2026");
    }

    #[test]
    fn record_accessors_check_types() {
        let record = ints_and_strings();
        assert_eq!(record.int("v"), Some(1));
        assert_eq!(record.text("name"), Some("ПК"));
        assert_eq!(record.int("name"), None);
        assert_eq!(record.text("v"), None);
        assert_eq!(record.int("missing"), None);
    }
}
