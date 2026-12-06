//! Общая история прослушиваний через Yandex DataSync (спека
//! `docs/api/history-sync.md`). База `plastinka_history`, коллекция `plays`,
//! одна запись на устройство: последние 200 прослушиваний своего журнала.
//! Чужие записи читаются строго и попадают в кэш `<config>/history_devices.json`.
//! Только метаданные (номера треков и альбомов, время, контекст, имя
//! устройства): правило 1 не затрагивается. Токен уходит лишь в заголовке на
//! `cloud-api.yandex.net` (правило 5). Интерфейса здесь нет.
//!
//! Что звать окну:
//! - при запуске: [`HistoryState::load`] и [`HistorySync::open`];
//! - при открытии «Истории»: [`HistorySync::sync`];
//! - через минуту после прослушивания и при выходе: [`HistorySync::upload`];
//! - при выходе из аккаунта и выключении переключателя:
//!   [`HistoryState::clear`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::cache::MAX_FILE;
use super::client::{Change, DataSyncTransport, Delta, FieldValue, RealDataSync, Record};
use super::error::SyncError;
use super::file::{DeviceInfo, MAX_DEVICES, fingerprint};
use super::sync::push_with_retry;
use crate::api::{HistoryContext, clean};
use crate::plugins::unix_now;
use crate::storage::{AppDirs, blocking};
use crate::sync::proto::is_device_id;

/// Коллекция записей прослушиваний.
pub const PLAYS: &str = "plays";
/// Версия формата записи.
pub const FORMAT_VERSION: i64 = 1;
/// Сколько прослушиваний выгружаем и читаем у одного устройства.
pub const MAX_PLAYS: usize = 200;
/// Строка `plays` больше — запись не наша.
const MAX_PLAYS_TEXT: usize = 256 * 1024;
const MAX_NAME_CHARS: usize = 64;
const MAX_PLATFORM_CHARS: usize = 16;
/// Длина подписей контекста и номеров.
const MAX_LABEL_CHARS: usize = 200;
const MAX_ID_CHARS: usize = 64;
const FALLBACK_NAME: &str = "Устройство";
/// Подпись для контекста, которого мы не знаем.
const FALLBACK_CONTEXT: &str = "Прослушивания";
/// 2020-01-01 00:00:00 UTC: раньше прослушиваний быть не может.
const MIN_AT: u64 = 1_577_836_800;
/// Время на часах другого устройства может уйти вперёд не больше чем на сутки.
const FUTURE_SLACK: u64 = 24 * 60 * 60;
const FILE_NAME: &str = "history_devices.json";
const CACHE_VERSION: u64 = 1;

// ------------------------------------------------------------------ данные

/// Отладочная строка в stderr (только отладочная сборка): без id треков,
/// названий и токена. В релизе — пустая функция.
#[cfg(debug_assertions)]
pub fn trace(line: impl FnOnce() -> String) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "history-sync: {}", line());
}

#[cfg(not(debug_assertions))]
pub fn trace(_line: impl FnOnce() -> String) {}

/// Одно прослушивание в общем журнале.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedPlay {
    pub track_id: String,
    pub album_id: Option<String>,
    /// Когда трек зазвучал, unix-секунды.
    pub at: u64,
    pub context: HistoryContext,
}

/// Чужое устройство и его последние прослушивания (от старых к новым).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub plays: Vec<SharedPlay>,
}

// --------------------------------------------------------------- кодирование

/// JSON-строка с экранированием. Порядок ключей ниже задан вручную: так
/// запись одинакова байт в байт на всех платформах.
fn js(text: &str) -> String {
    Value::from(text).to_string()
}

