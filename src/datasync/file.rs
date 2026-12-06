//! Данные устройства и их вид в базе DataSync (спека `docs/api/datasync.md`,
//! §4): коллекция `devices` (запись на устройство) и `days` (запись на
//! устройство и год). Чужие записи читаются строго: любая неточность —
//! запись пропускается. Здесь же вид устройства в кэше `listen_devices.json`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::client::{FieldValue, Record};
use crate::api::Ymd;
use crate::plugins::listen_time::{ListenStats, Streak, date_text, parse_day};
use crate::sync::proto::is_device_id;

/// Версия формата записей.
pub const FORMAT_VERSION: u64 = 1;
pub const DEVICES: &str = "devices";
pub const DAYS: &str = "days";
/// Больше дней в записи устройства быть не может (сто лет с запасом): иначе
/// запись не наша. В записи года — не больше 366.
const MAX_DAYS: usize = 50_000;
const MAX_YEAR_DAYS: usize = 366;
/// Строка поля больше — пропуск записи.
const MAX_FIELD: usize = 256 * 1024;
/// Больше устройств не читаем.
pub const MAX_DEVICES: usize = 50;
const MAX_NAME_CHARS: usize = 64;
const MAX_PLATFORM_CHARS: usize = 16;
/// Имя, если в записи его нет или оно пустое.
const FALLBACK_NAME: &str = "Устройство";

/// Кто выгрузил данные.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// 32 hex в нижнем регистре.
    pub id: String,
    pub name: String,
    /// `windows`, `linux`, `macos`, `android`…
    pub platform: String,
}

/// Данные одного устройства.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStats {
    pub info: DeviceInfo,
    /// Unix-время выгрузки.
    pub updated: u64,
    /// `previous_session` всегда 0: «прошлый сеанс» не выгружается.
    pub stats: ListenStats,
}

/// Ключ записи в таблице отпечатков: `коллекция/идентификатор`.
pub fn record_key(record: &Record) -> String {
    format!("{}/{}", record.collection, record.id)
}

// ------------------------------------------------------------ свои записи

fn streak_text(streak: &Streak) -> String {
    let mut map = Map::new();
    map.insert("count".into(), Value::from(streak.count));
    map.insert("best".into(), Value::from(streak.best));
    if let Some(last) = streak.last.filter(|(year, _, _)| (0..=9999).contains(year)) {
        map.insert("last".into(), Value::from(date_text(last)));
    }
    Value::Object(map).to_string()
}

fn secs_value(secs: u64) -> Value {
    Value::from(secs)
}

/// Запись `devices` этого устройства.
pub fn device_record(device: &DeviceStats) -> Record {
    let int = |number: u64| FieldValue::Int(i64::try_from(number).unwrap_or(i64::MAX));
    Record {
        collection: DEVICES.to_owned(),
        id: device.info.id.clone(),
        fields: vec![
            ("v".to_owned(), FieldValue::Int(1)),
            ("name".to_owned(), FieldValue::Str(device.info.name.clone())),
            (
                "platform".to_owned(),
                FieldValue::Str(device.info.platform.clone()),
            ),
            ("updated".to_owned(), int(device.updated)),
            (
                "streak".to_owned(),
                FieldValue::Str(streak_text(&device.stats.streak)),
            ),
        ],
    }
}

/// Записи `days` этого устройства: по одной на год, где есть данные.
pub fn days_records(info: &DeviceInfo, stats: &ListenStats) -> Vec<Record> {
    let mut years: BTreeMap<i32, Map<String, Value>> = BTreeMap::new();
    for (&(year, month, day), &secs) in &stats.days {
        // Год вне 0000–9999 обратно не прочитать.
        if !(0..=9999).contains(&year) {
            continue;
        }
        years
            .entry(year)
            .or_default()
            .insert(format!("{month:02}-{day:02}"), secs_value(secs));
    }
    years
        .into_iter()
        .map(|(year, days)| Record {
            collection: DAYS.to_owned(),
            id: format!("{}_{year:04}", info.id),
            fields: vec![
                ("device".to_owned(), FieldValue::Str(info.id.clone())),
                ("year".to_owned(), FieldValue::Int(i64::from(year))),
                (
                    "days".to_owned(),
                    FieldValue::Str(Value::Object(days).to_string()),
                ),
            ],
        })
        .collect()
}

