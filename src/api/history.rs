//! История прослушиваний с сервера: `GET /music-history?fullModelsCount=N`.
//! Ответ — вкладки по дням (`historyTabs[]`), в каждой группы «контекст +
//! треки». Полные модели приходят только для первых N треков, остальные
//! догружаем по id пачками `POST /tracks`. Спека — раздел «История»
//! `docs/api/stage-9.md`; форма ответа проверена вживую 2026-12-05
//! (`Plastinka history-check`). Прослушиваний Plastinka сервер здесь не
//! показывает: их переносит общая история (`crate::datasync::history`).
//! Разбор мягкий: непонятный элемент пропускается.

use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::Value;

use super::tracks::{Track, clean, fetch_tracks, id_text, numeric_id, parse_track};
use super::{API_BASE, ApiError, MUSIC_CLIENT, auth_header, check_status};
use crate::net::NetError;

/// Сколько полных моделей просим в самом ответе.
const FULL_MODELS: u32 = 50;
/// Сколько дней и треков берём: длинная история окно не перегружает.
const MAX_DAYS: usize = 30;
const MAX_TRACKS: usize = 300;

/// Подпись группы, у которой контекст не разобрался.
const UNKNOWN_CONTEXT: &str = "Прослушивания";

/// Дата: год, месяц, день.
pub type Ymd = (i32, u32, u32);

/// Откуда играли.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryContext {
    Album {
        id: String,
        title: String,
    },
    Artist {
        id: String,
        name: String,
    },
    Playlist {
        owner: String,
        kind: String,
        title: String,
    },
    Wave,
    /// «Мне нравится»: так играли из своей коллекции.
    Liked,
    /// Игра из экрана «История»: очередь собрана из треков группы истории.
    History,
    /// Незнакомый вид: только подпись.
    Other(String),
}

impl HistoryContext {
    /// Подпись группы «История»; в DataSync она же — `title` вида `other`.
    pub const HISTORY_LABEL: &'static str = "История";

    /// Подпись над группой треков.
    pub fn label(&self) -> String {
        match self {
            Self::Album { title, .. } => format!("Альбом «{title}»"),
            Self::Artist { name, .. } => format!("Исполнитель {name}"),
            Self::Playlist { title, .. } => format!("Плейлист «{title}»"),
            Self::Wave => "Моя волна".to_owned(),
            Self::Liked => "Мне нравится".to_owned(),
            Self::History => Self::HISTORY_LABEL.to_owned(),
            Self::Other(title) => title.clone(),
        }
    }
}

/// Группа: контекст и треки, которые из него играли.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryItem {
    pub context: HistoryContext,
    pub tracks: Vec<Track>,
}

/// День истории.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryDay {
    pub date: Option<Ymd>,
    pub items: Vec<HistoryItem>,
}

/// Трек из ответа: полная модель или только идентификатор.
#[derive(Debug, Clone, PartialEq)]
enum Slot {
    Full(Track),
    Id(String),
}

struct RawItem {
    context: HistoryContext,
    tracks: Vec<Slot>,
}

struct RawDay {
    date: Option<Ymd>,
    items: Vec<RawItem>,
}

/// История с подгруженными треками.
pub async fn fetch_history(
    http: &reqwest::Client,
    token: &str,
) -> Result<Vec<HistoryDay>, ApiError> {
    // Отладочный хук `PLASTINKA_TEST_CATALOG`: с фальшивым токеном история
    // пустая, запрос к сервису не идёт (иначе 401 вернул бы окно на вход).
    #[cfg(debug_assertions)]
    if super::test_hook("PLASTINKA_TEST_CATALOG", token)?.is_some() {
        return Ok(Vec::new());
    }
    let (status, body) = request(http, token).await?;
    let days = parse_history(status, &body)?;
    // Треки без полной модели — одним набором id.
    let missing = missing_ids(&days);
    let loaded = if missing.is_empty() {
        Vec::new()
    } else {
        fetch_tracks(http, token, &missing, |_| {}).await?
    };
    Ok(resolve(days, &loaded))
}

/// Идентификаторы треков без полной модели.
fn missing_ids(days: &[RawDay]) -> Vec<String> {
    days.iter()
        .flat_map(|day| &day.items)
        .flat_map(|item| &item.tracks)
        .filter_map(|slot| match slot {
            Slot::Id(id) => Some(id.clone()),
            Slot::Full(_) => None,
        })
        .collect()
}

async fn request(http: &reqwest::Client, token: &str) -> Result<(StatusCode, String), ApiError> {
    #[cfg(debug_assertions)]
    if let Some(reply) = test_hook::reply(token).await? {
        return Ok(reply);
    }
    let response = http
        .get(format!(
            "{API_BASE}/music-history?fullModelsCount={FULL_MODELS}"
        ))
        .header(AUTHORIZATION, auth_header(token)?)
        .header("X-Yandex-Music-Client", MUSIC_CLIENT)
        .send()
        .await
        .map_err(NetError::from)?;
    let status = response.status();
    let body = response.text().await.map_err(NetError::from)?;
    Ok((status, body))
}

/// Подставляет догруженные треки; не найденные и недоступные (без названия)
/// отбрасываются, пустые группы и дни — тоже.
fn resolve(days: Vec<RawDay>, loaded: &[Track]) -> Vec<HistoryDay> {
    let find = |id: &str| loaded.iter().find(|track| track.id == id).cloned();
    days.into_iter()
        .filter_map(|day| {
            let items: Vec<HistoryItem> = day
                .items
                .into_iter()
                .filter_map(|item| {
                    let tracks: Vec<Track> = item
                        .tracks
                        .into_iter()
                        .filter_map(|slot| match slot {
                            Slot::Full(track) => Some(track),
                            Slot::Id(id) => find(&id),
                        })
                        .filter(|track| track.title.is_some())
                        .collect();
                    (!tracks.is_empty()).then_some(HistoryItem {
                        context: item.context,
                        tracks,
                    })
                })
                .collect();
            (!items.is_empty()).then_some(HistoryDay {
                date: day.date,
                items,
            })
        })
        .collect()
}