fn context_text(context: &HistoryContext) -> String {
    match context {
        HistoryContext::Liked => r#"{"k":"liked"}"#.to_owned(),
        HistoryContext::Wave => r#"{"k":"wave"}"#.to_owned(),
        // Как `other` с подписью: старые версии ПК и Android так и читают.
        HistoryContext::History => format!(
            r#"{{"k":"other","title":{}}}"#,
            js(HistoryContext::HISTORY_LABEL)
        ),
        HistoryContext::Playlist { owner, kind, title } => format!(
            r#"{{"k":"playlist","owner":{},"kind":{},"title":{}}}"#,
            js(owner),
            js(kind),
            js(title)
        ),
        HistoryContext::Album { id, title } => {
            format!(r#"{{"k":"album","id":{},"title":{}}}"#, js(id), js(title))
        }
        HistoryContext::Artist { id, name } => {
            format!(r#"{{"k":"artist","id":{},"name":{}}}"#, js(id), js(name))
        }
        HistoryContext::Other(title) => format!(r#"{{"k":"other","title":{}}}"#, js(title)),
    }
}

/// Поле `plays`: последние [`MAX_PLAYS`] прослушиваний (`plays` — от старых к
/// новым) компактным JSON с ключами `t`, `a`, `at`, `c` в этом порядке.
pub fn encode_plays(plays: &[SharedPlay]) -> String {
    let skip = plays.len().saturating_sub(MAX_PLAYS);
    let items: Vec<String> = plays
        .iter()
        .skip(skip)
        .map(|play| {
            let album = play
                .album_id
                .as_deref()
                .map(|id| format!(r#""a":{},"#, js(id)))
                .unwrap_or_default();
            format!(
                r#"{{"t":{},{album}"at":{},"c":{}}}"#,
                js(&play.track_id),
                play.at,
                context_text(&play.context)
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// Своя запись `plays`. `updated` — время выгрузки.
pub fn own_record(device: &DeviceInfo, plays: &[SharedPlay], updated: u64) -> Record {
    Record {
        collection: PLAYS.to_owned(),
        id: device.id.clone(),
        fields: vec![
            ("v".to_owned(), FieldValue::Int(FORMAT_VERSION)),
            ("device".to_owned(), FieldValue::Str(device.id.clone())),
            ("name".to_owned(), FieldValue::Str(device.name.clone())),
            (
                "platform".to_owned(),
                FieldValue::Str(device.platform.clone()),
            ),
            (
                "updated".to_owned(),
                FieldValue::Int(i64::try_from(updated).unwrap_or(i64::MAX)),
            ),
            ("plays".to_owned(), FieldValue::Str(encode_plays(plays))),
        ],
    }
}

// ------------------------------------------------------------------ разбор

fn label(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .and_then(clean)
        .map(|text| text.chars().take(MAX_LABEL_CHARS).collect())
        .unwrap_or_default()
}

fn parse_context(value: Option<&Value>) -> HistoryContext {
    let fallback = || HistoryContext::Other(FALLBACK_CONTEXT.to_owned());
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback();
    };
    let kind = object.get("k").and_then(Value::as_str).unwrap_or_default();
    let title_or_fallback = |title: String| {
        HistoryContext::Other(if title.is_empty() {
            FALLBACK_CONTEXT.to_owned()
        } else {
            title
        })
    };
    match kind {
        "liked" => HistoryContext::Liked,
        "wave" => HistoryContext::Wave,
        "history" => HistoryContext::History,
        "playlist" => {
            let (owner, kind) = (label(object, "owner"), label(object, "kind"));
            if owner.is_empty() || kind.is_empty() {
                return title_or_fallback(label(object, "title"));
            }
            HistoryContext::Playlist {
                owner,
                kind,
                title: label(object, "title"),
            }
        }
        "album" => {
            let id = label(object, "id");
            if id.is_empty() {
                return title_or_fallback(label(object, "title"));
            }
            HistoryContext::Album {
                id,
                title: label(object, "title"),
            }
        }
        "artist" => {
            let id = label(object, "id");
            if id.is_empty() {
                return title_or_fallback(label(object, "name"));
            }
            HistoryContext::Artist {
                id,
                name: label(object, "name"),
            }
        }
        "other" => {
            let title = label(object, "title");
            if title == HistoryContext::HISTORY_LABEL {
                return HistoryContext::History;
            }
            title_or_fallback(title)
        }
        _ => fallback(),
    }
}

/// Номер из JSON-строки: непустой, не длиннее [`MAX_ID_CHARS`], без
/// управляющих символов.
fn id_text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()
        && text.chars().count() <= MAX_ID_CHARS
        && text.chars().all(|ch| !ch.is_control()))
    .then(|| text.to_owned())
}

fn parse_play(item: &Value, now: u64) -> Option<SharedPlay> {
    let object = item.as_object()?;
    let track_id = id_text(object.get("t")?)?;
    let at = object.get("at")?.as_u64()?;
    if at < MIN_AT || at > now.saturating_add(FUTURE_SLACK) {
        return None;
    }
    Some(SharedPlay {
        track_id,
        album_id: object.get("a").and_then(id_text),
        at,
        context: parse_context(object.get("c")),
    })
}

/// Почему запись чужого устройства отброшена целиком (для отладочной
/// команды `history-sync-check`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    NotPlays,
    NotDeviceId,
    Version,
    DeviceMismatch,
    NoPlays,
    TooLong,
    NotJson,
    NotArray,
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotPlays => "не коллекция plays",
            Self::NotDeviceId => "record_id не похож на device id",
            Self::Version => "v не равно 1 (или нет)",
            Self::DeviceMismatch => "device не совпадает с record_id (или нет)",
            Self::NoPlays => "нет строкового поля plays",
            Self::TooLong => "plays длиннее 256 КБ",
            Self::NotJson => "plays не разбирается как JSON",
            Self::NotArray => "plays — не массив",
        })
    }
}

/// Разбор строки `plays`: непонятная позиция пропускается, остаются
/// последние [`MAX_PLAYS`].
fn parse_plays_why(text: &str, now: u64) -> Result<Vec<SharedPlay>, Reject> {
    if text.len() > MAX_PLAYS_TEXT {
        return Err(Reject::TooLong);
    }
    let value: Value = serde_json::from_str(text).map_err(|_| Reject::NotJson)?;
    let items = value.as_array().ok_or(Reject::NotArray)?;
    let mut plays: Vec<SharedPlay> = items
        .iter()
        .filter_map(|item| parse_play(item, now))
        .collect();
    let extra = plays.len().saturating_sub(MAX_PLAYS);
    plays.drain(..extra);
    Ok(plays)
}

/// То же, но `None` — строка не наша (большая или не массив).
pub fn parse_plays(text: &str, now: u64) -> Option<Vec<SharedPlay>> {
    parse_plays_why(text, now).ok()
}

fn parse_device(record: &Record, now: u64) -> Option<RemoteDevice> {
    parse_device_why(record, now).ok()
}

fn parse_device_why(record: &Record, now: u64) -> Result<RemoteDevice, Reject> {
    if record.collection != PLAYS {
        return Err(Reject::NotPlays);
    }
    if !is_device_id(&record.id) {
        return Err(Reject::NotDeviceId);
    }
    if record.int("v") != Some(FORMAT_VERSION) {
        return Err(Reject::Version);
    }
    if record.text("device") != Some(record.id.as_str()) {
        return Err(Reject::DeviceMismatch);
    }
    let plays_text = record.text("plays").ok_or(Reject::NoPlays)?;
    let text = |key: &str, limit: usize| {
        record
            .text(key)
            .filter(|text| text.len() <= MAX_PLAYS_TEXT)
            .and_then(clean)
            .map(|text| text.chars().take(limit).collect::<String>())
    };
    Ok(RemoteDevice {
        id: record.id.clone(),
        name: text("name", MAX_NAME_CHARS).unwrap_or_else(|| FALLBACK_NAME.to_owned()),
        platform: text("platform", MAX_PLATFORM_CHARS).unwrap_or_default(),
        plays: parse_plays_why(plays_text, now)?,
    })
}

/// Чужие устройства из снимка: свою запись пропускаем, больше
/// [`MAX_DEVICES`] не читаем.
pub fn decode(records: &[Record], own_id: &str, now: u64) -> BTreeMap<String, RemoteDevice> {
    let mut devices = BTreeMap::new();
    for record in records {
        if devices.len() >= MAX_DEVICES {
            break;
        }
        if record.collection != PLAYS || record.id == own_id {
            continue;
        }
        if let Some(device) = parse_device(record, now) {
            devices.insert(device.id.clone(), device);
        }
    }
    devices
}

// --------------------------------------------------------------------- кэш

/// Кэш: ревизия базы, отпечаток выгруженной своей записи, время выгрузки и
/// чужие устройства.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryCache {
    /// Ревизия, с которой совпадают `devices`.
    pub revision: Option<u64>,
    /// Отпечаток своей записи, которая лежит в базе (без `updated`).
    pub own: Option<u64>,
    /// Unix-время последней выгрузки; 0 — не было.
    pub uploaded_at: u64,
    pub devices: BTreeMap<String, RemoteDevice>,
}

impl HistoryCache {
    /// Базу создали заново: прежних записей в ней нет.
    fn forget_remote(&mut self) {
        self.revision = None;
        self.own = None;
        self.devices.clear();
    }

    fn to_value(&self) -> Value {
        let devices: Map<String, Value> = self
            .devices
            .values()
            .map(|device| {
                let mut item = Map::new();
                item.insert("name".into(), Value::from(device.name.as_str()));
                item.insert("platform".into(), Value::from(device.platform.as_str()));
                item.insert("plays".into(), Value::from(encode_plays(&device.plays)));
                (device.id.clone(), Value::Object(item))
            })
            .collect();
        let mut root = Map::new();
        root.insert("v".into(), Value::from(CACHE_VERSION));
        if let Some(revision) = self.revision {
            root.insert("revision".into(), Value::from(revision));
        }
        if let Some(own) = self.own {
            root.insert("own".into(), Value::from(own));
        }
        root.insert("uploaded_at".into(), Value::from(self.uploaded_at));
        root.insert("devices".into(), Value::Object(devices));
        Value::Object(root)
    }

    /// Битый или чужой файл — пустой кэш; битая запись пропускается.
    fn from_value(value: &Value, now: u64) -> Self {
        let mut cache = Self::default();
        if value.get("v").and_then(Value::as_u64) != Some(CACHE_VERSION) {
            return cache;
        }
        cache.revision = value.get("revision").and_then(Value::as_u64);
        cache.own = value.get("own").and_then(Value::as_u64);
        cache.uploaded_at = value
            .get("uploaded_at")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let Some(devices) = value.get("devices").and_then(Value::as_object) else {
            return cache;
        };
        for (id, item) in devices.iter().take(MAX_DEVICES) {
            if !is_device_id(id) {
                continue;
            }
            let Some(plays) = item
                .get("plays")
                .and_then(Value::as_str)
                .and_then(|text| parse_plays(text, now))
            else {
                continue;
            };
            let text = |key: &str, limit: usize| {
                item.get(key)
                    .and_then(Value::as_str)
                    .and_then(clean)
                    .map(|text| text.chars().take(limit).collect::<String>())
            };
            cache.devices.insert(
                id.clone(),
                RemoteDevice {
                    id: id.clone(),
                    name: text("name", MAX_NAME_CHARS).unwrap_or_else(|| FALLBACK_NAME.to_owned()),
                    platform: text("platform", MAX_PLATFORM_CHARS).unwrap_or_default(),
                    plays,
                },
            );
        }
        cache
    }

    /// Читает кэш. Блокирующая. Нет файла или он битый — пустой кэш.
    pub fn load_from(path: &Path) -> Self {
        let Ok(meta) = std::fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_FILE {
            return Self::default();
        }
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map_or_else(Self::default, |value| Self::from_value(&value, unix_now()))
    }

    /// Записывает кэш через временный файл: целый или прежний. Блокирующая.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&self.to_value()).map_err(std::io::Error::other)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }
}

/// Где лежит кэш. В тестах и с тестовыми хуками — `None`.
pub fn system_path() -> Option<PathBuf> {
    if cfg!(test) || !crate::plugins::may_write() {
        return None;
    }
    AppDirs::discover()
        .ok()
        .map(|dirs| dirs.config_dir().join(FILE_NAME))
}

/// Что известно о чужих устройствах между циклами. Живёт у вызывающего,
/// передаётся по `&mut`.
#[derive(Debug, Clone, Default)]
pub struct HistoryState {
    cache: HistoryCache,
    /// Куда писать кэш; `None` — только в памяти.
    path: Option<PathBuf>,
}

impl HistoryState {
    /// Состояние с кэшем с диска (блокирующее). Зовут при запуске: чужие
    /// прослушивания видны без сети.
    pub fn load() -> Self {
        Self::with_path(system_path())
    }

    /// Состояние с кэшем из файла `path`.
    pub fn with_path(path: Option<PathBuf>) -> Self {
        let cache = path
            .as_deref()
            .map(HistoryCache::load_from)
            .unwrap_or_default();
        Self { cache, path }
    }

    /// Чужие устройства из кэша, по именам.
    pub fn devices(&self) -> Vec<RemoteDevice> {
        let mut devices: Vec<RemoteDevice> = self.cache.devices.values().cloned().collect();
        devices.sort_by(|a, b| (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id)));
        devices
    }

    /// Unix-время последней выгрузки своей записи.
    pub fn uploaded_at(&self) -> Option<u64> {
        (self.cache.uploaded_at > 0).then_some(self.cache.uploaded_at)
    }

    /// Забывает всё и удаляет файл кэша (выход из аккаунта, выключение
    /// переключателя). Блокирующая. Своя запись в базе остаётся.
    pub fn clear(&mut self) {
        self.cache = HistoryCache::default();
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Записывает кэш на диск (если у состояния есть путь); сбой не важен.
    pub async fn persist(&self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let cache = self.cache.clone();
        let _ = blocking(move || {
            let _ = cache.save_to(&path);
            Ok(())
        })
        .await;
    }
}

// ------------------------------------------------------------------- цикл

/// Итог цикла. Ошибка не портит остальное: `devices` — последние известные
/// данные устройств.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryReport {
    pub devices: Vec<RemoteDevice>,
    pub error: Option<SyncError>,
}

