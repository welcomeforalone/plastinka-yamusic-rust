//! Последняя очередь на диске: `<кэш ОС>/queue.json`. Только метаданные
//! (номер, название, версия, исполнители, альбом, длительность, адрес
//! обложки, метки, громкость), позиция и откуда играли; у «Моей волны» ещё
//! данные для продолжения сессии. Аудио, адресов потока и токена здесь нет
//! (правило 1). Нужна, чтобы при запуске последний трек стоял на паузе.
//!
//! Размер как на Android: список — до [`MAX_TRACKS`] треков (у длинного —
//! окно вокруг текущего), волна — [`WAVE_BEHIND`] уже сыгранных перед
//! текущим и всё дальше (тоже не больше [`MAX_TRACKS`]). Битый, пустой, чужой
//! или слишком большой файл — «снимка нет», не ошибка. Запись атомарная:
//! временный файл и переименование. Старый снимок новый не затирает.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::history_store::{StoredArtist, StoredContext};
use crate::api::{ArtistRef, HistoryContext, Loudness, LyricsInfo, Track, Warning, WaveColors};
use crate::storage::AppDirs;

const VERSION: u32 = 1;
const FILE_NAME: &str = "queue.json";
/// Предел длины очереди в снимке.
pub const MAX_TRACKS: usize = 1000;
/// У волны храним столько уже сыгранных треков перед текущим.
pub const WAVE_BEHIND: usize = 20;
/// Файл больше — не наш (тысяча треков с цветами волны столько не занимает).
const MAX_FILE: u64 = 8 * 1024 * 1024;

/// Номер последнего запроса на запись и номер записанного (у каждого файла
/// свой): запись из пула потоков может прийти не по порядку, старый снимок
/// новый не затирает.
static NEXT: AtomicU64 = AtomicU64::new(0);
static WRITTEN: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());
/// Сбой записи показан один раз за запуск: раз в 12 секунд он бы засорял вывод.
static WARNED: AtomicBool = AtomicBool::new(false);

/// Повтор: свой тип, чтобы файл не зависел от типов окна.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Данные трека волны, лежат рядом с очередью под тем же номером.
#[derive(Debug, Clone, PartialEq)]
pub struct WaveItem {
    pub session: String,
    pub batch_id: String,
    pub from: Option<String>,
    pub liked: bool,
    pub hue: Option<f64>,
    pub colors: Option<WaveColors>,
}

/// Трек, по которому запущена «Моя волна по треку».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveSeed {
    pub id: String,
    pub title: String,
}

/// Что нужно, чтобы продолжить волну: данные треков (по одному на трек
/// очереди), повтор трека и трек-seed, если волна по треку.
#[derive(Debug, Clone, PartialEq)]
pub struct WaveState {
    pub items: Vec<WaveItem>,
    pub repeat_one: bool,
    pub seed: Option<WaveSeed>,
}

/// Очередь, как её видит окно.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Чья очередь: чужая после входа в другой аккаунт не восстанавливается.
    pub uid: u64,
    pub tracks: Vec<Track>,
    /// Номер текущего трека в `tracks`.
    pub index: usize,
    /// Позиция в текущем треке, секунды.
    pub position: f32,
    /// Подпись «Играет из» (таблетка на экране волны).
    pub source: String,
    /// Откуда играли (для вкладки «История»).
    pub context: HistoryContext,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// Есть только у «Моей волны».
    pub wave: Option<WaveState>,
}

/// Какая часть очереди из `len` треков с текущим `index` попадает в снимок.
/// `None` — очередь пуста или текущий вне неё.
pub fn window(len: usize, index: usize, wave: bool) -> Option<Range<usize>> {
    if index >= len {
        return None;
    }
    let mut from = if wave {
        index.saturating_sub(WAVE_BEHIND)
    } else if len > MAX_TRACKS {
        // Длинный список: четверть окна назад, остальное вперёд.
        index.saturating_sub(MAX_TRACKS / 4)
    } else {
        0
    };
    let to = from.saturating_add(MAX_TRACKS).min(len);
    // У конца длинного списка окно сдвигается, чтобы не стать короче.
    if !wave && len > MAX_TRACKS && to.saturating_sub(from) < MAX_TRACKS {
        from = to.saturating_sub(MAX_TRACKS);
    }
    Some(from..to)
}

// ------------------------------------------------------------ формат файла