fn parse_history(status: StatusCode, body: &str) -> Result<Vec<RawDay>, ApiError> {
    check_status(status)?;
    let envelope: Value = serde_json::from_str(body).map_err(|_| ApiError::InvalidResponse)?;
    let tabs = envelope
        .get("result")
        .and_then(|result| result.get("historyTabs"))
        .and_then(Value::as_array)
        .ok_or(ApiError::InvalidResponse)?;
    let mut budget = MAX_TRACKS;
    let mut days = Vec::new();
    for tab in tabs.iter().take(MAX_DAYS) {
        if budget == 0 {
            break;
        }
        let date = tab.get("date").and_then(Value::as_str).and_then(parse_date);
        let mut items = Vec::new();
        for item in tab
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            // Треки важнее подписи: группа без понятного контекста остаётся.
            let context = item
                .get("context")
                .and_then(parse_context)
                .unwrap_or_else(|| HistoryContext::Other(UNKNOWN_CONTEXT.to_owned()));
            let tracks: Vec<Slot> = item
                .get("tracks")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(parse_slot)
                .take(budget)
                .collect();
            budget = budget.saturating_sub(tracks.len());
            if !tracks.is_empty() {
                items.push(RawItem { context, tracks });
            }
        }
        if !items.is_empty() {
            days.push(RawDay { date, items });
        }
    }
    Ok(days)
}

/// `{type, data:{itemId, fullModel}}` у трека.
fn parse_slot(value: &Value) -> Option<Slot> {
    let data = value.get("data")?;
    if let Some(track) = data.get("fullModel").and_then(parse_track) {
        return Some(Slot::Full(track));
    }
    let id = data.get("itemId")?.get("trackId").and_then(id_text)?;
    Some(Slot::Id(id))
}

/// `{type, data:{itemId, fullModel}}` у контекста. `fullModel` — обёртка:
/// `{album:{…}}`, `{artist:{…}}`, `{playlist:{…}}`; если обёртки нет, поля
/// берутся с верхнего уровня `fullModel` (запасной путь).
fn parse_context(value: &Value) -> Option<HistoryContext> {
    let kind = value.get("type").and_then(Value::as_str)?;
    let data = value.get("data");
    let item_id = data.and_then(|data| data.get("itemId"));
    let full = data.and_then(|data| data.get("fullModel"));
    // Сама модель внутри обёртки.
    let model = |key: &str| full.and_then(|full| full.get(key));
    let text = |source: Option<&Value>, key: &str| {
        source
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .and_then(clean)
    };
    // Подпись: из обёртки, иначе с верхнего уровня.
    let title = |wrapper: &str, key: &str| text(model(wrapper), key).or_else(|| text(full, key));
    // Идентификатор лежит в `itemId` (строкой или объектом `{id}`), в модели
    // внутри обёртки или в самой `fullModel`.
    let single_id = |wrapper: &str| {
        item_id
            .and_then(|id| id.get("id").or(Some(id)).and_then(numeric_id))
            .or_else(|| {
                model(wrapper)
                    .and_then(|model| model.get("id"))
                    .and_then(numeric_id)
            })
            .or_else(|| full.and_then(|full| full.get("id")).and_then(numeric_id))
    };
    Some(match kind {
        "album" => HistoryContext::Album {
            id: single_id("album")?,
            title: title("album", "title").unwrap_or_else(|| "Альбом".to_owned()),
        },
        "artist" => HistoryContext::Artist {
            id: single_id("artist")?,
            name: title("artist", "name").unwrap_or_else(|| "Исполнитель".to_owned()),
        },
        "playlist" => {
            let playlist = model("playlist");
            let field = |key: &str| playlist.and_then(|playlist| playlist.get(key));
            let owner = item_id
                .and_then(|id| id.get("uid"))
                .and_then(numeric_id)
                .or_else(|| {
                    field("owner")
                        .and_then(|owner| owner.get("uid"))
                        .and_then(numeric_id)
                })
                .or_else(|| field("uid").and_then(numeric_id))
                .or_else(|| {
                    full.and_then(|full| full.get("owner"))
                        .and_then(|owner| owner.get("uid"))
                        .and_then(numeric_id)
                })?;
            let kind = item_id
                .and_then(|id| id.get("kind"))
                .and_then(numeric_id)
                .or_else(|| field("kind").and_then(numeric_id))
                .or_else(|| full.and_then(|full| full.get("kind")).and_then(numeric_id))?;
            HistoryContext::Playlist {
                owner,
                kind,
                title: title("playlist", "title").unwrap_or_else(|| "Плейлист".to_owned()),
            }
        }
        "wave" => HistoryContext::Wave,
        _ => HistoryContext::Other(
            title(kind, "title")
                .or_else(|| title(kind, "name"))
                .unwrap_or_else(|| "Подборка".to_owned()),
        ),
    })
}

/// `2026-11-12` (после даты может идти время) → год, месяц, день.
pub fn parse_date(text: &str) -> Option<Ymd> {
    let date = text.get(..10)?;
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day) && parts.next().is_none())
        .then_some((year, month, day))
}

