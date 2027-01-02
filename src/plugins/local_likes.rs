//! «Нравится» для треков, которые есть только в списке FckCensor.
//!
//! Яндекс таких номеров не знает, поэтому сердца храним у себя:
//! `<настройки>/local-likes.json`, отдельно для каждого аккаунта. Сам трек не
//! сохраняем: его собирает список.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::fckcensor::write_atomic;
use crate::api::Track;
use crate::storage::AppDirs;

const FILE_NAME: &str = "local-likes.json";
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Сколько соседей снизу помним. По ним сердце встаёт на своё место в «Мне
/// нравится»; несколько — на случай, если с ближайшего сердце сняли.
const NEIGHBOURS: usize = 5;

/// Порядок снимков: старый, пришедший позже, новый не затирает.
static NEXT: AtomicU64 = AtomicU64::new(0);
static WRITTEN: Mutex<u64> = Mutex::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Like {
    id: String,
    /// Треки, которые стояли сразу под ним.
    #[serde(default)]
    below: Vec<String>,
}

/// Сердца по номеру аккаунта, новые в конце.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLikes {
    accounts: BTreeMap<u64, Vec<Like>>,
}

impl LocalLikes {
    /// Ставит или снимает сердце. `list` — «Мне нравится» до нажатия.
    pub fn set(&mut self, uid: u64, id: &str, liked: bool, list: &[Track]) {
        let likes = self.accounts.entry(uid).or_default();
        likes.retain(|like| like.id != id);
        if liked {
            likes.push(Like {
                id: id.to_owned(),
                below: list
                    .iter()
                    .filter(|track| track.id != id)
                    .take(NEIGHBOURS)
                    .map(|track| track.id.clone())
                    .collect(),
            });
        }
    }

    /// Номера треков с сердцем у аккаунта.
    pub fn ids(&self, uid: u64) -> HashSet<String> {
        self.accounts
            .get(&uid)
            .into_iter()
            .flatten()
            .map(|like| like.id.clone())
            .collect()
    }

    /// Вставляет треки аккаунта в «Мне нравится» на их места. `build`
    /// собирает трек по номеру. `true` — список изменился.
    pub fn insert(
        &self,
        uid: u64,
        tracks: &mut Vec<Track>,
        build: impl Fn(&str) -> Option<Track>,
    ) -> bool {
        let before = tracks.len();
        for like in self.accounts.get(&uid).into_iter().flatten() {
            if tracks.iter().any(|track| track.id == like.id) {
                continue;
            }
            let Some(track) = build(&like.id) else {
                continue;
            };
            let at = like
                .below
                .iter()
                .find_map(|id| tracks.iter().position(|track| track.id == *id))
                .unwrap_or(0);
            tracks.insert(at, track);
        }
        tracks.len() != before
    }
}

/// Файл рядом с `config.toml`. В тестах и с тестовыми хуками — `None`.
pub fn system_path() -> Option<PathBuf> {
    if cfg!(test) || crate::storage::test_hooks_active() {
        return None;
    }
    AppDirs::discover()
        .ok()
        .map(|dirs| dirs.config_dir().join(FILE_NAME))
}

/// Нет файла — сердец нет. Непонятный файл — ошибка: писать поверх нельзя.
fn read(path: &Path) -> Result<LocalLikes, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalLikes::default());
        }
        Err(err) => return Err(err.to_string()),
    };
    if meta.len() > MAX_FILE {
        return Err("файл слишком большой".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
    serde_json::from_slice(&bytes).map_err(|err| err.to_string())
}

/// Загрузка в фоне.
pub async fn load(path: Option<PathBuf>) -> Result<LocalLikes, String> {
    let Some(path) = path else {
        return Ok(LocalLikes::default());
    };
    tokio::task::spawn_blocking(move || read(&path))
        .await
        .map_err(|_| "чтение прервалось".to_owned())?
}

/// Номер снимка для [`save`]: берётся в момент нажатия.
pub fn next_serial() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// Запись в фоне.
pub async fn save(path: PathBuf, likes: Arc<LocalLikes>, serial: u64) -> Result<(), String> {
    let work = move || {
        let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        if serial <= *written {
            return Ok(());
        }
        let text = serde_json::to_string(&*likes).map_err(|err| err.to_string())?;
        write_atomic(&path, &text).map_err(|err| err.to_string())?;
        *written = serial;
        Ok(())
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "запись прервалась".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Warning;

    fn track(id: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: None,
            version: None,
            artists: Vec::new(),
            album_id: None,
            album_title: None,
            duration: None,
            available: false,
            cover_uri: None,
            warning: Warning::None,
            loudness: None,
            lyrics: None,
        }
    }

    fn tracks(ids: &[&str]) -> Vec<Track> {
        ids.iter().map(|id| track(id)).collect()
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.id.as_str()).collect()
    }

    #[test]
    fn likes_return_to_their_places() {
        let mut likes = LocalLikes::default();
        likes.set(1, "own1", true, &tracks(&["a", "b"]));
        likes.set(1, "own2", true, &tracks(&["own1", "a", "b"]));
        // После этого лайкнули «c», а с «a» сердце сняли.
        let mut list = tracks(&["c", "b"]);
        assert!(likes.insert(1, &mut list, |id| Some(track(id))));
        assert_eq!(ids(&list), ["c", "own2", "own1", "b"]);
        // Второй раз ничего не меняется, у другого аккаунта их нет.
        assert!(!likes.insert(1, &mut list, |id| Some(track(id))));
        assert!(!likes.insert(2, &mut list, |id| Some(track(id))));
        likes.set(1, "own1", false, &list);
        let mut list = tracks(&["b"]);
        likes.insert(1, &mut list, |id| Some(track(id)));
        assert_eq!(ids(&list), ["own2", "b"]);
    }

    #[tokio::test]
    async fn file_survives_restart_and_broken_one_is_an_error() {
        let dir = std::env::temp_dir().join(format!("plastinka-likes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        assert_eq!(load(Some(path.clone())).await, Ok(LocalLikes::default()));
        let mut likes = LocalLikes::default();
        likes.set(7, "600000001000049", true, &tracks(&["a"]));
        let newer = next_serial().wrapping_add(1);
        let saved = Arc::new(likes.clone());
        save(path.clone(), saved, newer).await.unwrap();
        // Опоздавший старый снимок не затирает новый.
        let late = Arc::new(LocalLikes::default());
        save(path.clone(), late, newer.wrapping_sub(1))
            .await
            .unwrap();
        assert_eq!(load(Some(path.clone())).await, Ok(likes));
        std::fs::write(&path, "{").unwrap();
        assert!(load(Some(path)).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
