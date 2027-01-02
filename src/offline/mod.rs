//! Офлайн-копии треков: каталог данных, `offline/<uid>/` — по файлу на трек
//! (имя — номер трека без расширения, чтобы копии не подхватывали чужие
//! плееры) и `index.json` рядом. Звук лежит «как пришёл», без тегов. Лимиты и
//! вытеснение — в [`limits`].
//!
//! Копии появляются только у того, кому создан плеер, то есть с подтверждённым
//! Плюсом. Выход из аккаунта удаляет всё ([`forget_all`]).
//!
//! Методы [`Offline`] читают и пишут диск (кроме [`Offline::set_limits`] и
//! [`Offline::set_playing`]): из async-кода и из окна их вызывают только через
//! `spawn_blocking`.

mod disk;
mod index;
pub mod limits;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::{Codec, StreamInfo};
use crate::download::{self, Access, DownloadError};
use crate::player::MAX_LEN;
use crate::storage::{self, AppDirs};
pub use index::{Entry, Reason, Reasons};
pub use limits::Limits;

/// Сколько байт начала файла смотрим, узнавая звук.
const HEAD: usize = 64 * 1024;
/// Самое длинное имя файла копии.
const MAX_ID: usize = 64;
/// Сколько должно остаться свободным на диске после сохранения копии.
const RESERVE: u64 = 1 << 30;

/// Ошибки офлайн-копий. Текст показывается пользователю.
#[derive(Debug, thiserror::Error)]
pub enum OfflineError {
    #[error("номер трека не подходит для имени файла")]
    BadId,
    #[error("вместо звука пришло что-то другое: копия не сохранена")]
    NotAudio,
    #[error("не хватает места по лимиту офлайн-копий")]
    Limit,
    #[error("трек не входит в лимит числа офлайн-копий")]
    OverCount,
    #[error("на диске свободно меньше 1 ГБ: офлайн-копия не сохранена")]
    DiskFull,
    #[error("на диске не хватает места для офлайн-копии")]
    NoSpace,
    #[error("нет прав на запись в папку офлайн-копий")]
    NoAccess,
    #[error("не удалось работать с офлайн-копиями: {0}")]
    Disk(String),
    #[error("офлайн-копии удалены при выходе из аккаунта")]
    Closed,
    #[error("{0}")]
    Download(#[from] DownloadError),
    #[error("фоновая операция с офлайн-копиями прервалась")]
    Interrupted,
}

impl From<io::Error> for OfflineError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::StorageFull => Self::NoSpace,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Self::NoAccess,
            _ => Self::Disk(err.to_string()),
        }
    }
}

/// Копия, прочитанная целиком.
pub struct Copy {
    pub data: Vec<u8>,
    pub info: StreamInfo,
}

struct State {
    /// `None` — папку ещё не открывали.
    index: Option<BTreeMap<String, Entry>>,
    /// Копии удалены выходом из аккаунта: больше ничего не пишем.
    closed: bool,
}

/// То, что меняется без ожидания диска.
struct Settings {
    limits: Limits,
    /// Играющий трек: его не вытесняем.
    playing: Option<String>,
    /// Свободное место на диске с папкой.
    free: fn(&Path) -> Option<u64>,
}

struct Inner {
    dir: PathBuf,
    state: Mutex<State>,
    settings: Mutex<Settings>,
}

/// Открытые хранилища процесса: на одну папку — одно состояние, сколько бы
/// раз её ни открывали (плеер, загрузки, настройки).
static OPEN: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Офлайн-копии одного аккаунта. Клонируется дёшево.
#[derive(Clone)]
pub struct Offline {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offline")
            .field("dir", &self.inner.dir)
            .finish()
    }
}

/// Не трогаем ли настоящие копии пользователя: тесты и отладочный запуск с
/// фальшивым токеном без своего профиля.
fn hands_off() -> bool {
    cfg!(test) || (storage::test_hooks_active() && storage::test_profile().is_none())
}

impl Offline {
    /// Копии аккаунта `uid` в общей папке `root`. Диск не трогает.
    pub fn new(root: &Path, uid: u64) -> Self {
        let dir = root.join(uid.to_string());
        let mut open = lock(&OPEN);
        open.retain(|inner| inner.strong_count() > 0);
        if let Some(inner) = open
            .iter()
            .filter_map(Weak::upgrade)
            .find(|inner| inner.dir == dir)
        {
            return Self { inner };
        }
        let inner = Arc::new(Inner {
            dir,
            state: Mutex::new(State {
                index: None,
                closed: false,
            }),
            settings: Mutex::new(Settings {
                limits: Limits::default(),
                playing: None,
                free: disk::free,
            }),
        });
        open.push(Arc::downgrade(&inner));
        Self { inner }
    }