/// Номер дня от 1970-01-01 (григорианский календарь).
pub(crate) fn days_from_civil((year, month, day): Ymd) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Дата по номеру дня.
pub(crate) fn civil_from_days(days: i64) -> Ymd {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).unwrap_or(1970);
    (year, month, day)
}

/// Сегодняшняя дата по UTC (часового пояса без внешних крейтов не знаем).
pub fn today_utc() -> Ymd {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    civil_from_days(i64::try_from(secs / 86_400).unwrap_or(0))
}

/// Подпись дня: «Сегодня», «Вчера», «12 ноября» (с годом, если он не
/// нынешний). Без даты — «Раньше».
pub fn day_label(date: Option<Ymd>, today: Ymd) -> String {
    const MONTHS: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let Some((year, month, day)) = date else {
        return "Раньше".to_owned();
    };
    match days_from_civil(today) - days_from_civil((year, month, day)) {
        0 => "Сегодня".to_owned(),
        1 => "Вчера".to_owned(),
        _ => {
            let name = usize::try_from(month - 1)
                .ok()
                .and_then(|index| MONTHS.get(index))
                .copied()
                .unwrap_or("");
            if year == today.0 {
                format!("{day} {name}")
            } else {
                format!("{day} {name} {year}")
            }
        }
    }
}

/// Дата `days` дней назад от `today`: для готовых ответов хука.
#[cfg(any(test, debug_assertions))]
fn days_ago(today: Ymd, days: i64) -> Ymd {
    civil_from_days(days_from_civil(today) - days)
}

/// Готовые ответы для отладочного хука `PLASTINKA_TEST_HISTORY`.
#[cfg(any(test, debug_assertions))]
mod fixtures {
    use serde_json::{Value, json};

    use super::{Ymd, days_ago};

    #[cfg(debug_assertions)]
    pub const NAMES: &[&str] = &["sample", "empty", "error", "slow"];

    /// Полная модель трека и его запись в группе.
    fn full(id: u64, title: &str, artist: (u64, &str), album: u64) -> Value {
        let model = json!({
            "id": id.to_string(), "realId": id.to_string(), "title": title,
            "available": true, "durationMs": (id % 300 + 60) * 1000,
            "coverUri": format!("avatars.example/{album}/%%"),
            "artists": [{"id": artist.0, "name": artist.1}],
            "albums": [{"id": album, "title": format!("Альбом {album}")}],
        });
        json!({"type": "track", "data": {
            "itemId": {"trackId": id.to_string(), "albumId": album.to_string()},
            "fullModel": model}})
    }

    fn bare(id: &str, album: &str) -> Value {
        json!({"type": "track", "data": {"itemId": {"trackId": id, "albumId": album}}})
    }

    /// Ответ `sample` на день `today`: сегодня, вчера и неделей раньше.
    pub fn sample(today: Ymd) -> Value {
        let date = |days: i64| {
            let (y, m, d) = days_ago(today, days);
            format!("{y:04}-{m:02}-{d:02}")
        };
        json!({"result": {"historyTabs": [
            {"date": date(0), "items": [
                {"context": {"type": "album", "data": {
                    "itemId": {"id": "10101"},
                    "fullModel": {
                        "album": {"id": 10101, "title": "Камнем по голове"},
                        "available": true}}},
                 "tracks": [
                    full(29_238_706, "Дурак и молния", (41052, "Король и Шут"), 10101),
                    full(900_001, "Прыгну со скалы", (41052, "Король и Шут"), 10101),
                 ]},
                {"context": {"type": "wave", "data": {
                    "itemId": {"seeds": ["user:onyourwave"]},
                    "fullModel": {"wave": {}, "simpleWaveBackgroundColor": "#112233"}}},
                 "tracks": [
                    // Без полной модели: догружается по id (`PLASTINKA_TEST_LIKES`).
                    bare("7019818", "777"),
                    full(700_001, "Волновой трек", (853_465, "Tame Impala"), 3),
                 ]},
            ]},
            {"date": date(1), "items": [
                {"context": {"type": "playlist", "data": {
                    "itemId": {"uid": "1000", "kind": "3"},
                    "fullModel": {
                        "playlist": {"title": "Утренний", "kind": 3, "uid": 1000,
                                     "owner": {"uid": 1000}},
                        "available": true, "tracksCount": 5}}},
                 "tracks": [full(900_002, "Утро", (1001, "Оркестр"), 55)]},
                {"context": {"type": "artist", "data": {
                    "itemId": {"id": "853465"},
                    "fullModel": {"artist": {"id": 853_465, "name": "Tame Impala"},
                                  "available": true}}},
                 "tracks": [
                    full(900_003, "Let It Happen", (853_465, "Tame Impala"), 66),
                    full(900_004, "The Less I Know the Better", (853_465, "Tame Impala"), 66),
                 ]},
            ]},
            {"date": date(8), "items": [
                {"context": {"type": "album", "data": {
                    "itemId": {"id": "777"},
                    "fullModel": {"album": {"id": 777, "title": "Старый альбом"}}}},
                 "tracks": [full(900_005, "Давно", (5, "Солистка"), 777)]},
            ]},
        ]}})
    }

    pub fn empty() -> Value {
        json!({"result": {"historyTabs": []}})
    }
}

/// Хук `PLASTINKA_TEST_HISTORY`: готовые ответы вместо сервиса.
#[cfg(debug_assertions)]
mod test_hook {
    use reqwest::StatusCode;

    use super::{ApiError, fixtures, today_utc};