fn mix(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
}

/// Отпечаток содержимого записи (FNV-1a), без `updated`: время выгрузки
/// меняется при каждой выгрузке и записью «изменилось» не считается.
pub fn fingerprint(record: &Record) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    mix(&mut hash, record.collection.as_bytes());
    mix(&mut hash, &[0]);
    mix(&mut hash, record.id.as_bytes());
    for (name, value) in record.fields.iter().filter(|(name, _)| name != "updated") {
        mix(&mut hash, &[1]);
        mix(&mut hash, name.as_bytes());
        match value {
            FieldValue::Str(text) => {
                mix(&mut hash, &[2]);
                mix(&mut hash, text.as_bytes());
            }
            FieldValue::Int(number) => {
                mix(&mut hash, &[3]);
                mix(&mut hash, &number.to_le_bytes());
            }
        }
    }
    hash
}

// ------------------------------------------------------------ чужие записи

/// Итог разбора снимка.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decoded {
    /// Остальные устройства по идентификатору (не больше [`MAX_DEVICES`]).
    pub others: BTreeMap<String, DeviceStats>,
    /// Свои записи, если они есть: резервная копия локальной статистики.
    pub own: Option<ListenStats>,
    /// Все записи `days` этого устройства (для удаления при сбросе).
    pub own_days_ids: Vec<String>,
}

/// Серия из JSON-строки `{"count","best","last"}`. Неверное — `None`.
fn parse_streak(text: &str) -> Option<Streak> {
    if text.len() > MAX_FIELD {
        return None;
    }
    let value = serde_json::from_str::<Value>(text).ok()?;
    let map = value.as_object()?;
    let count = map.get("count")?.as_u64()?;
    let best = map.get("best")?.as_u64()?.max(count);
    let last = match map.get("last") {
        None | Some(Value::Null) => None,
        Some(last) => Some(parse_day(last.as_str()?)?),
    };
    Some(Streak { count, best, last })
}

/// Запись `devices` чужого или своего устройства.
fn parse_device(record: &Record) -> Option<(DeviceInfo, u64, Streak)> {
    if record.int("v")? != i64::try_from(FORMAT_VERSION).ok()? {
        return None;
    }
    if !is_device_id(&record.id) {
        return None;
    }
    let text = |key: &str, limit: usize| {
        record
            .text(key)
            .filter(|text| text.len() <= MAX_FIELD)
            .and_then(crate::api::clean)
            .map(|text| text.chars().take(limit).collect::<String>())
    };
    let info = DeviceInfo {
        id: record.id.clone(),
        name: text("name", MAX_NAME_CHARS).unwrap_or_else(|| FALLBACK_NAME.to_owned()),
        platform: text("platform", MAX_PLATFORM_CHARS).unwrap_or_default(),
    };
    let updated = u64::try_from(record.int("updated")?).ok()?;
    let streak = parse_streak(record.text("streak")?)?;
    Some((info, updated, streak))
}

/// Секунды по дням.
type DayMap = BTreeMap<Ymd, u64>;

/// Запись `days`: устройство, год и дни. `device` в поле, `year` и
/// `record_id` обязаны совпадать.
fn parse_days(record: &Record) -> Option<(String, DayMap)> {
    let (device, year_text) = record.id.rsplit_once('_')?;
    if !is_device_id(device)
        || year_text.len() != 4
        || !year_text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let year: i32 = year_text.parse().ok()?;
    if record.text("device")? != device || record.int("year")? != i64::from(year) {
        return None;
    }
    let text = record.text("days")?;
    if text.len() > MAX_FIELD {
        return None;
    }
    let value = serde_json::from_str::<Value>(text).ok()?;
    let object = value.as_object()?;
    if object.len() > MAX_YEAR_DAYS {
        return None;
    }
    let mut days = BTreeMap::new();
    for (key, secs) in object {
        let day = parse_day(&format!("{year:04}-{key}"))?;
        days.insert(day, secs.as_u64()?);
    }
    Some((device.to_owned(), days))
}