/// Синхронизация истории: транспорт и данные этого устройства.
pub struct HistorySync<T: DataSyncTransport> {
    pub(super) transport: T,
    pub(super) device: DeviceInfo,
}

/// Настоящая сеть, база `plastinka_history`.
pub type RealHistorySync = HistorySync<RealDataSync>;

impl RealHistorySync {
    /// Готовит синхронизацию истории для этого устройства.
    pub fn open(device: DeviceInfo) -> Result<Self, SyncError> {
        let http = crate::net::http_client()?;
        Ok(Self {
            transport: RealDataSync::history(http),
            device,
        })
    }
}

impl<T: DataSyncTransport> HistorySync<T> {
    pub fn new(transport: T, device: DeviceInfo) -> Self {
        Self { transport, device }
    }

    /// Полный цикл: своя запись (если изменилась) и чужие (если изменилась
    /// ревизия). `own` — весь свой журнал от старых к новым.
    pub async fn sync(
        &self,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
    ) -> HistoryReport {
        self.sync_at(unix_now(), token, state, own).await
    }

    pub(super) async fn sync_at(
        &self,
        now: u64,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
    ) -> HistoryReport {
        let error = self.run(now, token, state, own, true).await.err();
        state.persist().await;
        HistoryReport {
            devices: state.devices(),
            error,
        }
    }

    /// Только выгрузка своей записи, если она изменилась; снимок не
    /// скачивается. Для таймера после прослушивания и для выхода.
    pub async fn upload(
        &self,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
    ) -> Result<(), SyncError> {
        self.upload_at(unix_now(), token, state, own).await
    }

    pub(super) async fn upload_at(
        &self,
        now: u64,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
    ) -> Result<(), SyncError> {
        let result = self.run(now, token, state, own, false).await;
        state.persist().await;
        result
    }

    /// Цикл; базу, которую удалили, создаёт заново и повторяет один раз.
    async fn run(
        &self,
        now: u64,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
        full: bool,
    ) -> Result<(), SyncError> {
        match self.attempt(now, token, state, own, full).await {
            Err(SyncError::NotFound) => {
                self.transport.create(token).await?;
                state.cache.forget_remote();
                match self.attempt(now, token, state, own, full).await {
                    Err(SyncError::NotFound) => Err(SyncError::UnexpectedStatus(404)),
                    other => other,
                }
            }
            other => other,
        }
    }

    /// Ревизия базы; базы нет — создаём (в ней ничего нет, кэш забывается).
    async fn revision(&self, token: &str, state: &mut HistoryState) -> Result<u64, SyncError> {
        if let Some(revision) = self.transport.info(token).await? {
            return Ok(revision);
        }
        self.transport.create(token).await?;
        state.cache.forget_remote();
        self.transport
            .info(token)
            .await?
            .ok_or(SyncError::InvalidResponse)
    }

    async fn attempt(
        &self,
        now: u64,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
        full: bool,
    ) -> Result<(), SyncError> {
        let revision = self.revision(token, state).await?;
        let current = self
            .upload_if_changed(now, token, state, own, revision)
            .await?;
        if full && state.cache.revision != Some(current) {
            let snapshot = self.transport.snapshot(token).await?;
            state.cache.devices = decode(&snapshot.records, &self.device.id, now);
            state.cache.revision = Some(snapshot.revision.map_or(current, |rev| rev.max(current)));
        }
        Ok(())
    }