    pub async fn reply(token: &str) -> Result<Option<(StatusCode, String)>, ApiError> {
        let Some(name) = crate::api::test_hook("PLASTINKA_TEST_HISTORY", token)? else {
            return Ok(None);
        };
        if name == "slow" {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
        Ok(Some(match name.as_str() {
            "sample" | "slow" => (StatusCode::OK, fixtures::sample(today_utc()).to_string()),
            "empty" => (StatusCode::OK, fixtures::empty().to_string()),
            "error" => (StatusCode::SERVICE_UNAVAILABLE, String::new()),
            _ => {
                return Err(crate::api::unknown_fixture(
                    "PLASTINKA_TEST_HISTORY",
                    fixtures::NAMES,
                ));
            }
        }))
    }
}

/// Отладочная команда `history-check`: форма ответа истории и то, что из него
/// видит наш разбор. В отчёт попадают только ключи, типы, счётчики, значения
/// `type`, маски дат и подписи дней: ни id, ни названий, ни имён, ни текста тела.
#[cfg(any(test, debug_assertions))]
#[cfg_attr(not(debug_assertions), allow(dead_code))]
mod check {
    use std::collections::{BTreeMap, BTreeSet};

    use reqwest::StatusCode;
    use serde_json::Value;

    use super::{
        ApiError, MAX_DAYS, MAX_TRACKS, RawDay, Slot, Track, Ymd, check_status, day_label,
        parse_context, parse_date, parse_history, parse_slot, resolve,
    };

    /// Глубже схему не строим.
    const MAX_DEPTH: usize = 10;
    /// Объект с большим числом ключей — это полная модель: только имена ключей.
    const BIG_OBJECT: usize = 20;
    const MAX_SAMPLES: usize = 10;
    const MAX_VALUE_CHARS: usize = 32;
    const MAX_KEY_CHARS: usize = 40;
    const MAX_BIG_KEYS: usize = 120;

    fn type_name(value: &Value) -> &'static str {
        match value {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "число",
            Value::String(_) => "строка",
            Value::Array(_) => "массив",
            Value::Object(_) => "объект",
        }
    }

    /// Ключ для вывода: цифровые и очень длинные (похожие на id) скрываем.
    fn shown_key(key: &str) -> String {
        let digits = !key.is_empty() && key.chars().all(|c| c.is_ascii_digit());
        if digits || key.chars().count() > MAX_KEY_CHARS {
            "<id>".to_owned()
        } else {
            key.to_owned()
        }
    }

    /// Значение, которое можно показать: короткое и из безопасных символов.
    fn safe_value(text: &str) -> String {
        let fits = !text.is_empty()
            && text.chars().count() <= MAX_VALUE_CHARS
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if fits {
            text.to_owned()
        } else {
            "…".to_owned()
        }
    }

    /// Маска даты: цифры → `9`, прочее печатное ASCII как есть.
    fn date_mask(text: &str) -> String {
        text.chars()
            .take(MAX_KEY_CHARS)
            .map(|c| {
                if c.is_ascii_digit() {
                    '9'
                } else if c.is_ascii_graphic() {
                    c
                } else {
                    '?'
                }
            })
            .collect()
    }

    /// Объединённая схема всех значений в одном месте JSON.
    #[derive(Default)]
    struct Node {
        kinds: BTreeMap<&'static str, usize>,
        /// Объекты, в которые спустились (без больших).
        small_objects: usize,
        keys: BTreeMap<String, (usize, Node)>,
        big_keys: BTreeSet<String>,
        arrays: usize,
        elements: usize,
        len_min: usize,
        len_max: usize,
        items: Option<Box<Node>>,
        samples: BTreeSet<String>,
        sample_overflow: bool,
        sample_label: &'static str,
        cut: bool,
    }

    impl Node {
        fn add(&mut self, value: &Value, key: &str, depth: usize) {
            *self.kinds.entry(type_name(value)).or_default() += 1;
            match value {
                Value::String(text) => match key {
                    "type" => self.sample("значения", safe_value(text)),
                    "date" => self.sample("маска", date_mask(text)),
                    _ => {}
                },
                Value::Object(map) => {
                    if depth >= MAX_DEPTH {
                        self.cut = true;
                    } else if map.len() > BIG_OBJECT {
                        self.big_keys.extend(map.keys().map(|k| shown_key(k)));
                    } else {
                        self.small_objects += 1;
                        for (name, child) in map {
                            let name = shown_key(name);
                            let entry = self.keys.entry(name.clone()).or_default();
                            entry.0 += 1;
                            entry.1.add(child, &name, depth + 1);
                        }
                    }
                }
                Value::Array(list) => {
                    let len = list.len();
                    if self.arrays == 0 {
                        self.len_min = len;
                        self.len_max = len;
                    } else {
                        self.len_min = self.len_min.min(len);
                        self.len_max = self.len_max.max(len);
                    }
                    self.arrays += 1;
                    self.elements += len;
                    if depth >= MAX_DEPTH {
                        self.cut = true;
                    } else {
                        let items = self.items.get_or_insert_with(Box::default);
                        for child in list {
                            items.add(child, "", depth + 1);
                        }
                    }
                }
                Value::Null | Value::Bool(_) | Value::Number(_) => {}
            }
        }

        fn sample(&mut self, label: &'static str, text: String) {
            self.sample_label = label;
            if self.samples.len() < MAX_SAMPLES || self.samples.contains(&text) {
                self.samples.insert(text);
            } else {
                self.sample_overflow = true;
            }
        }