    /// Копии аккаунта в каталоге данных приложения. `None` — каталога нет или
    /// это проверочный запуск, который не должен видеть настоящие копии.
    pub fn for_account(uid: u64) -> Option<Self> {
        if hands_off() {
            return None;
        }
        let dirs = AppDirs::discover().ok()?;
        Some(Self::new(&dirs.offline_dir(), uid))
    }

    /// Новые лимиты. Лишнее уберут [`Offline::enforce`] или следующее
    /// сохранение.
    pub fn set_limits(&self, limits: Limits) {
        lock(&self.inner.settings).limits = limits;
    }

    /// Тесты не смотрят на настоящий диск машины.
    #[cfg(test)]
    pub(crate) fn ignore_disk(&self) {
        lock(&self.inner.settings).free = |_| None;
    }

    /// Какой трек сейчас играет: вытеснение его не трогает.
    pub fn set_playing(&self, id: Option<&str>) {
        lock(&self.inner.settings).playing = id.map(str::to_owned);
    }

    /// Открывает папку (при первом обращении) и выполняет `work`.
    fn with<T>(
        &self,
        work: impl FnOnce(&Path, &mut BTreeMap<String, Entry>) -> Result<T, OfflineError>,
    ) -> Result<T, OfflineError> {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(OfflineError::Closed);
        }
        let mut entries = match state.index.take() {
            Some(entries) => entries,
            None => index::open(&self.inner.dir)?,
        };
        let result = work(&self.inner.dir, &mut entries);
        state.index = Some(entries);
        result
    }

    /// План вытеснения по текущим лимитам.
    fn plan(&self, entries: &BTreeMap<String, Entry>) -> limits::Plan {
        let settings = lock(&self.inner.settings);
        limits::plan(entries, &settings.limits, settings.playing.as_deref())
    }

    /// Останется ли на диске [`RESERVE`], если записать `size` байт.
    fn check_free(&self, size: u64) -> Result<(), OfflineError> {
        let free = lock(&self.inner.settings).free;
        match free(&self.inner.dir) {
            Some(free) if free.saturating_sub(size) < RESERVE => Err(OfflineError::DiskFull),
            // Узнать не удалось — о нехватке скажет сама запись.
            _ => Ok(()),
        }
    }

    /// Все копии: номер трека и запись о нём.
    pub fn entries(&self) -> Result<BTreeMap<String, Entry>, OfflineError> {
        self.with(|_, entries| Ok(entries.clone()))
    }

    /// Запись о копии трека.
    pub fn entry(&self, id: &str) -> Result<Option<Entry>, OfflineError> {
        self.with(|_, entries| Ok(entries.get(id).cloned()))
    }

    /// Сколько байт занимают копии аккаунта.
    pub fn total_size(&self) -> Result<u64, OfflineError> {
        self.with(|_, entries| {
            Ok(entries
                .values()
                .fold(0_u64, |sum, entry| sum.saturating_add(entry.size)))
        })
    }

    /// Читает копию трека для плеера и отмечает, когда его играли. Битая копия
    /// (пропала, другой размер, не звук) удаляется, ответ — `None`. Сбой
    /// чтения (файл занят, нет прав) — ошибка, копия остаётся.
    pub fn load(&self, id: &str) -> Result<Option<Copy>, OfflineError> {
        if !safe_id(id) {
            return Ok(None);
        }
        self.with(|dir, entries| {
            let Some(entry) = entries.get_mut(id) else {
                return Ok(None);
            };
            match read_checked(&dir.join(id), entry.size) {
                Ok(data) => {
                    let info = entry.info();
                    entry.played = Some(now());
                    // Не записалась отметка — копия всё равно играет.
                    let _ = index::save(dir, entries);
                    Ok(Some(Copy { data, info }))
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
                {
                    delete(dir, entries, id)?;
                    Ok(None)
                }
                Err(err) => Err(err.into()),
            }
        })
    }

    /// Сохраняет копию из памяти (буфер плеера или свежая загрузка) с причиной
    /// хранения; уже есть — только добавляет причину. Лишние копии вытесняются.
    /// Не помещается по лимитам — ошибка, ничего не удалено.
    pub fn put(
        &self,
        id: &str,
        data: &[u8],
        info: StreamInfo,
        reason: Reason,
    ) -> Result<(), OfflineError> {
        if !safe_id(id) {
            return Err(OfflineError::BadId);
        }
        if !download::is_audio(data) || data.len() as u64 > MAX_LEN {
            return Err(OfflineError::NotAudio);
        }
        self.with(|dir, entries| {
            if self.mark(dir, entries, id, reason)? {
                return Ok(());
            }
            let size = data.len() as u64;
            let mut entry = Entry {
                codec: info.codec,
                kbps: info.kbps,
                size,
                saved: now(),
                played: None,
                reasons: Reasons::default(),
            };
            entry.mark(reason, now());
            let mut next = entries.clone();
            next.insert(id.to_owned(), entry.clone());
            let plan = self.plan(&next);
            if let Some(why) = plan.rejects(id) {
                return Err(why);
            }
            self.check_free(size)?;
            std::fs::create_dir_all(dir)?;
            apply(dir, entries, &plan)?;
            index::write_atomic(dir, id, data)?;
            entries.insert(id.to_owned(), entry);
            let saved = index::save(dir, entries);
            if saved.is_err() {
                // Без записи в индексе файл всё равно удалили бы при открытии.
                entries.remove(id);
                let _ = std::fs::remove_file(dir.join(id));
            }
            saved
        })
    }

    /// Добавляет причину хранения. `false` — копии нет (или файл не того
    /// размера: его надо сохранить заново).
    pub fn add_reason(&self, id: &str, reason: Reason) -> Result<bool, OfflineError> {
        self.with(|dir, entries| self.mark(dir, entries, id, reason))
    }

    /// То же под уже взятым замком. Новая причина может превысить лимит
    /// числа — лишнее вытесняется.
    fn mark(
        &self,
        dir: &Path,
        entries: &mut BTreeMap<String, Entry>,
        id: &str,
        reason: Reason,
    ) -> Result<bool, OfflineError> {
        let Some(entry) = entries.get_mut(id) else {
            return Ok(false);
        };
        if !std::fs::metadata(dir.join(id)).is_ok_and(|meta| meta.len() == entry.size) {
            delete(dir, entries, id)?;
            return Ok(false);
        }
        entry.mark(reason, now());
        let plan = self.plan(entries);
        apply(dir, entries, &plan)?;
        index::save(dir, entries)?;
        Ok(true)
    }

    /// Снимает причину хранения (для лайка время не важно); без причин копия
    /// удаляется. `true` — удалена.
    pub fn remove_reason(&self, id: &str, reason: Reason) -> Result<bool, OfflineError> {
        self.with(|dir, entries| {
            let Some(entry) = entries.get_mut(id) else {
                return Ok(false);
            };
            if !entry.reasons.remove(reason) {
                return Ok(false);
            }
            if entry.reasons.is_empty() {
                delete(dir, entries, id)?;
                return Ok(true);
            }
            index::save(dir, entries)?;
            Ok(false)
        })
    }

    /// Приводит копии в согласие с лимитами (после их уменьшения).
    pub fn enforce(&self) -> Result<(), OfflineError> {
        self.with(|dir, entries| {
            let plan = self.plan(entries);
            if plan.is_empty() {
                return Ok(());
            }
            apply(dir, entries, &plan)?;
            index::save(dir, entries)
        })
    }

    /// Удаляет одну копию.
    pub fn remove(&self, id: &str) -> Result<(), OfflineError> {
        self.with(|dir, entries| {
            if entries.contains_key(id) {
                delete(dir, entries, id)?;
            }
            Ok(())
        })
    }

    /// «Удалить всё»: все копии этого и чужих аккаунтов. Хранилище остаётся
    /// рабочим.
    pub fn clear(&self) -> Result<(), OfflineError> {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(OfflineError::Closed);
        }
        state.index = None;
        match self.inner.dir.parent() {
            Some(root) => remove_tree(root),
            None => Ok(()),
        }
    }
}