    /// Выгружает свою запись, если её отпечаток изменился. Пустой журнал не
    /// выгружается. Возвращает ревизию базы после выгрузки.
    async fn upload_if_changed(
        &self,
        now: u64,
        token: &str,
        state: &mut HistoryState,
        own: &[SharedPlay],
        revision: u64,
    ) -> Result<u64, SyncError> {
        if own.is_empty() {
            trace(|| "выгрузка: свой журнал пуст, пропуск".to_owned());
            return Ok(revision);
        }
        let record = own_record(&self.device, own, now);
        let print = fingerprint(&record);
        if state.cache.own == Some(print) {
            trace(|| "выгрузка: запись не изменилась, пропуск".to_owned());
            return Ok(revision);
        }
        let delta = Delta {
            id: uuid::Uuid::new_v4().to_string(),
            changes: vec![Change::Set(record)],
        };
        // Кэш чужих записей был свежим до нашей выгрузки?
        let was_fresh = state.cache.revision == Some(revision);
        let (new_revision, conflicted) =
            push_with_retry(&self.transport, token, revision, &delta).await?;
        state.cache.own = Some(print);
        state.cache.uploaded_at = now;
        let current = match new_revision {
            Some(revision) => revision,
            None => self
                .transport
                .info(token)
                .await?
                .ok_or(SyncError::NotFound)?,
        };
        trace(|| {
            let bytes = encode_plays(own).len();
            format!(
                "запись выгружена: позиций {}, байт {bytes}, ревизия {revision} -> {current}",
                own.len().min(MAX_PLAYS)
            )
        });
        // Без конфликта чужие записи не менялись: кэш остаётся верным, а
        // при конфликте писал кто-то ещё — ревизия не совпадёт, снимок скачаем.
        if was_fresh && !conflicted {
            state.cache.revision = Some(current);
        }
        Ok(current)
    }
}

/// Отладочная команда `history-sync-check`: что лежит в базе истории и что из
/// этого видит наш разбор. Только чтение; в строках нет id треков, названий и
/// токена (id устройств — только последние 4 символа).
#[cfg(any(test, debug_assertions))]
pub mod check {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::{FILE_NAME, HistoryCache, PLAYS, decode, parse_device_why};
    use crate::api::HistoryContext;
    use crate::datasync::client::{DataSyncTransport, FieldValue, Record};
    use crate::datasync::file::DeviceInfo;
    use crate::storage::AppDirs;

    /// Где лежит кэш (без проверок тестовых хуков: команда только читает).
    pub fn cache_path() -> Option<PathBuf> {
        AppDirs::discover()
            .ok()
            .map(|dirs| dirs.config_dir().join(FILE_NAME))
    }

    /// Последние 4 символа идентификатора.
    fn tail(id: &str) -> String {
        let chars: Vec<char> = id.chars().collect();
        let skip = chars.len().saturating_sub(4);
        format!("…{}", chars.iter().skip(skip).collect::<String>())
    }