        /// Строки схемы: сам узел, затем вложенные.
        fn render(&self, label: &str, suffix: &str, level: usize, out: &mut Vec<String>) {
            let kinds = if self.kinds.len() == 1 {
                self.kinds.keys().copied().collect::<Vec<_>>().join(", ")
            } else {
                self.kinds
                    .iter()
                    .map(|(kind, count)| format!("{kind} ×{count}"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            let mut line = format!("{}{label}: {kinds}{suffix}", "  ".repeat(level));
            if self.arrays > 0 {
                line.push_str(&format!(
                    " [{}], длина {}..{}",
                    self.elements, self.len_min, self.len_max
                ));
            }
            if !self.big_keys.is_empty() {
                let names: Vec<&str> = self
                    .big_keys
                    .iter()
                    .take(MAX_BIG_KEYS)
                    .map(String::as_str)
                    .collect();
                let more = if self.big_keys.len() > MAX_BIG_KEYS {
                    ", …"
                } else {
                    ""
                };
                line.push_str(&format!(
                    ", ключей больше {BIG_OBJECT}: {}{more}",
                    names.join(", ")
                ));
            }
            if !self.samples.is_empty() {
                let more = if self.sample_overflow { ", …" } else { "" };
                line.push_str(&format!(
                    ", {}: {}{more}",
                    self.sample_label,
                    self.samples.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            if self.cut {
                line.push_str(", глубже не показано");
            }
            out.push(line);
            for (name, (count, node)) in &self.keys {
                let suffix = if *count == self.small_objects {
                    String::new()
                } else {
                    format!(" ({count} из {})", self.small_objects)
                };
                node.render(name, &suffix, level + 1, out);
            }
            // Пустой массив: элементов нет, показывать нечего.
            if let Some(items) = self.items.as_ref().filter(|items| !items.kinds.is_empty()) {
                items.render("[]", "", level + 1, out);
            }
        }
    }

    /// Схема всего тела: ключи и типы, без значений.
    pub fn schema_lines(value: &Value) -> Vec<String> {
        let mut root = Node::default();
        root.add(value, "", 0);
        let mut out = Vec::new();
        root.render("(корень)", "", 1, &mut out);
        out
    }

    /// Значения `context.type` у пропущенных групп одной строкой.
    fn types_text(types: &BTreeSet<String>, overflow: bool) -> String {
        let list: Vec<&str> = types.iter().map(String::as_str).collect();
        format!("{}{}", list.join(", "), if overflow { ", …" } else { "" })
    }

    fn count_slots(days: &[RawDay]) -> usize {
        days.iter()
            .flat_map(|day| &day.items)
            .map(|item| item.tracks.len())
            .sum()
    }

    /// Отчёт по ответу: код, схема и разбор. Второе значение — результат
    /// `parse_history`, если разбор принял ответ.
    pub fn describe(
        status: StatusCode,
        body: &str,
        today: Ymd,
    ) -> (Vec<String>, Option<Vec<RawDay>>) {
        let mut lines = vec![format!(
            "HTTP {}, тело {} байт",
            status.as_u16(),
            body.len()
        )];
        let Ok(value) = serde_json::from_str::<Value>(body) else {
            lines.push("Тело не JSON (или пустое).".to_owned());
            if let Err(err) = check_status(status) {
                lines.push(format!("Наш разбор отклонит ответ: {err}"));
            }
            return (lines, None);
        };
        lines.push("Схема JSON:".to_owned());
        lines.extend(schema_lines(&value));
        lines.push("Что видит наш разбор:".to_owned());
        if let Err(err) = check_status(status) {
            lines.push(format!("  Наш разбор отклонит ответ: {err}"));
            return (lines, None);
        }
        let Some(tabs) = value
            .get("result")
            .and_then(|result| result.get("historyTabs"))
            .and_then(Value::as_array)
        else {
            lines.push("  Нет массива result.historyTabs: «непонятный ответ».".to_owned());
            return (lines, None);
        };
        lines.push(format!(
            "  Вкладок дней всего: {}, разбираем первые {}",
            tabs.len(),
            tabs.len().min(MAX_DAYS)
        ));
        for tab in tabs.iter().take(MAX_DAYS) {
            lines.push(describe_tab(tab, today));
        }
        match parse_history(status, body) {
            Ok(days) => {
                let groups: usize = days.iter().map(|day| day.items.len()).sum();
                lines.push(format!(
                    "  Итог parse_history: дней {}, групп {groups}, треков {} (лимит {MAX_TRACKS})",
                    days.len(),
                    count_slots(&days)
                ));
                (lines, Some(days))
            }
            Err(err) => {
                lines.push(format!("  parse_history отклонил ответ: {err}"));
                (lines, None)
            }
        }
    }

    /// Строка про один день по тем же шагам, что у `parse_history`.
    fn describe_tab(tab: &Value, today: Ymd) -> String {
        let date = tab.get("date").and_then(Value::as_str).and_then(parse_date);
        let label = match date {
            Some(_) => day_label(date, today),
            None => "без даты".to_owned(),
        };
        let items = tab
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (mut parsed, mut unparsed) = (0_usize, 0_usize);
        let (mut full, mut ids, mut unread) = (0_usize, 0_usize, 0_usize);
        let mut types = BTreeSet::new();
        let mut overflow = false;
        for item in items {
            if item.get("context").and_then(parse_context).is_some() {
                parsed += 1;
            } else {
                unparsed += 1;
                let kind = item
                    .get("context")
                    .and_then(|context| context.get("type"))
                    .and_then(Value::as_str)
                    .map_or_else(|| "(нет type)".to_owned(), safe_value);
                if types.len() < MAX_SAMPLES || types.contains(&kind) {
                    types.insert(kind);
                } else {
                    overflow = true;
                }
            }
            let tracks = item
                .get("tracks")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            for track in tracks {
                match parse_slot(track) {
                    Some(Slot::Full(_)) => full += 1,
                    Some(Slot::Id(_)) => ids += 1,
                    None => unread += 1,
                }
            }
        }
        let unparsed_text = if unparsed > 0 {
            format!(
                " (контекст не разобран, треки сохранены; type: {})",
                types_text(&types, overflow)
            )
        } else {
            String::new()
        };
        format!(
            "  {label}: групп {}, контекст разобран {parsed}, не разобран {unparsed}{unparsed_text}; \
             треков: полная модель {full}, только id {ids}, не разобрано {unread}",
            items.len()
        )
    }

    /// Итог после догрузки треков «только id» и `resolve`.
    pub fn after_load(
        days: Vec<RawDay>,
        requested: usize,
        loaded: Result<Vec<Track>, ApiError>,
    ) -> Vec<String> {
        let before = count_slots(&days);
        let mut lines = vec!["После догрузки:".to_owned()];
        let loaded = match loaded {
            Ok(tracks) => {
                lines.push(format!(
                    "  Запрошено id: {requested}, получено моделей: {}",
                    tracks.len()
                ));
                tracks
            }
            Err(err) => {
                lines.push(format!("  Догрузка не удалась: {err}"));
                Vec::new()
            }
        };
        let resolved = resolve(days, &loaded);
        let groups: usize = resolved.iter().map(|day| day.items.len()).sum();
        let tracks: usize = resolved
            .iter()
            .flat_map(|day| &day.items)
            .map(|item| item.tracks.len())
            .sum();
        lines.push(format!(
            "  Итог: дней {}, групп {groups}, треков {tracks}; отброшено {} (не найдены или без названия)",
            resolved.len(),
            before.saturating_sub(tracks)
        ));
        lines
    }
}

/// Отладка: отчёт о форме ответа истории и о том, что видит наш разбор.
/// Только чтение. Запрос и хук `PLASTINKA_TEST_HISTORY` те же, что у
/// `fetch_history`.
#[cfg(debug_assertions)]
pub async fn history_check(http: &reqwest::Client, token: &str) -> Result<Vec<String>, ApiError> {
    let (status, body) = request(http, token).await?;
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(ApiError::Unauthorized);
    }
    let (mut lines, days) = check::describe(status, &body, today_utc());
    let Some(days) = days else {
        return Ok(lines);
    };
    let missing = missing_ids(&days);
    let loaded = if missing.is_empty() {
        Ok(Vec::new())
    } else {
        fetch_tracks(http, token, &missing, |_| {}).await
    };
    lines.extend(check::after_load(days, missing.len(), loaded));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Ymd = (2026, 11, 12);

    fn parsed(name: &str) -> Vec<RawDay> {
        let body = match name {
            "empty" => fixtures::empty(),
            _ => fixtures::sample(TODAY),
        };
        parse_history(StatusCode::OK, &body.to_string()).unwrap()
    }

    #[test]
    fn sample_is_grouped_by_day_and_context() {
        let days = parsed("sample");
        assert_eq!(days.len(), 3);
        assert_eq!(days.first().and_then(|day| day.date), Some(TODAY));
        let first = days.first().unwrap();
        assert_eq!(first.items.len(), 2);
        assert!(matches!(
            first.items.first().map(|item| &item.context),
            Some(HistoryContext::Album { id, title }) if id == "10101" && title == "Камнем по голове"
        ));
        assert_eq!(
            first.items.get(1).map(|item| &item.context),
            Some(&HistoryContext::Wave)
        );
        // Трек без полной модели остаётся идентификатором.
        let wave = first.items.get(1).unwrap();
        assert!(matches!(wave.tracks.first(), Some(Slot::Id(id)) if id == "7019818"));
        assert!(matches!(wave.tracks.get(1), Some(Slot::Full(_))));
        let second = days.get(1).unwrap();
        assert!(matches!(
            second.items.first().map(|item| &item.context),
            Some(HistoryContext::Playlist { owner, kind, title })
                if owner == "1000" && kind == "3" && title == "Утренний"
        ));
        assert!(matches!(
            second.items.get(1).map(|item| &item.context),
            Some(HistoryContext::Artist { id, name }) if id == "853465" && name == "Tame Impala"
        ));
    }

    #[test]
    fn missing_tracks_are_filled_in_and_unavailable_dropped() {
        let days = parsed("sample");
        let mut found = parse_track(&serde_json::json!({
            "id": "7019818", "title": "Sempre libera", "available": true,
            "artists": [{"id": 5, "name": "Солистка"}], "albums": [{"id": 777}]
        }))
        .unwrap();
        found.title = Some("Sempre libera".to_owned());
        let full = resolve(days, &[found]);
        let wave = full.first().unwrap().items.get(1).unwrap();
        assert_eq!(wave.tracks.len(), 2);
        assert_eq!(
            wave.tracks.first().map(|track| track.id.as_str()),
            Some("7019818")
        );
        // Без догруженного трека остаётся только полная модель.
        let without = resolve(parsed("sample"), &[]);
        let wave = without.first().unwrap().items.get(1).unwrap();
        assert_eq!(wave.tracks.len(), 1);
    }

    #[test]
    fn empty_history_and_garbage() {
        assert!(parsed("empty").is_empty());
        for body in [
            "не json",
            "{}",
            r#"{"result":{}}"#,
            r#"{"result":{"historyTabs":5}}"#,
        ] {
            assert!(matches!(
                parse_history(StatusCode::OK, body),
                Err(ApiError::InvalidResponse)
            ));
        }
        // Мусор внутри: элементы пропускаются, остальное живёт.
        let body = r#"{"result":{"historyTabs":[
            "мусор",
            {"date":"плохая","items":[
                5,
                {"context":{"type":"album","data":{}},"tracks":[]},
                {"context":{"type":"wave"},"tracks":[
                    {"data":{}}, {"data":{"itemId":{"trackId":"42"}}}, 7]}
            ]}
        ]}}"#;
        let days = parse_history(StatusCode::OK, body).unwrap();
        assert_eq!(days.len(), 1);
        assert_eq!(days.first().and_then(|day| day.date), None);
        let item = days.first().and_then(|day| day.items.first()).unwrap();
        assert_eq!(item.context, HistoryContext::Wave);
        assert!(matches!(item.tracks.as_slice(), [Slot::Id(id)] if id == "42"));
    }

    #[test]
    fn errors_are_mapped() {
        assert!(matches!(
            parse_history(StatusCode::SERVICE_UNAVAILABLE, ""),
            Err(ApiError::Server(503))
        ));
        assert!(matches!(
            parse_history(StatusCode::UNAUTHORIZED, ""),
            Err(ApiError::Unauthorized)
        ));
    }

    #[test]
    fn unknown_context_gets_a_title() {
        let value = serde_json::json!({"type": "various", "data": {"fullModel": {"title": "Подборка дня"}}});
        assert_eq!(
            parse_context(&value),
            Some(HistoryContext::Other("Подборка дня".to_owned()))
        );
        // Альбом без идентификатора — не контекст.
        assert_eq!(parse_context(&serde_json::json!({"type": "album"})), None);
        assert_eq!(parse_context(&serde_json::json!({"data": {}})), None);
    }

    #[test]
    fn labels_of_contexts() {
        let album = HistoryContext::Album {
            id: "1".into(),
            title: "Т".into(),
        };
        assert_eq!(album.label(), "Альбом «Т»");
        assert_eq!(HistoryContext::Wave.label(), "Моя волна");
        assert_eq!(HistoryContext::Liked.label(), "Мне нравится");
        assert_eq!(HistoryContext::History.label(), "История");
        let playlist = HistoryContext::Playlist {
            owner: "1".into(),
            kind: "2".into(),
            title: "П".into(),
        };
        assert_eq!(playlist.label(), "Плейлист «П»");
        let artist = HistoryContext::Artist {
            id: "1".into(),
            name: "И".into(),
        };
        assert_eq!(artist.label(), "Исполнитель И");
    }

    #[test]
    fn dates_are_parsed_and_labelled() {
        assert_eq!(parse_date("2026-11-12"), Some((2026, 11, 12)));
        assert_eq!(
            parse_date("2026-11-12T10:00:00+03:00"),
            Some((2026, 11, 12))
        );
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("вчера"), None);
        assert_eq!(parse_date("2026-11"), None);
        assert_eq!(day_label(Some(TODAY), TODAY), "Сегодня");
        assert_eq!(day_label(Some((2026, 11, 11)), TODAY), "Вчера");
        assert_eq!(day_label(Some((2026, 11, 4)), TODAY), "4 ноября");
        assert_eq!(day_label(Some((2025, 12, 31)), TODAY), "31 декабря 2025");
        assert_eq!(day_label(None, TODAY), "Раньше");
        // Граница месяца и года.
        assert_eq!(day_label(Some((2026, 2, 28)), (2026, 3, 1)), "Вчера");
        assert_eq!(day_label(Some((2025, 12, 31)), (2026, 1, 1)), "Вчера");
        assert_eq!(days_ago((2026, 3, 1), 1), (2026, 2, 28));
        assert_eq!(civil_from_days(days_from_civil(TODAY)), TODAY);
    }