/// Скачивает трек в хранилище «как пришёл»: ссылка, докачка и повторы — те же,
/// что у «Скачать». Копия уже есть — без трафика добавляется только причина.
/// Отмена — бросить будущее: до конца загрузки на диск ничего не пишется.
pub async fn save(
    offline: &Offline,
    access: &Access<'_>,
    id: &str,
    reason: Reason,
) -> Result<(), OfflineError> {
    if !safe_id(id) {
        return Err(OfflineError::BadId);
    }
    let (store, track) = (offline.clone(), id.to_owned());
    let exists = blocking(move || {
        let exists = store.add_reason(&track, reason)?;
        if !exists {
            // Места на диске нет — не тратим трафик.
            store.check_free(0)?;
        }
        Ok(exists)
    })
    .await?;
    if exists {
        return Ok(());
    }
    let (data, info) = download::fetch_track(access, id).await?;
    let (store, track) = (offline.clone(), id.to_owned());
    blocking(move || store.put(&track, &data, info, reason)).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, OfflineError> + Send + 'static,
) -> Result<T, OfflineError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| OfflineError::Interrupted)?
}

/// Удаляет копии всех аккаунтов в папке `root`. Открытые хранилища этой папки
/// закрываются: запоздавшая загрузка ничего не запишет.
pub fn remove_all(root: &Path) -> Result<(), OfflineError> {
    let mut open = lock(&OPEN);
    for inner in open.iter().filter_map(Weak::upgrade) {
        if inner.dir.starts_with(root) {
            let mut state = lock(&inner.state);
            state.closed = true;
            state.index = None;
        }
    }
    // Закрытые больше не выдаём: следующий вход получит свежее хранилище.
    open.retain(|weak| {
        weak.upgrade()
            .is_some_and(|inner| !inner.dir.starts_with(root))
    });
    remove_tree(root)
}