    /// Местное время и «N мин назад».
    fn when(unix: u64, now: u64) -> String {
        let text = i64::try_from(unix)
            .ok()
            .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
            .map(|at| {
                at.with_timezone(&chrono::Local)
                    .format("%d.%m.%Y %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "не время".to_owned());
        let ago = if unix <= now {
            format!("{} мин назад", (now - unix) / 60)
        } else {
            format!("через {} мин (в будущем)", (unix - now) / 60)
        };
        format!("{text} ({ago})")
    }

    fn type_name(value: &FieldValue) -> &'static str {
        match value {
            FieldValue::Str(_) => "строка",
            FieldValue::Int(_) => "число",
        }
    }

    fn kind(context: &HistoryContext) -> &'static str {
        match context {
            HistoryContext::Liked => "liked",
            HistoryContext::Wave => "wave",
            HistoryContext::History => "history",
            HistoryContext::Playlist { .. } => "playlist",
            HistoryContext::Album { .. } => "album",
            HistoryContext::Artist { .. } => "artist",
            HistoryContext::Other(_) => "other",
        }
    }

    /// Строки про одну запись `plays`.
    fn record_lines(record: &Record, label: &str, now: u64) -> Vec<String> {
        let mut lines = vec![format!("  запись {label}, id {}", tail(&record.id))];
        let fields: Vec<String> = record
            .fields
            .iter()
            .map(|(name, value)| format!("{name}: {}", type_name(value)))
            .collect();
        lines.push(format!("    поля: {}", fields.join(", ")));
        let missing: Vec<&str> = ["v", "device", "name", "platform", "updated", "plays"]
            .into_iter()
            .filter(|name| !record.fields.iter().any(|(field, _)| field == name))
            .collect();
        if !missing.is_empty() {
            lines.push(format!("    нет полей: {}", missing.join(", ")));
        }
        let v = record
            .int("v")
            .map_or_else(|| "нет".to_owned(), |v| v.to_string());
        lines.push(format!("    v: {v}"));
        lines.push(format!(
            "    имя: {}, платформа: {}",
            record.text("name").unwrap_or("нет"),
            record.text("platform").unwrap_or("нет")
        ));
        match record.int("updated").and_then(|u| u64::try_from(u).ok()) {
            Some(updated) => lines.push(format!("    updated: {}", when(updated, now))),
            None => lines.push("    updated: нет".to_owned()),
        }
        let plays_text = record.text("plays");
        lines.push(format!(
            "    длина plays: {} байт",
            plays_text.map_or_else(|| "нет".to_owned(), |text| text.len().to_string())
        ));
        match parse_device_why(record, now) {
            Err(reason) => lines.push(format!("    разбор: ОТБРОШЕНА — {reason}")),
            Ok(device) => {
                let total = plays_text
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                    .and_then(|value| value.as_array().map(Vec::len))
                    .unwrap_or(0);
                lines.push(format!(
                    "    разбор: позиций {} (в массиве {total}, пропущено {})",
                    device.plays.len(),
                    total.saturating_sub(device.plays.len())
                ));
                let newest = device.plays.iter().map(|p| p.at).max();
                let oldest = device.plays.iter().map(|p| p.at).min();
                if let (Some(newest), Some(oldest)) = (newest, oldest) {
                    lines.push(format!("    самая свежая: {}", when(newest, now)));
                    lines.push(format!("    самая старая: {}", when(oldest, now)));
                }
                let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
                for play in &device.plays {
                    *kinds.entry(kind(&play.context)).or_default() += 1;
                }
                let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {n}")).collect();
                lines.push(format!("    виды контекста: {}", kinds.join(", ")));
            }
        }
        lines
    }

    /// Кэш на диске.
    fn cache_lines(path: Option<&Path>, now: u64) -> Vec<String> {
        let Some(path) = path else {
            return vec!["кэш: путь не определён".to_owned()];
        };
        if std::fs::metadata(path).is_err() {
            return vec!["кэш history_devices.json: файла нет".to_owned()];
        }
        let cache = HistoryCache::load_from(path);
        if cache == HistoryCache::default() {
            return vec!["кэш history_devices.json: файл есть, но пуст или не разобран".to_owned()];
        }
        let plays: usize = cache.devices.values().map(|d| d.plays.len()).sum();
        vec![
            "кэш history_devices.json: файл есть".to_owned(),
            format!(
                "  ревизия: {}",
                cache
                    .revision
                    .map_or_else(|| "нет".to_owned(), |r| r.to_string())
            ),
            if cache.uploaded_at > 0 {
                format!("  выгружалось: {}", when(cache.uploaded_at, now))
            } else {
                "  выгружалось: нет".to_owned()
            },
            format!(
                "  отпечаток своей записи: {}",
                if cache.own.is_some() {
                    "есть"
                } else {
                    "нет"
                }
            ),
            format!("  устройств: {}, позиций: {plays}", cache.devices.len()),
        ]
    }

    /// Отчёт. Запросы только на чтение (сведения о базе и снимок).
    pub async fn run<T: DataSyncTransport>(
        transport: &T,
        token: &str,
        device: &DeviceInfo,
        cache: Option<&Path>,
        now: u64,
    ) -> Vec<String> {
        let mut lines = vec![format!(
            "это устройство: {}, платформа {}, id {}",
            device.name,
            device.platform,
            tail(&device.id)
        )];
        match transport.info(token).await {
            Ok(Some(revision)) => lines.push(format!("база plastinka_history: ревизия {revision}")),
            Ok(None) => lines.push("база plastinka_history: базы нет".to_owned()),
            Err(err) => lines.push(format!("база plastinka_history: ошибка — {err}")),
        }
        if lines.last().is_some_and(|line| line.contains("ревизия")) {
            match transport.snapshot(token).await {
                Err(err) => lines.push(format!("снимок: ошибка — {err}")),
                Ok(snapshot) => {
                    let mut by_collection: BTreeMap<&str, usize> = BTreeMap::new();
                    for record in &snapshot.records {
                        *by_collection.entry(record.collection.as_str()).or_default() += 1;
                    }
                    let counts: Vec<String> = by_collection
                        .iter()
                        .map(|(name, count)| format!("{name} {count}"))
                        .collect();
                    lines.push(format!(
                        "снимок: записей {} ({})",
                        snapshot.records.len(),
                        counts.join(", ")
                    ));
                    let mut foreign = 0;
                    for record in snapshot.records.iter().filter(|r| r.collection == PLAYS) {
                        let label = if record.id == device.id {
                            "своя".to_owned()
                        } else {
                            foreign += 1;
                            format!("чужая №{foreign}")
                        };
                        lines.extend(record_lines(record, &label, now));
                    }
                    lines.push(format!(
                        "decode: чужих устройств признано {}",
                        decode(&snapshot.records, &device.id, now).len()
                    ));
                }
            }
        }
        lines.extend(cache_lines(cache, now));
        lines
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::datasync::client::{Delta, Snapshot};
        use crate::datasync::error::SyncError;
        use crate::datasync::fixtures::{ID, OTHER_ID};
        use crate::datasync::history::{SharedPlay, own_record};

        const NOW: u64 = 1_800_000_000;
        const TOKEN: &str = "y0_super-secret-token";
        const BROKEN_ID: &str = "0f3c00000000000000000000000000e2";
        const V2_ID: &str = "0f3c00000000000000000000000000e3";

        /// Транспорт с готовым снимком; запись не умеет.
        struct Fixed(Vec<Record>);

        impl DataSyncTransport for Fixed {
            async fn info(&self, _: &str) -> Result<Option<u64>, SyncError> {
                Ok(Some(7))
            }
            async fn create(&self, _: &str) -> Result<(), SyncError> {
                Err(SyncError::Unavailable)
            }
            async fn snapshot(&self, _: &str) -> Result<Snapshot, SyncError> {
                Ok(Snapshot {
                    revision: Some(7),
                    records: self.0.clone(),
                })
            }
            async fn push(&self, _: &str, _: u64, _: &Delta) -> Result<Option<u64>, SyncError> {
                Err(SyncError::Unavailable)
            }
        }

        fn device(id: &str, name: &str) -> DeviceInfo {
            DeviceInfo {
                id: id.to_owned(),
                name: name.to_owned(),
                platform: "android".to_owned(),
            }
        }

        fn plays() -> Vec<SharedPlay> {
            vec![
                SharedPlay {
                    track_id: "SECRET-TRACK-1".to_owned(),
                    album_id: Some("SECRET-ALBUM".to_owned()),
                    at: NOW - 3600,
                    context: HistoryContext::Playlist {
                        owner: "1".to_owned(),
                        kind: "2".to_owned(),
                        title: "Секретный плейлист".to_owned(),
                    },
                },
                SharedPlay {
                    track_id: "SECRET-TRACK-2".to_owned(),
                    album_id: None,
                    at: NOW - 60,
                    context: HistoryContext::Liked,
                },
            ]
        }

        fn records() -> Vec<Record> {
            let good = own_record(&device(OTHER_ID, "Телефон"), &plays(), NOW - 120);
            let mut broken = own_record(&device(BROKEN_ID, "Битый"), &plays(), NOW);
            for (name, value) in &mut broken.fields {
                if name == "plays" {
                    *value = FieldValue::Str("не json".to_owned());
                }
            }
            let mut v2 = own_record(&device(V2_ID, "Новый"), &plays(), NOW);
            for (name, value) in &mut v2.fields {
                if name == "v" {
                    *value = FieldValue::Int(2);
                }
            }
            vec![
                own_record(&device(ID, "Этот ПК"), &plays(), NOW),
                good,
                broken,
                v2,
            ]
        }

        #[tokio::test]
        async fn report_describes_every_record_and_leaks_nothing() {
            let report = run(&Fixed(records()), TOKEN, &device(ID, "Этот ПК"), None, NOW).await;
            let text = report.join("\n");
            assert!(text.contains("база plastinka_history: ревизия 7"));
            assert!(text.contains("снимок: записей 4 (plays 4)"));
            assert!(text.contains("запись своя, id …f724"));
            assert!(text.contains("запись чужая №1, id …00e1"));
            assert!(text.contains("позиций 2 (в массиве 2, пропущено 0)"));
            assert!(text.contains("виды контекста: liked 1, playlist 1"));
            assert!(text.contains("ОТБРОШЕНА — plays не разбирается как JSON"));
            assert!(text.contains("ОТБРОШЕНА — v не равно 1"));
            assert!(text.contains("decode: чужих устройств признано 1"));
            assert!(text.contains("мин назад"));
            assert!(text.contains("кэш: путь не определён"));
            for secret in [
                "SECRET-TRACK",
                "SECRET-ALBUM",
                "Секретный плейлист",
                TOKEN,
                ID,
                OTHER_ID,
            ] {
                assert!(!text.contains(secret), "в отчёте есть {secret}");
            }
        }

        #[tokio::test]
        async fn report_for_missing_base_and_cache_states() {
            struct NoBase;
            impl DataSyncTransport for NoBase {
                async fn info(&self, _: &str) -> Result<Option<u64>, SyncError> {
                    Ok(None)
                }
                async fn create(&self, _: &str) -> Result<(), SyncError> {
                    Ok(())
                }
                async fn snapshot(&self, _: &str) -> Result<Snapshot, SyncError> {
                    Err(SyncError::NotFound)
                }
                async fn push(&self, _: &str, _: u64, _: &Delta) -> Result<Option<u64>, SyncError> {
                    Ok(None)
                }
            }
            let dir = std::env::temp_dir().join(format!("plastinka-check-{}", std::process::id()));
            let path = dir.join(FILE_NAME);
            let report = run(&NoBase, TOKEN, &device(ID, "ПК"), Some(&path), NOW).await;
            let text = report.join("\n");
            assert!(text.contains("базы нет"));
            assert!(!text.contains("снимок"));
            assert!(text.contains("файла нет"));

            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, "{ мусор".as_bytes()).unwrap();
            let text = run(&NoBase, TOKEN, &device(ID, "ПК"), Some(&path), NOW)
                .await
                .join("\n");
            assert!(text.contains("пуст или не разобран"));
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn tail_keeps_four_chars() {
            assert_eq!(tail("abcdefgh"), "…efgh");
            assert_eq!(tail("ab"), "…ab");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::client::Snapshot;
    use super::*;
    use crate::datasync::fixtures::{ID, OTHER_ID};

    const NOW: u64 = 1_800_000_000;
    const TOKEN: &str = "y0_super-secret-token";

    fn play(track: &str, album: Option<&str>, at: u64, context: HistoryContext) -> SharedPlay {
        SharedPlay {
            track_id: track.to_owned(),
            album_id: album.map(str::to_owned),
            at,
            context,
        }
    }

    fn sample_plays() -> Vec<SharedPlay> {
        vec![
            play("12345", Some("678"), 1_764_870_316, HistoryContext::Liked),
            play(
                "999",
                None,
                1_764_870_500,
                HistoryContext::Playlist {
                    owner: "1234".to_owned(),
                    kind: "1000".to_owned(),
                    title: "Утро \"раннее\"".to_owned(),
                },
            ),
        ]
    }

    fn device() -> DeviceInfo {
        DeviceInfo {
            id: ID.to_owned(),
            name: "Рабочий ПК".to_owned(),
            platform: "windows".to_owned(),
        }
    }

    // ---- кодирование

    /// Эталон для Android: байт в байт.
    const REFERENCE_PLAYS: &str = r#"[{"t":"12345","a":"678","at":1764870316,"c":{"k":"liked"}},{"t":"999","at":1764870500,"c":{"k":"playlist","owner":"1234","kind":"1000","title":"Утро \"раннее\""}}]"#;

    #[test]
    fn encodes_plays_exactly() {
        assert_eq!(encode_plays(&sample_plays()), REFERENCE_PLAYS);
        assert_eq!(encode_plays(&[]), "[]");
    }

    #[test]
    fn encodes_every_context_kind() {
        let kinds = [
            (HistoryContext::Wave, r#"{"k":"wave"}"#),
            (
                HistoryContext::History,
                r#"{"k":"other","title":"История"}"#,
            ),
            (
                HistoryContext::Album {
                    id: "5".into(),
                    title: "А".into(),
                },
                r#"{"k":"album","id":"5","title":"А"}"#,
            ),
            (
                HistoryContext::Artist {
                    id: "6".into(),
                    name: "Б".into(),
                },
                r#"{"k":"artist","id":"6","name":"Б"}"#,
            ),
            (
                HistoryContext::Other("Поиск".into()),
                r#"{"k":"other","title":"Поиск"}"#,
            ),
        ];
        for (context, text) in kinds {
            assert_eq!(context_text(&context), text);
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(parse_context(Some(&value)), context, "{text}");
        }
    }

    #[test]
    fn keeps_only_the_last_200_plays() {
        let plays: Vec<SharedPlay> = (0..250)
            .map(|n| {
                play(
                    &n.to_string(),
                    None,
                    1_764_000_000 + n,
                    HistoryContext::Wave,
                )
            })
            .collect();
        let parsed = parse_plays(&encode_plays(&plays), NOW).unwrap();
        assert_eq!(parsed.len(), MAX_PLAYS);
        assert_eq!(parsed.first().unwrap().track_id, "50");
        assert_eq!(parsed.last().unwrap().track_id, "249");
    }

    /// Тело дельты на фиксированных данных (эталон для Android).
    #[test]
    fn delta_body_reference() {
        let record = own_record(&device(), &sample_plays(), 1_764_870_600);
        let delta = Delta {
            id: "id-1".to_owned(),
            changes: vec![Change::Set(record)],
        };
        let json = delta.to_json();
        let fields = &json["changes"][0]["changes"];
        assert_eq!(json["changes"][0]["collection_id"], "plays");
        assert_eq!(json["changes"][0]["record_id"], ID);
        let names: Vec<&str> = fields
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["field_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["v", "device", "name", "platform", "updated", "plays"]
        );
        assert_eq!(fields[0]["value"]["integer"], 1);
        assert_eq!(fields[4]["value"]["integer"], 1_764_870_600);
        assert_eq!(fields[5]["value"]["string"], REFERENCE_PLAYS);
    }

    #[test]
    fn fingerprint_ignores_updated() {
        let a = own_record(&device(), &sample_plays(), 1);
        let b = own_record(&device(), &sample_plays(), 999);
        assert_eq!(fingerprint(&a), fingerprint(&b));
        let mut more = sample_plays();
        more.push(play("1", None, 1_764_870_900, HistoryContext::Wave));
        assert_ne!(
            fingerprint(&a),
            fingerprint(&own_record(&device(), &more, 1))
        );
    }

    // ---- разбор

    fn remote_record(id: &str, edit: &dyn Fn(&mut Record)) -> Record {
        let other = DeviceInfo {
            id: id.to_owned(),
            name: "Телефон".to_owned(),
            platform: "android".to_owned(),
        };
        let mut record = own_record(&other, &sample_plays(), 1_764_870_600);
        edit(&mut record);
        record
    }

    fn set(record: &mut Record, field: &str, value: FieldValue) {
        if let Some(slot) = record.fields.iter_mut().find(|(name, _)| name == field) {
            slot.1 = value;
        }
    }

    fn decoded(edit: &dyn Fn(&mut Record)) -> BTreeMap<String, RemoteDevice> {
        decode(&[remote_record(OTHER_ID, edit)], ID, NOW)
    }

    #[test]
    fn round_trip() {
        let devices = decoded(&|_| {});
        let device = devices.get(OTHER_ID).unwrap();
        assert_eq!(device.name, "Телефон");
        assert_eq!(device.platform, "android");
        assert_eq!(device.plays, sample_plays());
    }

    #[test]
    fn skips_own_and_bad_records() {
        // Своя запись.
        assert!(decode(&[remote_record(ID, &|_| {})], ID, NOW).is_empty());
        // Версия.
        assert!(decoded(&|r| set(r, "v", FieldValue::Int(2))).is_empty());
        // `device` не совпал с `record_id`.
        assert!(decoded(&|r| set(r, "device", FieldValue::Str(ID.into()))).is_empty());
        // Не массив.
        assert!(decoded(&|r| set(r, "plays", FieldValue::Str("{}".into()))).is_empty());
        assert!(decoded(&|r| set(r, "plays", FieldValue::Str("не json".into()))).is_empty());
        // Больше 256 КБ.
        let huge = format!("[{}]", " ".repeat(MAX_PLAYS_TEXT));
        assert!(decoded(&|r| set(r, "plays", FieldValue::Str(huge.clone()))).is_empty());
        // Не идентификатор устройства.
        assert!(decode(&[remote_record("abc", &|_| {})], ID, NOW).is_empty());
        // Чужая коллекция.
        assert!(decoded(&|r| r.collection = "days".into()).is_empty());
    }

    #[test]
    fn skips_bad_plays_only() {
        let text = r#"[
            {"at":1764870316,"c":{"k":"liked"}},
            {"t":"1","c":{"k":"liked"}},
            {"t":"2","at":1500000000,"c":{"k":"liked"}},
            {"t":"3","at":1800200000,"c":{"k":"liked"}},
            {"t":"4","at":"1764870316","c":{"k":"liked"}},
            {"t":"","at":1764870316},
            {"t":"5","at":1764870316,"c":{"k":"liked"}},
            {"t":"6","at":1800080000,"c":{"k":"wave"}}
        ]"#;
        let devices = decoded(&|r| set(r, "plays", FieldValue::Str(text.into())));
        let plays = &devices.get(OTHER_ID).unwrap().plays;
        let ids: Vec<&str> = plays.iter().map(|p| p.track_id.as_str()).collect();
        // «6» на сутки без секунд вперёд ещё допустима: NOW + 86400 > at.
        assert_eq!(ids, ["5", "6"]);
    }

    #[test]
    fn unknown_context_kind_becomes_other() {
        let text = r#"[{"t":"1","at":1764870316,"c":{"k":"радио"}},
                       {"t":"2","at":1764870317},
                       {"t":"3","at":1764870318,"c":{"k":"playlist","title":"без владельца"}}]"#;
        let devices = decoded(&|r| set(r, "plays", FieldValue::Str(text.into())));
        let contexts: Vec<&HistoryContext> = devices
            .get(OTHER_ID)
            .unwrap()
            .plays
            .iter()
            .map(|p| &p.context)
            .collect();
        assert_eq!(contexts[0], &HistoryContext::Other("Прослушивания".into()));
        assert_eq!(contexts[1], &HistoryContext::Other("Прослушивания".into()));
        assert_eq!(contexts[2], &HistoryContext::Other("без владельца".into()));
    }

    #[test]
    fn history_kind_parses_and_unknown_kind_gives_fallback() {
        let value: Value = serde_json::from_str(r#"{"k":"history"}"#).unwrap();
        assert_eq!(parse_context(Some(&value)), HistoryContext::History);
        let value: Value = serde_json::from_str(r#"{"k":"other","title":"История"}"#).unwrap();
        assert_eq!(parse_context(Some(&value)), HistoryContext::History);
        let value: Value = serde_json::from_str(r#"{"k":"other","title":"Поиск"}"#).unwrap();
        assert_eq!(
            parse_context(Some(&value)),
            HistoryContext::Other("Поиск".into())
        );
        // Незнакомый `k` даже с `title` даёт подпись по умолчанию: так
        // разбирала и версия до `history`.
        let value: Value = serde_json::from_str(r#"{"k":"будущий","title":"Вид"}"#).unwrap();
        assert_eq!(
            parse_context(Some(&value)),
            HistoryContext::Other("Прослушивания".into())
        );
    }

    #[test]
    fn name_is_cleaned_and_limited() {
        let long = "я".repeat(100);
        let devices = decoded(&|r| set(r, "name", FieldValue::Str(long.clone())));
        assert_eq!(devices.get(OTHER_ID).unwrap().name.chars().count(), 64);
        let devices = decoded(&|r| set(r, "name", FieldValue::Str("  \n ".into())));
        assert_eq!(devices.get(OTHER_ID).unwrap().name, "Устройство");
        let devices = decoded(&|r| set(r, "name", FieldValue::Str("А\u{7}Б".into())));
        assert_eq!(devices.get(OTHER_ID).unwrap().name, "А Б");
    }

    #[test]
    fn reads_at_most_50_devices() {
        let records: Vec<Record> = (0..60)
            .map(|n| remote_record(&format!("{n:032x}"), &|_| {}))
            .collect();
        assert_eq!(decode(&records, ID, NOW).len(), MAX_DEVICES);
    }

    // ---- цикл

    struct Db {
        revision: u64,
        records: BTreeMap<String, Record>,
    }

    /// Поддельная база в памяти и журнал вызовов.
    #[derive(Default)]
    struct Mock {
        db: Mutex<Option<Db>>,
        /// Столько ближайших записей ответят 409 (и кто-то «пишет» в базу).
        conflicts: Mutex<usize>,
        log: Mutex<Vec<String>>,
    }

    impl Mock {
        fn with_db() -> Self {
            let mock = Self::default();
            *mock.db.lock().unwrap() = Some(Db {
                revision: 5,
                records: BTreeMap::new(),
            });
            mock
        }

        fn put(&self, record: Record) {
            if let Some(db) = self.db.lock().unwrap().as_mut() {
                db.revision += 1;
                db.records.insert(record.id.clone(), record);
            }
        }

        fn calls(&self, name: &str) -> usize {
            self.log
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with(name))
                .count()
        }

        fn record(&self, id: &str) -> Option<Record> {
            self.db.lock().unwrap().as_ref()?.records.get(id).cloned()
        }
    }

    impl DataSyncTransport for Mock {
        async fn info(&self, token: &str) -> Result<Option<u64>, SyncError> {
            self.log.lock().unwrap().push(format!("info {token}"));
            Ok(self.db.lock().unwrap().as_ref().map(|db| db.revision))
        }

        async fn create(&self, token: &str) -> Result<(), SyncError> {
            self.log.lock().unwrap().push(format!("create {token}"));
            let mut db = self.db.lock().unwrap();
            if db.is_none() {
                *db = Some(Db {
                    revision: 1,
                    records: BTreeMap::new(),
                });
            }
            Ok(())
        }

        async fn snapshot(&self, token: &str) -> Result<Snapshot, SyncError> {
            self.log.lock().unwrap().push(format!("snapshot {token}"));
            let db = self.db.lock().unwrap();
            let db = db.as_ref().ok_or(SyncError::NotFound)?;
            Ok(Snapshot {
                revision: Some(db.revision),
                records: db.records.values().cloned().collect(),
            })
        }

        async fn push(
            &self,
            token: &str,
            revision: u64,
            delta: &Delta,
        ) -> Result<Option<u64>, SyncError> {
            self.log.lock().unwrap().push(format!("push {token}"));
            let mut db = self.db.lock().unwrap();
            let db = db.as_mut().ok_or(SyncError::NotFound)?;
            let mut conflicts = self.conflicts.lock().unwrap();
            if *conflicts > 0 {
                *conflicts -= 1;
                db.revision += 1;
                return Err(SyncError::Conflict);
            }
            if revision != db.revision {
                return Err(SyncError::Conflict);
            }
            for change in &delta.changes {
                if let Change::Set(record) = change {
                    db.records.insert(record.id.clone(), record.clone());
                }
            }
            db.revision += 1;
            Ok(Some(db.revision))
        }
    }

    fn env_for(mock: Mock) -> HistorySync<Mock> {
        HistorySync::new(mock, device())
    }

    #[tokio::test]
    async fn first_sync_creates_base_and_uploads() {
        let env = env_for(Mock::default());
        let mut state = HistoryState::default();
        let report = env.sync_at(NOW, TOKEN, &mut state, &sample_plays()).await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("create"), 1);
        assert_eq!(env.transport.calls("push"), 1);
        let record = env.transport.record(ID).unwrap();
        assert_eq!(record.collection, PLAYS);
        assert_eq!(record.text("plays"), Some(REFERENCE_PLAYS));
        assert_eq!(record.int("updated"), Some(NOW as i64));
        assert_eq!(state.uploaded_at(), Some(NOW));
    }

    #[tokio::test]
    async fn repeat_without_changes_writes_and_downloads_nothing() {
        let env = env_for(Mock::with_db());
        let mut state = HistoryState::default();
        env.sync_at(NOW, TOKEN, &mut state, &sample_plays()).await;
        assert_eq!(env.transport.calls("push"), 1);
        assert_eq!(env.transport.calls("snapshot"), 1);
        // Время другое, содержимое то же: отпечаток не меняется.
        let report = env
            .sync_at(NOW + 500, TOKEN, &mut state, &sample_plays())
            .await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("push"), 1);
        assert_eq!(env.transport.calls("snapshot"), 1);
        assert_eq!(state.uploaded_at(), Some(NOW));
        // Новое прослушивание: выгрузка есть, а чужие записи не менялись —
        // снимок снова не нужен.
        let mut more = sample_plays();
        more.push(play("7", None, 1_764_870_900, HistoryContext::Wave));
        env.sync_at(NOW + 600, TOKEN, &mut state, &more).await;
        assert_eq!(env.transport.calls("push"), 2);
        assert_eq!(env.transport.calls("snapshot"), 1);
    }

    #[tokio::test]
    async fn changed_revision_downloads_snapshot_and_shows_others() {
        let env = env_for(Mock::with_db());
        let mut state = HistoryState::default();
        env.sync_at(NOW, TOKEN, &mut state, &sample_plays()).await;
        env.transport.put(remote_record(OTHER_ID, &|_| {}));
        let report = env
            .sync_at(NOW + 1, TOKEN, &mut state, &sample_plays())
            .await;
        assert_eq!(env.transport.calls("snapshot"), 2);
        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.devices.first().unwrap().id, OTHER_ID);
    }

    #[tokio::test]
    async fn conflict_is_retried() {
        let env = env_for(Mock::with_db());
        *env.transport.conflicts.lock().unwrap() = 2;
        let mut state = HistoryState::default();
        let report = env.sync_at(NOW, TOKEN, &mut state, &sample_plays()).await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("push"), 3);
        assert!(env.transport.record(ID).is_some());
    }

    #[tokio::test]
    async fn endless_conflicts_give_write_failed_but_keep_cached_devices() {
        let env = env_for(Mock::with_db());
        env.transport.put(remote_record(OTHER_ID, &|_| {}));
        let mut state = HistoryState::default();
        env.sync_at(NOW, TOKEN, &mut state, &[]).await;
        assert_eq!(state.devices().len(), 1);
        *env.transport.conflicts.lock().unwrap() = 10;
        let report = env
            .sync_at(NOW + 1, TOKEN, &mut state, &sample_plays())
            .await;
        assert_eq!(report.error, Some(SyncError::WriteFailed));
        assert_eq!(report.devices.len(), 1);
        assert_eq!(env.transport.calls("push"), 3);
    }

    #[tokio::test]
    async fn empty_own_journal_is_not_uploaded() {
        let env = env_for(Mock::with_db());
        let mut state = HistoryState::default();
        env.sync_at(NOW, TOKEN, &mut state, &[]).await;
        assert_eq!(env.transport.calls("push"), 0);
        assert!(env.transport.record(ID).is_none());
    }

    #[tokio::test]
    async fn upload_only_does_not_download() {
        let env = env_for(Mock::with_db());
        let mut state = HistoryState::default();
        env.transport.put(remote_record(OTHER_ID, &|_| {}));
        assert_eq!(
            env.upload_at(NOW, TOKEN, &mut state, &sample_plays()).await,
            Ok(())
        );
        assert_eq!(env.transport.calls("snapshot"), 0);
        assert_eq!(env.transport.calls("push"), 1);
        // Повтор без изменений ничего не пишет.
        assert_eq!(
            env.upload_at(NOW + 1, TOKEN, &mut state, &sample_plays())
                .await,
            Ok(())
        );
        assert_eq!(env.transport.calls("push"), 1);
    }

    #[tokio::test]
    async fn token_goes_only_to_transport() {
        let env = env_for(Mock::default());
        let mut state = HistoryState::default();
        let report = env.sync_at(NOW, TOKEN, &mut state, &sample_plays()).await;
        let text = format!("{report:?}");
        assert!(!text.contains(TOKEN));
        assert!(env.transport.calls("info") > 0);
    }

    // ---- кэш

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "plastinka-history-test-{}-{name}",
            std::process::id()
        ));
        dir.join(FILE_NAME)
    }

    #[tokio::test]
    async fn cache_persists_loads_and_clears() {
        let path = temp_path("cache");
        let env = env_for(Mock::with_db());
        env.transport.put(remote_record(OTHER_ID, &|_| {}));
        let mut state = HistoryState::with_path(Some(path.clone()));
        env.sync_at(unix_now(), TOKEN, &mut state, &sample_plays())
            .await;
        assert!(path.exists());

        let loaded = HistoryState::with_path(Some(path.clone()));
        assert_eq!(loaded.devices(), state.devices());
        assert_eq!(loaded.devices().len(), 1);
        assert_eq!(loaded.cache.revision, state.cache.revision);
        assert_eq!(loaded.cache.own, state.cache.own);
        assert_eq!(loaded.uploaded_at(), state.uploaded_at());

        // Совпала ревизия и отпечаток: ни снимка, ни записи.
        let mut again = loaded;
        let calls = (env.transport.calls("snapshot"), env.transport.calls("push"));
        env.sync_at(unix_now(), TOKEN, &mut again, &sample_plays())
            .await;
        assert_eq!(
            calls,
            (env.transport.calls("snapshot"), env.transport.calls("push"))
        );

        again.clear();
        assert!(!path.exists());
        assert!(again.devices().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn broken_cache_file_is_empty() {
        let path = temp_path("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(HistoryCache::load_from(&path), HistoryCache::default());
        std::fs::write(&path, br#"{"v":99,"revision":1}"#).unwrap();
        assert_eq!(HistoryCache::load_from(&path), HistoryCache::default());
        assert_eq!(
            HistoryCache::load_from(&path.with_extension("nope")),
            HistoryCache::default()
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn clear_without_file_is_fine() {
        let mut state = HistoryState::with_path(Some(temp_path("absent")));
        state.clear();
        assert!(state.devices().is_empty());
    }
}