    #[test]
    fn budget_limits_tracks() {
        let mut tracks = Vec::new();
        for n in 0..(MAX_TRACKS + 20) {
            tracks.push(serde_json::json!({"data": {"itemId": {"trackId": n.to_string()}}}));
        }
        let body = serde_json::json!({"result": {"historyTabs": [
            {"date": "2026-11-12", "items": [
                {"context": {"type": "wave"}, "tracks": tracks}]}]}});
        let days = parse_history(StatusCode::OK, &body.to_string()).unwrap();
        let count: usize = days
            .iter()
            .flat_map(|day| &day.items)
            .map(|item| item.tracks.len())
            .sum();
        assert_eq!(count, MAX_TRACKS);
    }

    #[test]
    fn schema_shows_keys_types_and_counters_without_values() {
        let text = check::schema_lines(&fixtures::sample(TODAY)).join("\n");
        for key in ["historyTabs", "items", "context", "tracks", "fullModel"] {
            assert!(text.contains(key), "нет ключа {key}");
        }
        assert!(text.contains("fullModel: объект (7 из 8)"));
        assert!(text.contains("значения: album, artist, playlist, wave"));
        assert!(text.contains("маска: 9999-99-99"));
        for secret in [
            "29238706",
            "Дурак и молния",
            "Камнем по голове",
            "Король и Шут",
            "7019818",
            "Tame Impala",
        ] {
            assert!(!text.contains(secret), "в схеме просочилось {secret}");
        }
    }