/// Разбор снимка. `own_id` — идентификатор этого устройства: его записи
/// идут в `own`, остальные устройства — в `others`.
pub fn decode(records: &[Record], own_id: &str) -> Decoded {
    let mut days: BTreeMap<String, DayMap> = BTreeMap::new();
    let mut own_days_ids = Vec::new();
    let own_prefix = format!("{own_id}_");
    for record in records.iter().filter(|record| record.collection == DAYS) {
        if record.id.starts_with(&own_prefix) {
            own_days_ids.push(record.id.clone());
        }
        if let Some((device, parsed)) = parse_days(record) {
            days.entry(device).or_default().extend(parsed);
        }
    }
    let mut decoded = Decoded {
        own_days_ids,
        ..Decoded::default()
    };
    let mut own_streak = None;
    // Порядок по идентификатору: при лишних устройствах отбор стабилен.
    let mut device_records: Vec<&Record> = records
        .iter()
        .filter(|record| record.collection == DEVICES)
        .collect();
    device_records.sort_by(|a, b| a.id.cmp(&b.id));
    for record in device_records {
        let Some((info, updated, streak)) = parse_device(record) else {
            continue;
        };
        if info.id == own_id {
            own_streak = Some(streak);
            continue;
        }
        if decoded.others.len() >= MAX_DEVICES || decoded.others.contains_key(&info.id) {
            continue;
        }
        let device_days = days.remove(&info.id).unwrap_or_default();
        if device_days.len() > MAX_DAYS {
            continue;
        }
        let stats = ListenStats {
            days: device_days,
            streak,
            ..ListenStats::default()
        };
        decoded.others.insert(
            info.id.clone(),
            DeviceStats {
                info,
                updated,
                stats,
            },
        );
    }
    let own_days = days.remove(own_id).unwrap_or_default();
    if own_streak.is_some() || !own_days.is_empty() {
        decoded.own = Some(ListenStats {
            days: own_days,
            streak: own_streak.unwrap_or_default(),
            ..ListenStats::default()
        });
    }
    decoded
}

// ------------------------------------------------------------------- кэш

/// Устройство как JSON-значение для кэша.
pub fn to_value(device: &DeviceStats) -> Value {
    let days: Map<String, Value> = device
        .stats
        .days
        .iter()
        .filter(|((year, _, _), _)| (0..=9999).contains(year))
        .map(|(&day, &secs)| (date_text(day), Value::from(secs)))
        .collect();
    let mut info = Map::new();
    info.insert("id".into(), Value::from(device.info.id.as_str()));
    info.insert("name".into(), Value::from(device.info.name.as_str()));
    info.insert(
        "platform".into(),
        Value::from(device.info.platform.as_str()),
    );
    let mut root = Map::new();
    root.insert("v".into(), Value::from(FORMAT_VERSION));
    root.insert("device".into(), Value::Object(info));
    root.insert("updated".into(), Value::from(device.updated));
    root.insert("days".into(), Value::Object(days));
    root.insert(
        "streak".into(),
        serde_json::from_str(&streak_text(&device.stats.streak)).unwrap_or(Value::Null),
    );
    Value::Object(root)
}