#[derive(Serialize, Deserialize)]
struct File {
    v: u32,
    uid: u64,
    index: usize,
    /// Позиция, секунды.
    pos: f32,
    #[serde(default)]
    source: String,
    ctx: StoredContext,
    #[serde(default)]
    shuffle: bool,
    #[serde(default)]
    repeat: RepeatMode,
    /// Очередь — «Моя волна»: тогда есть `items` и `repeat_one`.
    #[serde(default)]
    wave: bool,
    #[serde(default)]
    repeat_one: bool,
    /// Волна по треку: номер и название трека.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed_title: Option<String>,
    tracks: Vec<StoredTrack>,
    #[serde(default)]
    items: Vec<StoredItem>,
}

/// Метаданные трека в файле: так же их хранит индекс офлайн-копий.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredTrack {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default)]
    artists: Vec<StoredArtist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    album_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ms: Option<u64>,
    #[serde(default)]
    available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    /// Громкость: интегральная и истинный пик.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loud: Option<(f64, f64)>,
    /// Есть ли текст: с метками времени, обычный.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lyrics: Option<(bool, bool)>,
}

#[derive(Serialize, Deserialize)]
struct StoredItem {
    session: String,
    batch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default)]
    liked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hue: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    average: Option<String>,
}

impl From<&Track> for StoredTrack {
    fn from(track: &Track) -> Self {
        Self {
            id: track.id.clone(),
            title: track.title.clone(),
            version: track.version.clone(),
            artists: track
                .artists
                .iter()
                .map(|artist| StoredArtist {
                    id: artist.id.clone(),
                    name: artist.name.clone(),
                })
                .collect(),
            album: track.album_id.clone(),
            album_title: track.album_title.clone(),
            ms: track
                .duration
                .and_then(|duration| u64::try_from(duration.as_millis()).ok()),
            available: track.available,
            cover: track.cover_uri.clone(),
            warning: match track.warning {
                Warning::None => None,
                Warning::Explicit => Some("explicit".to_owned()),
                Warning::Clean => Some("clean".to_owned()),
            },
            loud: track
                .loudness
                .map(|loudness| (loudness.integrated, loudness.true_peak)),
            lyrics: track.lyrics.map(|info| (info.synced, info.text)),
        }
    }
}

impl StoredTrack {
    /// Обратно в трек. Без номера — `None`.
    pub(crate) fn into_track(self) -> Option<Track> {
        if self.id.trim().is_empty() {
            return None;
        }
        Some(Track {
            id: self.id,
            title: self.title,
            version: self.version,
            artists: self
                .artists
                .into_iter()
                .map(|artist| ArtistRef {
                    id: artist.id,
                    name: artist.name,
                })
                .collect(),
            album_id: self.album,
            album_title: self.album_title,
            duration: self.ms.map(Duration::from_millis),
            available: self.available,
            cover_uri: self.cover,
            warning: match self.warning.as_deref() {
                Some("explicit") => Warning::Explicit,
                Some("clean") => Warning::Clean,
                _ => Warning::None,
            },
            // Числа громкости конечны: сравнение у `Loudness` на это рассчитано.
            loudness: self
                .loud
                .filter(|(integrated, true_peak)| integrated.is_finite() && true_peak.is_finite())
                .map(|(integrated, true_peak)| Loudness {
                    integrated,
                    true_peak,
                }),
            lyrics: self
                .lyrics
                .map(|(synced, text)| LyricsInfo { synced, text }),
        })
    }
}

impl From<&WaveItem> for StoredItem {
    fn from(item: &WaveItem) -> Self {
        Self {
            session: item.session.clone(),
            batch: item.batch_id.clone(),
            from: item.from.clone(),
            liked: item.liked,
            hue: item.hue,
            accent: item.colors.as_ref().and_then(|c| c.accent.clone()),
            average: item.colors.as_ref().and_then(|c| c.average.clone()),
        }
    }
}

impl From<StoredItem> for WaveItem {
    fn from(item: StoredItem) -> Self {
        let colors = (item.accent.is_some() || item.average.is_some()).then_some(WaveColors {
            average: item.average,
            accent: item.accent,
        });
        Self {
            session: item.session,
            batch_id: item.batch,
            from: item.from,
            liked: item.liked,
            hue: item.hue.filter(|hue| hue.is_finite()),
            colors,
        }
    }
}