    #[test]
    fn schema_hides_ids_big_objects_and_odd_values() {
        let mut big = serde_json::Map::new();
        for n in 0..25 {
            big.insert(format!("key{n}"), serde_json::json!(n));
        }
        let value = serde_json::json!({
            "12345": 1,
            "x".repeat(41): "a",
            "type": "очень странный тип с пробелами",
            "date": "2026-11-12T10:00:00+03:00",
            "model": big,
            "mixed": [1, "a", null],
        });
        let text = check::schema_lines(&value).join("\n");
        assert!(text.contains("<id>"));
        assert!(!text.contains("12345"));
        assert!(!text.contains(&"x".repeat(41)));
        assert!(text.contains("значения: …"));
        assert!(text.contains("маска: 9999-99-99T99:99:99+99:99"));
        assert!(text.contains("model: объект, ключей больше 20: key0,"));
        assert!(!text.contains("model: объект\n"));
        assert!(text.contains("null ×1 | строка ×1 | число ×1"));
    }

    #[test]
    fn report_counts_skipped_groups_and_unreadable_tracks() {
        let body = serde_json::json!({"result": {"historyTabs": [
            {"date": "2026-11-12", "items": [
                {"context": {"type": "album"}, "tracks": [{"data": {"itemId": {"trackId": "7"}}}]},
                {"context": {"type": "wave"}, "tracks": [
                    {"data": {"itemId": {"trackId": "42"}}}, {"nope": 1}]},
            ]},
            {"items": []},
        ]}});
        let (lines, days) = check::describe(StatusCode::OK, &body.to_string(), TODAY);
        let text = lines.join("\n");
        assert!(text.contains("HTTP 200"));
        assert!(text.contains("Вкладок дней всего: 2"));
        assert!(text.contains(
            "Сегодня: групп 2, контекст разобран 1, не разобран 1 (контекст не разобран, треки сохранены; type: album);"
        ));
        assert!(text.contains("полная модель 0, только id 2, не разобрано 1"));
        assert!(text.contains("без даты: групп 0"));
        assert!(text.contains("Итог parse_history: дней 1, групп 2, треков 2"));
        let days = days.unwrap();
        // Догрузка не удалась: трек отбрасывается, ошибка — строкой.
        let lines = check::after_load(days, 1, Err(ApiError::Unauthorized));
        let text = lines.join("\n");
        assert!(text.contains("Догрузка не удалась"));
        assert!(text.contains("дней 0, групп 0, треков 0; отброшено 2"));
    }