/// Устройство из кэша. `expected_id` — ключ записи в кэше. `None`: чужая
/// версия, неверные даты или числа, другой `device.id`.
pub fn from_value(value: &Value, expected_id: &str) -> Option<DeviceStats> {
    if value.get("v")?.as_u64()? != FORMAT_VERSION {
        return None;
    }
    let device = value.get("device")?.as_object()?;
    let id = device.get("id")?.as_str()?;
    if id != expected_id || !is_device_id(id) {
        return None;
    }
    let text = |key: &str, limit: usize| {
        device
            .get(key)
            .and_then(Value::as_str)
            .and_then(crate::api::clean)
            .map(|text| text.chars().take(limit).collect::<String>())
    };
    let info = DeviceInfo {
        id: id.to_owned(),
        name: text("name", MAX_NAME_CHARS).unwrap_or_else(|| FALLBACK_NAME.to_owned()),
        platform: text("platform", MAX_PLATFORM_CHARS).unwrap_or_default(),
    };
    let updated = value.get("updated")?.as_u64()?;
    let raw_days = value.get("days")?.as_object()?;
    if raw_days.len() > MAX_DAYS {
        return None;
    }
    let mut days = BTreeMap::new();
    for (key, secs) in raw_days {
        days.insert(parse_day(key)?, secs.as_u64()?);
    }
    let streak = value.get("streak")?.as_object()?;
    let count = streak.get("count")?.as_u64()?;
    let last = match streak.get("last") {
        None | Some(Value::Null) => None,
        Some(last) => Some(parse_day(last.as_str()?)?),
    };
    let stats = ListenStats {
        days,
        previous_session: 0,
        streak: Streak {
            count,
            best: streak.get("best")?.as_u64()?.max(count),
            last,
        },
    };
    Some(DeviceStats {
        info,
        updated,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::fixtures::{ID, OTHER_ID, device, sample};

    /// Записи устройства так, как они лежат в базе.
    fn records_of(device: &DeviceStats) -> Vec<Record> {
        let mut records = vec![device_record(device)];
        records.extend(days_records(&device.info, &device.stats));
        records
    }

    fn set(record: &mut Record, field: &str, value: FieldValue) {
        match record.fields.iter_mut().find(|(name, _)| name == field) {
            Some(slot) => slot.1 = value,
            None => record.fields.push((field.to_owned(), value)),
        }
    }

    #[test]
    fn round_trip_through_records() {
        let mine = sample();
        let decoded = decode(&records_of(&mine), OTHER_ID);
        let back = decoded.others.get(ID).unwrap();
        assert_eq!(*back, mine);
        assert!(decoded.own.is_none());
    }

    #[test]
    fn own_records_become_the_backup() {
        let mine = sample();
        let decoded = decode(&records_of(&mine), ID);
        assert!(decoded.others.is_empty());
        let own = decoded.own.unwrap();
        assert_eq!(own.days, mine.stats.days);
        assert_eq!(own.streak, mine.stats.streak);
        assert_eq!(decoded.own_days_ids, vec![format!("{ID}_2026")]);
    }

    #[test]
    fn days_are_split_by_year() {
        let device = device(
            ID,
            "ПК",
            &[((2025, 12, 31), 5), ((2026, 1, 1), 7), ((2026, 1, 2), 9)],
        );
        let records = days_records(&device.info, &device.stats);
        assert_eq!(records.len(), 2);
        assert_eq!(
            records.first().map(|r| r.id.clone()),
            Some(format!("{ID}_2025"))
        );
        let second = records.get(1).unwrap();
        assert_eq!(second.text("days"), Some(r#"{"01-01":7,"01-02":9}"#));
        assert_eq!(second.int("year"), Some(2026));
    }

    #[test]
    fn broken_device_records_are_skipped() {
        let base = records_of(&sample());
        let edit = |edit: &dyn Fn(&mut Record)| {
            let mut records = base.clone();
            if let Some(record) = records.first_mut() {
                edit(record);
            }
            decode(&records, OTHER_ID)
        };
        assert!(edit(&|r| set(r, "v", FieldValue::Int(2))).others.is_empty());
        assert!(
            edit(&|r| set(r, "updated", FieldValue::Str("now".into())))
                .others
                .is_empty()
        );
        assert!(
            edit(&|r| set(r, "streak", FieldValue::Str("не json".into())))
                .others
                .is_empty()
        );
        assert!(
            edit(&|r| set(
                r,
                "streak",
                FieldValue::Str(r#"{"count":1,"best":1,"last":"вчера"}"#.into())
            ))
            .others
            .is_empty()
        );
        assert!(edit(&|r| r.id = "short".into()).others.is_empty());
        // Целая запись в порядке.
        assert_eq!(edit(&|_| {}).others.len(), 1);
    }

    #[test]
    fn broken_days_records_are_skipped_but_device_stays() {
        let base = records_of(&sample());
        let tweak = |edit: &dyn Fn(&mut Record)| {
            let mut records = base.clone();
            if let Some(record) = records.get_mut(1) {
                edit(record);
            }
            decode(&records, OTHER_ID)
                .others
                .get(ID)
                .map(|device| device.stats.days.len())
        };
        assert_eq!(tweak(&|_| {}), Some(2));
        // Неверная дата, число, чужой `device`, чужой год — запись пропущена.
        assert_eq!(
            tweak(&|r| set(r, "days", FieldValue::Str(r#"{"13-40":5}"#.into()))),
            Some(0)
        );
        assert_eq!(
            tweak(&|r| set(r, "days", FieldValue::Str(r#"{"12-04":-1}"#.into()))),
            Some(0)
        );
        assert_eq!(
            tweak(&|r| set(r, "device", FieldValue::Str(OTHER_ID.into()))),
            Some(0)
        );
        assert_eq!(tweak(&|r| set(r, "year", FieldValue::Int(2025))), Some(0));
        assert_eq!(
            tweak(&|r| set(r, "days", FieldValue::Str("[]".into()))),
            Some(0)
        );
    }

    #[test]
    fn oversized_fields_are_skipped() {
        let mut records = records_of(&sample());
        let huge = "x".repeat(MAX_FIELD + 1);
        if let Some(record) = records.get_mut(1) {
            set(record, "days", FieldValue::Str(huge.clone()));
        }
        let decoded = decode(&records, OTHER_ID);
        assert_eq!(decoded.others.get(ID).map(|d| d.stats.days.len()), Some(0));
        if let Some(record) = records.first_mut() {
            set(record, "streak", FieldValue::Str(huge));
        }
        assert!(decode(&records, OTHER_ID).others.is_empty());
    }

    #[test]
    fn at_most_fifty_devices() {
        let mut records = Vec::new();
        for n in 0..60_u32 {
            let id = format!("{n:032x}");
            records.extend(records_of(&device(&id, "Н", &[((2026, 12, 4), 1)])));
        }
        let decoded = decode(&records, ID);
        assert_eq!(decoded.others.len(), MAX_DEVICES);
        // Отбор стабилен: первые по идентификатору.
        assert!(decoded.others.contains_key(&format!("{:032x}", 0)));
        assert!(!decoded.others.contains_key(&format!("{:032x}", 59)));
    }

    #[test]
    fn name_is_cleaned_and_limited() {
        let mut records = records_of(&sample());
        if let Some(record) = records.first_mut() {
            set(record, "name", FieldValue::Str("а".repeat(200)));
            set(record, "platform", FieldValue::Str("x".repeat(100)));
        }
        let decoded = decode(&records, OTHER_ID);
        let device = decoded.others.get(ID).unwrap();
        assert_eq!(device.info.name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(device.info.platform.chars().count(), MAX_PLATFORM_CHARS);
        if let Some(record) = records.first_mut() {
            set(record, "name", FieldValue::Str("  ".into()));
        }
        let decoded = decode(&records, OTHER_ID);
        assert_eq!(decoded.others.get(ID).unwrap().info.name, FALLBACK_NAME);
    }

    #[test]
    fn best_is_not_below_count_and_last_is_optional() {
        let mut records = records_of(&sample());
        if let Some(record) = records.first_mut() {
            set(
                record,
                "streak",
                FieldValue::Str(r#"{"count":13,"best":1}"#.into()),
            );
        }
        let decoded = decode(&records, OTHER_ID);
        let streak = decoded.others.get(ID).unwrap().stats.streak;
        assert_eq!((streak.count, streak.best, streak.last), (13, 13, None));
    }

    #[test]
    fn fingerprint_ignores_updated_only() {
        let mut device = sample();
        let before = fingerprint(&device_record(&device));
        device.updated += 100;
        assert_eq!(fingerprint(&device_record(&device)), before);
        device.stats.streak.count += 1;
        assert_ne!(fingerprint(&device_record(&device)), before);
        let a = days_records(&device.info, &device.stats);
        device.stats.add((2026, 12, 4), 1);
        let b = days_records(&device.info, &device.stats);
        assert_ne!(
            a.first().map(fingerprint),
            b.first().map(fingerprint),
            "секунды дня изменились"
        );
    }

    #[test]
    fn cache_value_round_trip_and_rejects_garbage() {
        let mut device = sample();
        device.stats.previous_session = 99;
        let back = from_value(&to_value(&device), ID).unwrap();
        device.stats.previous_session = 0;
        assert_eq!(back, device);
        let other = "0".repeat(32);
        assert!(from_value(&to_value(&device), &other).is_none());
        let mut value = to_value(&device);
        value["v"] = Value::from(2);
        assert!(from_value(&value, ID).is_none());
        let mut value = to_value(&device);
        value["days"]["2026-02-30"] = Value::from(5);
        assert!(from_value(&value, ID).is_none());
    }
}