/// Выход из аккаунта: все копии с этого компьютера. Блокирует поток.
pub fn forget_all() -> Result<(), OfflineError> {
    if hands_off() {
        return Ok(());
    }
    let dirs = AppDirs::discover().map_err(|err| OfflineError::Disk(err.to_string()))?;
    remove_all(&dirs.offline_dir())
}

fn remove_tree(root: &Path) -> Result<(), OfflineError> {
    match std::fs::remove_dir_all(root) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// Удаляет файл копии; записи в индексе не трогает.
fn delete_file(dir: &Path, id: &str) -> Result<(), OfflineError> {
    match std::fs::remove_file(dir.join(id)) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// Удаляет файл копии и запись о нём.
fn delete(dir: &Path, entries: &mut BTreeMap<String, Entry>, id: &str) -> Result<(), OfflineError> {
    delete_file(dir, id)?;
    entries.remove(id);
    index::save(dir, entries)
}

/// Выполняет план вытеснения (индекс пишет вызывающий; при сбое — сразу).
fn apply(
    dir: &Path,
    entries: &mut BTreeMap<String, Entry>,
    plan: &limits::Plan,
) -> Result<(), OfflineError> {
    for id in &plan.unlike {
        if let Some(entry) = entries.get_mut(id) {
            entry.reasons.liked = None;
        }
    }
    for (id, _) in &plan.remove {
        // Записи о новом, ещё не сохранённом треке здесь нет.
        if !entries.contains_key(id) {
            continue;
        }
        if let Err(err) = delete_file(dir, id) {
            let _ = index::save(dir, entries);
            return Err(err);
        }
        entries.remove(id);
    }
    Ok(())
}

/// Файл целиком, если он того же размера и похож на звук.
fn read_checked(path: &Path, size: u64) -> io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() != size || size > MAX_LEN {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::with_capacity(usize::try_from(size).unwrap_or_default());
    file.take(size).read_to_end(&mut data)?;
    if data.len() as u64 != size || !download::is_audio(&data) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}

/// Начало файла: по нему узнаётся кодек при восстановлении индекса.
fn read_head(path: &Path) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(HEAD as u64)
        .read_to_end(&mut head)?;
    Ok(head)
}

/// Номер трека приходит из сети и становится именем файла: только латиница,
/// цифры, `-` и `_`, без зарезервированных в Windows имён.
fn safe_id(id: &str) -> bool {
    let plain = !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    let lower = id.to_ascii_lowercase();
    let numbered = ["com", "lpt"].iter().any(|port| {
        lower
            .strip_prefix(port)
            .is_some_and(|rest| rest.len() == 1 && rest.bytes().all(|byte| byte.is_ascii_digit()))
    });
    plain && !numbered && !matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
}

fn now() -> u64 {
    seconds(SystemTime::now())
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Кодек по началу файла.
fn sniff_codec(head: &[u8]) -> Option<Codec> {
    download::codec_of(head)
}
