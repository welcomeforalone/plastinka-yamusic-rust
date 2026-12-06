//! Кэш синхронизации: `<config>/listen_devices.json`. Только метаданные:
//! ревизия базы, другие устройства (секунды по дням), отпечатки своих
//! записей и флаг сброса. Совпала ревизия — снимок не качаем. С тестовыми
//! хуками и в тестах путь не определяется: ничего не читаем и не пишем.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::file::{DeviceStats, MAX_DEVICES, from_value, to_value};
use crate::storage::AppDirs;

const FILE_NAME: &str = "listen_devices.json";
/// Файл больше — не наш.
pub(super) const MAX_FILE: u64 = 8 * 1024 * 1024;
const VERSION: u64 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cache {
    /// Unix-время последней удавшейся синхронизации; 0 — не было.
    pub synced_at: u64,
    /// Ревизия базы, с которой совпадают `devices`. Та же — снимок не качаем.
    pub revision: Option<u64>,
    /// Статистику сбросили явно: при выгрузке свои `days` в базе удаляются.
    pub reset_pending: bool,
    /// Отпечатки своих записей, которые лежат в базе (`коллекция/id`): так
    /// видно, что свои данные изменились.
    pub own: BTreeMap<String, u64>,
    /// Остальные устройства по идентификатору.
    pub devices: BTreeMap<String, DeviceStats>,
}

impl Cache {
    /// Устройства по именам.
    pub fn devices(&self) -> Vec<DeviceStats> {
        let mut devices: Vec<DeviceStats> = self.devices.values().cloned().collect();
        devices.sort_by(|a, b| {
            (a.info.name.to_lowercase(), &a.info.id).cmp(&(b.info.name.to_lowercase(), &b.info.id))
        });
        devices
    }

    /// Базу создали заново: прежних записей в ней нет.
    pub fn forget_remote(&mut self) {
        self.revision = None;
        self.own.clear();
        self.devices.clear();
    }

    fn to_value(&self) -> Value {
        let devices: Map<String, Value> = self
            .devices
            .iter()
            .map(|(id, device)| (id.clone(), to_value(device)))
            .collect();
        let own: Map<String, Value> = self
            .own
            .iter()
            .map(|(key, hash)| (key.clone(), Value::from(*hash)))
            .collect();
        let mut root = Map::new();
        root.insert("v".into(), Value::from(VERSION));
        root.insert("synced_at".into(), Value::from(self.synced_at));
        if let Some(revision) = self.revision {
            root.insert("revision".into(), Value::from(revision));
        }
        root.insert("reset_pending".into(), Value::from(self.reset_pending));
        root.insert("own".into(), Value::Object(own));
        root.insert("devices".into(), Value::Object(devices));
        Value::Object(root)
    }

    /// Битый или чужой файл — пустой кэш; битая запись пропускается.
    fn from_value(value: &Value) -> Self {
        let mut cache = Self::default();
        if value.get("v").and_then(Value::as_u64) != Some(VERSION) {
            return cache;
        }
        cache.synced_at = value.get("synced_at").and_then(Value::as_u64).unwrap_or(0);
        cache.revision = value.get("revision").and_then(Value::as_u64);
        cache.reset_pending = value
            .get("reset_pending")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(own) = value.get("own").and_then(Value::as_object) {
            for (key, hash) in own.iter().take(1000) {
                if let Some(hash) = hash.as_u64() {
                    cache.own.insert(key.clone(), hash);
                }
            }
        }
        let Some(devices) = value.get("devices").and_then(Value::as_object) else {
            return cache;
        };
        for (id, item) in devices.iter().take(MAX_DEVICES) {
            // `from_value` заодно проверяет, что `id` — идентификатор устройства.
            if let Some(device) = from_value(item, id) {
                cache.devices.insert(id.clone(), device);
            }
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
            .map_or_else(Self::default, |value| Self::from_value(&value))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::fixtures::{OTHER_ID, device};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("plastinka-datasync-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cache() -> Cache {
        let mut cache = Cache {
            synced_at: 1_764_870_316,
            revision: Some(42),
            reset_pending: true,
            ..Cache::default()
        };
        cache.own.insert("devices/abc".to_owned(), u64::MAX);
        cache.devices.insert(
            OTHER_ID.to_owned(),
            device(OTHER_ID, "Ноутбук", &[((2026, 12, 4), 300)]),
        );
        cache
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = TempDir::new("cache-rt");
        let path = dir.0.join("listen_devices.json");
        cache().save_to(&path).unwrap();
        assert_eq!(Cache::load_from(&path), cache());
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn missing_or_broken_file_is_empty_cache() {
        let dir = TempDir::new("cache-broken");
        let path = dir.0.join("listen_devices.json");
        assert_eq!(Cache::load_from(&path), Cache::default());
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(&path, "не json").unwrap();
        assert_eq!(Cache::load_from(&path), Cache::default());
        std::fs::write(&path, r#"{"v":9,"devices":{}}"#).unwrap();
        assert_eq!(Cache::load_from(&path), Cache::default());
    }

    #[test]
    fn bad_entry_is_skipped_but_others_stay() {
        let mut value = cache().to_value();
        let devices = value["devices"].as_object_mut().unwrap();
        devices.insert("bad".to_owned(), serde_json::json!({}));
        devices.insert(
            "cccccccccccccccccccccccccccccccc".to_owned(),
            serde_json::json!({"v": 1}),
        );
        assert_eq!(Cache::from_value(&value), cache());
    }

    #[test]
    fn devices_are_sorted_by_name() {
        let mut cache = cache();
        cache.devices.insert(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "Ава", &[]),
        );
        let names: Vec<_> = cache.devices().into_iter().map(|d| d.info.name).collect();
        assert_eq!(names, ["Ава", "Ноутбук"]);
    }

    #[test]
    fn forgetting_remote_keeps_the_reset_flag() {
        let mut cache = cache();
        cache.forget_remote();
        assert_eq!(cache.revision, None);
        assert!(cache.own.is_empty() && cache.devices.is_empty());
        assert!(cache.reset_pending);
    }

    #[test]
    fn no_path_in_tests() {
        assert_eq!(system_path(), None);
    }
}