    #[test]
    fn report_handles_bad_bodies() {
        let (lines, days) = check::describe(StatusCode::OK, "не json", TODAY);
        assert!(days.is_none());
        let text = lines.join("\n");
        assert!(text.contains("тело 9 байт"));
        assert!(text.contains("Тело не JSON"));
        assert!(!text.contains("не json"));
        let (lines, days) = check::describe(StatusCode::OK, "{}", TODAY);
        assert!(days.is_none());
        assert!(lines.join("\n").contains("Нет массива result.historyTabs"));
        let (lines, _) = check::describe(StatusCode::SERVICE_UNAVAILABLE, "{}", TODAY);
        assert!(lines.join("\n").contains("код 503"));
    }

    #[test]
    fn flat_full_model_is_still_understood() {
        // Запасной путь: поля прямо в `fullModel`, без обёртки.
        let album = serde_json::json!({"type": "album", "data": {
            "itemId": {"id": "5"}, "fullModel": {"id": 5, "title": "Плоский"}}});
        assert_eq!(
            parse_context(&album),
            Some(HistoryContext::Album {
                id: "5".into(),
                title: "Плоский".into()
            })
        );
        let playlist = serde_json::json!({"type": "playlist", "data": {
            "fullModel": {"title": "Старый", "kind": 3, "owner": {"uid": 9}}}});
        assert_eq!(
            parse_context(&playlist),
            Some(HistoryContext::Playlist {
                owner: "9".into(),
                kind: "3".into(),
                title: "Старый".into()
            })
        );
    }

    #[test]
    fn wrapped_full_model_gives_titles_and_ids() {
        // Обёртка без `itemId`: идентификаторы берутся из модели внутри.
        let album = serde_json::json!({"type": "album", "data": {
            "fullModel": {"album": {"id": 5, "title": "Обёрнутый"}}}});
        assert_eq!(
            parse_context(&album).map(|c| c.label()),
            Some("Альбом «Обёрнутый»".to_owned())
        );
        let artist = serde_json::json!({"type": "artist", "data": {
            "fullModel": {"artist": {"id": "7", "name": "Имя"}}}});
        assert_eq!(
            parse_context(&artist),
            Some(HistoryContext::Artist {
                id: "7".into(),
                name: "Имя".into()
            })
        );
        let playlist = serde_json::json!({"type": "playlist", "data": {
            "fullModel": {"playlist": {"title": "Т", "kind": 12, "uid": 34}}}});
        assert_eq!(
            parse_context(&playlist),
            Some(HistoryContext::Playlist {
                owner: "34".into(),
                kind: "12".into(),
                title: "Т".into()
            })
        );
    }

    #[test]
    fn group_with_unclear_context_keeps_its_tracks() {
        let track = |id: &str| serde_json::json!({"data": {"itemId": {"trackId": id}}});
        let body = serde_json::json!({"result": {"historyTabs": [{"date": "2026-11-12", "items": [
            {"context": null, "tracks": [track("1")]},
            {"tracks": [track("2")]},
            {"context": {"data": {}}, "tracks": [track("3")]},
            {"context": {"type": "album", "data": {}}, "tracks": [track("4")]},
            {"context": {"type": "playlist", "data": {"itemId": {}}}, "tracks": [track("5")]},
        ]}]}});
        let days = parse_history(StatusCode::OK, &body.to_string()).unwrap();
        let items = &days.first().unwrap().items;
        assert_eq!(items.len(), 5);
        for item in items {
            assert_eq!(item.context.label(), "Прослушивания");
            assert_eq!(item.tracks.len(), 1);
        }
    }
}