fn encode(snapshot: &Snapshot) -> Result<Vec<u8>, String> {
    let wave = snapshot.wave.as_ref();
    let file = File {
        v: VERSION,
        uid: snapshot.uid,
        index: snapshot.index,
        pos: snapshot.position.max(0.0),
        source: snapshot.source.clone(),
        ctx: StoredContext::from(&snapshot.context),
        shuffle: snapshot.shuffle,
        repeat: snapshot.repeat,
        wave: wave.is_some(),
        repeat_one: wave.is_some_and(|wave| wave.repeat_one),
        seed_id: wave
            .and_then(|wave| wave.seed.as_ref())
            .map(|seed| seed.id.clone()),
        seed_title: wave
            .and_then(|wave| wave.seed.as_ref())
            .map(|seed| seed.title.clone()),
        tracks: snapshot.tracks.iter().map(StoredTrack::from).collect(),
        items: wave
            .map(|wave| wave.items.iter().map(StoredItem::from).collect())
            .unwrap_or_default(),
    };
    serde_json::to_vec(&file).map_err(|err| err.to_string())
}

/// Снимок из байтов файла. Любая беда (не JSON, чужая версия, пустой список,
/// трек без номера, текущий вне списка, у волны данных меньше, чем треков) —
/// `None`.
fn decode(bytes: &[u8]) -> Option<Snapshot> {
    let file: File = serde_json::from_slice(bytes).ok()?;
    if file.v != VERSION || file.tracks.is_empty() || file.tracks.len() > MAX_TRACKS {
        return None;
    }
    if file.index >= file.tracks.len() || (file.wave && file.items.len() != file.tracks.len()) {
        return None;
    }
    let mut tracks = Vec::with_capacity(file.tracks.len());
    for stored in file.tracks {
        tracks.push(stored.into_track()?);
    }
    let seed = match (file.seed_id, file.seed_title) {
        (Some(id), Some(title)) => Some(WaveSeed { id, title }),
        _ => None,
    };
    let wave = file.wave.then(|| WaveState {
        items: file.items.into_iter().map(WaveItem::from).collect(),
        repeat_one: file.repeat_one,
        seed,
    });
    Some(Snapshot {
        uid: file.uid,
        tracks,
        index: file.index,
        position: if file.pos.is_finite() {
            file.pos.max(0.0)
        } else {
            0.0
        },
        source: file.source,
        context: file.ctx.into(),
        shuffle: file.shuffle,
        repeat: file.repeat,
        wave,
    })
}

// ------------------------------------------------------------ файл

/// Файл очереди. В тестах и с тестовыми хуками (`PLASTINKA_TEST_TOKEN`) его
/// нет; отладочный хук `PLASTINKA_TEST_QUEUE_FILE=<путь>` задаёт свой файл
/// (в том числе с тестовым токеном). В релизе хука нет.
pub fn system_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("PLASTINKA_TEST_QUEUE_FILE").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    if crate::storage::test_hooks_active() || crate::relink::hook_active() {
        return None;
    }
    AppDirs::discover()
        .ok()
        .map(|dirs| dirs.cache_dir().join(FILE_NAME))
}

/// Снимок из файла. Нет файла, слишком большой, битый — `None`.
pub fn load(path: &Path) -> Option<Snapshot> {
    let fits = std::fs::metadata(path).is_ok_and(|meta| meta.len() <= MAX_FILE);
    if !fits {
        return None;
    }
    decode(&std::fs::read(path).ok()?)
}

/// Записывает снимок через временный файл. Ошибка — текстом, без путей к
/// аудио (их нет) и без токена.
pub fn save(path: &Path, snapshot: &Snapshot) -> Result<(), String> {
    let bytes = encode(snapshot)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|err| err.to_string())?;
    std::fs::rename(&tmp, path).map_err(|err| err.to_string())
}

/// Удаляет файл (и недописанный временный). Нет файла — не ошибка.
pub fn remove(path: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(path.with_extension("json.tmp"));
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

/// Номер для записи в фоне: берётся в момент снимка.
pub fn next_serial() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

fn warn_once(what: &str, err: &str) {
    if !WARNED.swap(true, Ordering::Relaxed) {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "Предупреждение: не удалось {what} последнюю очередь: {err}"
        );
    }
}

/// Запись под замком: снимок старше уже записанного (или удаления) не
/// пишется. `snapshot == None` — удалить файл.
fn write_ordered(path: &Path, snapshot: Option<&Snapshot>, serial: u64) -> Result<(), String> {
    let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    if written.get(path).is_some_and(|last| serial <= *last) {
        return Ok(());
    }
    match snapshot {
        Some(snapshot) => save(path, snapshot)?,
        None => remove(path)?,
    }
    written.insert(path.to_path_buf(), serial);
    Ok(())
}

/// Запись при выходе из программы: сразу, не в фоне (после неё процесс
/// заканчивается).
pub fn save_now(path: &Path, snapshot: &Snapshot) {
    if let Err(err) = write_ordered(path, Some(snapshot), next_serial()) {
        warn_once("сохранить", &err);
    }
}

/// Сохранение в фоне. Сбой — одна строка в stderr за запуск, показу не
/// мешает.
pub async fn save_in_background(path: PathBuf, snapshot: Snapshot, serial: u64) {
    let work = move || write_ordered(&path, Some(&snapshot), serial);
    let result = tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "запись прервалась".to_owned())
        .and_then(|result| result);
    if let Err(err) = result {
        warn_once("сохранить", &err);
    }
}

/// Удаление в фоне (выход из аккаунта, потеря Плюса). Идёт в том же порядке,
/// что и записи: запись, начатая раньше, файл не вернёт.
pub async fn remove_in_background(path: Option<PathBuf>) {
    let Some(path) = path else {
        return;
    };
    let serial = next_serial();
    let work = move || write_ordered(&path, None, serial);
    let result = tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "удаление прервалось".to_owned())
        .and_then(|result| result);
    if let Err(err) = result {
        warn_once("удалить", &err);
    }
}

/// Загрузка в фоне: `None`, если файла нет, пути нет или файл не наш.
pub async fn load_in_background(path: Option<PathBuf>) -> Option<Box<Snapshot>> {
    let path = path?;
    tokio::task::spawn_blocking(move || load(&path).map(Box::new))
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("plastinka-queue-{name}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn track(id: usize) -> Track {
        Track {
            id: id.to_string(),
            title: Some(format!("Трек {id}")),
            version: Some("Remastered".to_owned()),
            artists: vec![ArtistRef {
                id: Some("7".to_owned()),
                name: "Исполнитель".to_owned(),
            }],
            album_id: Some("55".to_owned()),
            album_title: Some("Альбом".to_owned()),
            duration: Some(Duration::from_millis(201_500)),
            available: true,
            cover_uri: Some("avatars.example/55/%%".to_owned()),
            warning: Warning::Explicit,
            loudness: Some(Loudness {
                integrated: -9.5,
                true_peak: -0.25,
            }),
            lyrics: Some(LyricsInfo {
                synced: true,
                text: false,
            }),
        }
    }

    fn snapshot(count: usize) -> Snapshot {
        Snapshot {
            uid: 42,
            tracks: (0..count).map(track).collect(),
            index: count.saturating_sub(1).min(1),
            position: 73.5,
            source: "Альбом «Тест»".to_owned(),
            context: HistoryContext::Album {
                id: "55".to_owned(),
                title: "Тест".to_owned(),
            },
            shuffle: true,
            repeat: RepeatMode::All,
            wave: None,
        }
    }

    fn wave_snapshot(count: usize) -> Snapshot {
        let items = (0..count)
            .map(|n| WaveItem {
                session: "s1".to_owned(),
                batch_id: format!("b{n}"),
                from: Some("radio".to_owned()),
                liked: n % 2 == 0,
                hue: Some(120.5),
                colors: Some(WaveColors {
                    average: Some("#112233".to_owned()),
                    accent: None,
                }),
            })
            .collect();
        Snapshot {
            context: HistoryContext::Wave,
            wave: Some(WaveState {
                items,
                repeat_one: true,
                seed: Some(WaveSeed {
                    id: "42".to_owned(),
                    title: "Трек".to_owned(),
                }),
            }),
            ..snapshot(count)
        }
    }

    #[test]
    fn list_survives_save_and_load() {
        let dir = TempDir::new("list");
        let original = snapshot(5);
        save(&dir.file(), &original).unwrap();
        assert_eq!(load(&dir.file()), Some(original));
        // Временного файла не остаётся.
        assert!(!dir.file().with_extension("json.tmp").exists());
        // Повторная запись заменяет файл целиком.
        save(&dir.file(), &snapshot(2)).unwrap();
        assert_eq!(load(&dir.file()).map(|s| s.tracks.len()), Some(2));
    }

    #[test]
    fn wave_survives_save_and_load() {
        let dir = TempDir::new("wave");
        let original = wave_snapshot(4);
        save(&dir.file(), &original).unwrap();
        assert_eq!(load(&dir.file()), Some(original));
    }

    #[test]
    fn contexts_survive() {
        let dir = TempDir::new("contexts");
        for context in [
            HistoryContext::Liked,
            HistoryContext::History,
            HistoryContext::Wave,
            HistoryContext::Other("Поиск".to_owned()),
            HistoryContext::Playlist {
                owner: "9".to_owned(),
                kind: "3".to_owned(),
                title: "П".to_owned(),
            },
            HistoryContext::Artist {
                id: "7".to_owned(),
                name: "И".to_owned(),
            },
        ] {
            let original = Snapshot {
                context,
                ..snapshot(3)
            };
            save(&dir.file(), &original).unwrap();
            assert_eq!(load(&dir.file()), Some(original));
        }
    }

    #[test]
    fn window_of_a_long_list_is_a_thousand_around_current() {
        // Короткий список — целиком.
        assert_eq!(window(10, 3, false), Some(0..10));
        assert_eq!(window(MAX_TRACKS, 999, false), Some(0..MAX_TRACKS));
        // Длинный: четверть назад, остальное вперёд.
        assert_eq!(window(5000, 2000, false), Some(1750..2750));
        // У начала и у конца окно не короче предела.
        assert_eq!(window(5000, 10, false), Some(0..MAX_TRACKS));
        assert_eq!(window(5000, 4999, false), Some(4000..5000));
        // Пусто или текущий вне очереди.
        assert_eq!(window(0, 0, false), None);
        assert_eq!(window(5, 5, true), None);
    }

    #[test]
    fn window_of_a_wave_keeps_twenty_played() {
        assert_eq!(window(50, 30, true), Some(10..50));
        assert_eq!(window(50, 5, true), Some(0..50));
        // Дальше текущего — всё, но не больше предела.
        assert_eq!(window(3000, 100, true), Some(80..1080));
    }

    #[test]
    fn missing_or_broken_file_means_no_snapshot() {
        let dir = TempDir::new("broken");
        assert_eq!(load(&dir.file()), None);
        let good = serde_json::to_value(
            serde_json::from_slice::<serde_json::Value>(&encode(&snapshot(3)).unwrap()).unwrap(),
        )
        .unwrap();
        let with = |key: &str, value: serde_json::Value| {
            let mut body = good.clone();
            body[key] = value;
            body.to_string()
        };
        let bodies = [
            "не json".to_owned(),
            String::new(),
            "{}".to_owned(),
            "[1,2,3]".to_owned(),
            // Чужая версия.
            with("v", 2.into()),
            // Текущий вне списка.
            with("index", 9.into()),
            // Пустой список.
            with("tracks", serde_json::json!([])),
            // Трек без номера.
            with("tracks", serde_json::json!([{"id": ""}])),
            // Волна без данных треков.
            with("wave", true.into()),
            // Чужой вид контекста.
            with("ctx", serde_json::json!({"type": "чужой"})),
        ];
        for body in bodies {
            std::fs::write(dir.file(), &body).unwrap();
            assert_eq!(load(&dir.file()), None, "{body}");
        }
        // Слишком большой файл не читается.
        std::fs::write(
            dir.file(),
            vec![b' '; usize::try_from(MAX_FILE).unwrap() + 1],
        )
        .unwrap();
        assert_eq!(load(&dir.file()), None);
        // Хороший файл читается.
        std::fs::write(dir.file(), good.to_string()).unwrap();
        assert!(load(&dir.file()).is_some());
    }

    #[test]
    fn file_has_no_audio_or_token_fields() {
        let text = String::from_utf8(encode(&wave_snapshot(2)).unwrap()).unwrap();
        for forbidden in ["token", "url", "stream", "audio", "sound"] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
    }

    #[tokio::test]
    async fn stale_snapshot_does_not_overwrite_a_newer_one() {
        let dir = TempDir::new("order");
        let older = next_serial();
        let newer = next_serial();
        save_in_background(dir.file(), snapshot(4), newer).await;
        save_in_background(dir.file(), snapshot(2), older).await;
        assert_eq!(load(&dir.file()).map(|s| s.tracks.len()), Some(4));
    }

    #[tokio::test]
    async fn removal_deletes_the_file_and_stale_write_does_not_bring_it_back() {
        let dir = TempDir::new("remove");
        let stale = next_serial();
        save(&dir.file(), &snapshot(3)).unwrap();
        remove_in_background(Some(dir.file())).await;
        assert!(!dir.file().exists());
        // Запись, начатая до удаления, файл не возвращает.
        save_in_background(dir.file(), snapshot(3), stale).await;
        assert!(!dir.file().exists());
        // Нет файла — не ошибка.
        assert!(remove(&dir.file()).is_ok());
    }
}
