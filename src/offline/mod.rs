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
pub mod metered;
mod prefs;
pub mod sync;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::{Codec, StreamInfo, Track};
use crate::download::{self, Access, DownloadError};
use crate::player::MAX_LEN;
use crate::storage::{self, AppDirs};
use crate::ui::queue_store::StoredTrack;
pub use index::{Entry, Index, Reason, Reasons, Stop, Wanted, is_url_key, key_track, url_key};
pub use limits::Limits;
pub use prefs::Prefs;

/// Сколько байт начала файла смотрим, узнавая звук.
const HEAD: usize = 64 * 1024;
/// Самое длинное имя файла копии.
const MAX_ID: usize = 64;
/// Сколько должно остаться свободным на диске после сохранения копии.
const RESERVE: u64 = 1 << 30;
/// Снимок «Мне нравится» рядом с копиями. Точка в имени: это не трек, и
/// открытие индекса файл не трогает.
const LIKED_FILE: &str = "liked.json";
/// Сколько подсказок о треках держим для копий из плеера.
const MAX_HINTS: usize = 64;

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
    #[error("загрузка отменена")]
    Cancelled,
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
    index: Option<Index>,
    /// Копии удалены выходом из аккаунта: больше ничего не пишем.
    closed: bool,
    /// Растёт при «Удалить всё»: загрузка, начатая раньше, ничего не пишет.
    epoch: u64,
}

/// То, что меняется без ожидания диска.
struct Settings {
    limits: Limits,
    /// Играющий трек: его не вытесняем.
    playing: Option<String>,
    /// Свободное место на диске с папкой.
    free: fn(&Path) -> Option<u64>,
    /// Что за треки под какими номерами: для копий, которые пишет плеер.
    hints: HashMap<String, Track>,
}

/// Одно изменение пакета [`Offline::update`].
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Добавить причину копии.
    Add(String, Reason),
    /// Снять причину; без причин копия удаляется.
    Drop(String, Reason),
    /// Записать данные трека.
    Describe(String, Box<Track>),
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
                epoch: 0,
            }),
            settings: Mutex::new(Settings {
                limits: Limits::default(),
                playing: None,
                free: disk::free,
                hints: HashMap::new(),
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
        work: impl FnOnce(&Path, &mut Index) -> Result<T, OfflineError>,
    ) -> Result<T, OfflineError> {
        self.with_epoch(None, work)
    }

    /// То же; с номером `epoch` — только если после него не было «Удалить
    /// всё». Номер сверяется под тем же замком, что и запись.
    fn with_epoch<T>(
        &self,
        epoch: Option<u64>,
        work: impl FnOnce(&Path, &mut Index) -> Result<T, OfflineError>,
    ) -> Result<T, OfflineError> {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(OfflineError::Closed);
        }
        if epoch.is_some_and(|epoch| epoch != state.epoch) {
            return Err(OfflineError::Cancelled);
        }
        let mut index = match state.index.take() {
            Some(index) => index,
            None => index::open(&self.inner.dir)?,
        };
        let result = work(&self.inner.dir, &mut index);
        state.index = Some(index);
        result
    }

    /// План вытеснения по текущим лимитам.
    fn plan(&self, entries: &BTreeMap<String, Entry>) -> limits::Plan {
        let settings = lock(&self.inner.settings);
        limits::plan(entries, &settings.limits, settings.playing.as_deref())
    }

    pub fn limits(&self) -> Limits {
        lock(&self.inner.settings).limits
    }

    /// Запоминает, что за трек лежит (или будет лежать) под номером `id`.
    /// Диск не трогает.
    pub fn hint(&self, id: &str, track: &Track) {
        let mut settings = lock(&self.inner.settings);
        if settings.hints.len() >= MAX_HINTS {
            settings.hints.clear();
        }
        settings.hints.insert(id.to_owned(), track.clone());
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

    /// Всё содержимое индекса.
    pub fn snapshot(&self) -> Result<Index, OfflineError> {
        self.with(|_, index| Ok(index.clone()))
    }

    /// Все копии: номер трека и запись о нём.
    pub fn entries(&self) -> Result<BTreeMap<String, Entry>, OfflineError> {
        self.with(|_, index| Ok(index.tracks.clone()))
    }

    /// Запись о копии трека.
    pub fn entry(&self, id: &str) -> Result<Option<Entry>, OfflineError> {
        self.with(|_, index| Ok(index.tracks.get(id).cloned()))
    }

    /// Сколько байт занимают копии аккаунта.
    pub fn total_size(&self) -> Result<u64, OfflineError> {
        self.with(|_, index| Ok(index.used()))
    }

    /// Скачанное для показа без сети: номер копии, трек и время сохранения,
    /// новые впереди. Восстановленные копии без данных сюда не входят.
    pub fn saved_tracks(&self) -> Result<Vec<(String, Track, u64)>, OfflineError> {
        self.with(|_, index| {
            let mut list: Vec<(String, Track, u64)> = index
                .tracks
                .iter()
                .filter_map(|(id, entry)| Some((id.clone(), entry.track()?, entry.saved)))
                .collect();
            list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            Ok(list)
        })
    }

    /// Вход подтверждён под этим аккаунтом: копии прежних удаляются.
    pub fn remove_other_accounts(&self) -> Result<(), OfflineError> {
        let (Some(root), Some(own)) = (self.inner.dir.parent(), self.inner.dir.file_name()) else {
            return Ok(());
        };
        let listing = match std::fs::read_dir(root) {
            Ok(listing) => listing,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        for item in listing {
            let item = item?;
            let name = item.file_name();
            // Папки аккаунтов названы его номером; прочее не наше.
            let account = name
                .to_str()
                .is_some_and(|name| name.parse::<u64>().is_ok());
            if account && name != own && item.file_type()?.is_dir() {
                remove_tree(&item.path())?;
            }
        }
        Ok(())
    }

    /// Номер для [`Offline::put_at`]: «Удалить всё» после него запрещает запись.
    pub fn epoch(&self) -> u64 {
        lock(&self.inner.state).epoch
    }

    /// Читает копию трека для плеера и отмечает, когда его играли. Битая копия
    /// (пропала, другой размер, не звук) удаляется, ответ — `None`. Сбой
    /// чтения (файл занят, нет прав) — ошибка, копия остаётся.
    pub fn load(&self, id: &str) -> Result<Option<Copy>, OfflineError> {
        if !safe_id(id) {
            return Ok(None);
        }
        self.with(|dir, index| {
            let Some(entry) = index.tracks.get_mut(id) else {
                return Ok(None);
            };
            match read_checked(&dir.join(id), entry.size) {
                Ok(data) => {
                    let info = entry.info();
                    entry.played = Some(now());
                    // Не записалась отметка — копия всё равно играет.
                    let _ = index::save(dir, index);
                    Ok(Some(Copy { data, info }))
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
                {
                    delete(dir, index, id)?;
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
        self.put_at(self.epoch(), id, data, info, reason)
    }

    /// Сохраняет звук, взятый по прямой ссылке `url`. Номер трека — из
    /// подсказки по ссылке ([`Offline::hint`]); без неё сохранить нечего.
    /// Уже есть копия по этой ссылке — добавляет причину.
    pub fn put_url(&self, url: &str, data: &[u8], reason: Reason) -> Result<bool, OfflineError> {
        let track = lock(&self.inner.settings).hints.get(url).cloned();
        let Some(track) = track else {
            return Ok(false);
        };
        let info = url_info(data)?;
        let key = url_key(&track.id);
        self.put_from(self.epoch(), &key, Some(url), data, info, reason)?;
        Ok(true)
    }

    /// Ключ копии, взятой по ссылке `url`.
    pub fn find_url(&self, url: &str) -> Result<Option<String>, OfflineError> {
        self.with(|_, index| {
            Ok(index
                .tracks
                .iter()
                .find(|(_, entry)| entry.source.as_deref() == Some(url))
                .map(|(key, _)| key.clone()))
        })
    }

    /// Копия, взятая по ссылке `url`, для плеера ([`Offline::load`]).
    pub fn load_url(&self, url: &str) -> Result<Option<Copy>, OfflineError> {
        match self.find_url(url)? {
            Some(key) => self.load(&key),
            None => Ok(None),
        }
    }

    /// То же для загрузки, начатой при номере `epoch` ([`Offline::epoch`]).
    pub fn put_at(
        &self,
        epoch: u64,
        id: &str,
        data: &[u8],
        info: StreamInfo,
        reason: Reason,
    ) -> Result<(), OfflineError> {
        self.put_from(epoch, id, None, data, info, reason)
    }

    /// То же для звука по ссылке `source` (`None` — звук Яндекса). Копия под
    /// тем же ключом, взятая по другой ссылке, заменяется.
    fn put_from(
        &self,
        epoch: u64,
        id: &str,
        source: Option<&str>,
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
        let hint = lock(&self.inner.settings)
            .hints
            .get(source.unwrap_or(id))
            .cloned();
        self.with_epoch(Some(epoch), |dir, index| {
            let same = index
                .tracks
                .get(id)
                .is_none_or(|old| old.source.as_deref() == source);
            if same && self.mark(dir, index, id, reason)? {
                return Ok(());
            }
            let size = data.len() as u64;
            let mut entry = Entry::new(info, size, now());
            entry.source = source.map(str::to_owned);
            // Замена устаревшей копии: её причины и данные остаются.
            if let Some(old) = index.tracks.get(id) {
                entry.reasons = old.reasons;
                entry.played = old.played;
                if let Some(track) = old.track() {
                    entry.describe(&track);
                }
            }
            entry.mark(reason, now());
            let mut next = index.tracks.clone();
            // Прежняя копия того же трека под другим номером (заменили на
            // другую версию): причины переходят к новой.
            let mut stale = Vec::new();
            if let Some(track) = &hint {
                entry.describe(track);
                next.retain(|key, old| {
                    let same = key != id && old.origin(key) == track.id;
                    if same && (old.reasons.liked.is_some() || old.reasons.single) {
                        entry.reasons.liked = entry.reasons.liked.or(old.reasons.liked);
                        entry.reasons.single |= old.reasons.single;
                        stale.push(key.clone());
                        false
                    } else {
                        true
                    }
                });
            }
            next.insert(id.to_owned(), entry.clone());
            let plan = self.plan(&next);
            if let Some(why) = plan.rejects(id) {
                return Err(why);
            }
            self.check_free(size)?;
            std::fs::create_dir_all(dir)?;
            for old in &stale {
                delete_file(dir, old)?;
                index.tracks.remove(old);
            }
            apply(dir, index, &plan)?;
            index::write_atomic(dir, id, data)?;
            index.tracks.insert(id.to_owned(), entry);
            let saved = index::save(dir, index);
            if saved.is_err() {
                // Без записи в индексе файл всё равно удалили бы при открытии.
                index.tracks.remove(id);
                let _ = std::fs::remove_file(dir.join(id));
            }
            saved
        })
    }

    /// Добавляет причину хранения. `false` — копии нет (или файл не того
    /// размера: его надо сохранить заново).
    pub fn add_reason(&self, id: &str, reason: Reason) -> Result<bool, OfflineError> {
        self.with(|dir, index| self.mark(dir, index, id, reason))
    }

    /// То же под уже взятым замком. Новая причина может превысить лимит
    /// числа — лишнее вытесняется.
    fn mark(
        &self,
        dir: &Path,
        index: &mut Index,
        id: &str,
        reason: Reason,
    ) -> Result<bool, OfflineError> {
        // Подсказка о треке копии по ссылке лежит под самой ссылкой.
        let hint = index.tracks.get(id).and_then(|entry| {
            let key = entry.source.as_deref().unwrap_or(id);
            lock(&self.inner.settings).hints.get(key).cloned()
        });
        let Some(entry) = index.tracks.get_mut(id) else {
            return Ok(false);
        };
        if !std::fs::metadata(dir.join(id)).is_ok_and(|meta| meta.len() == entry.size) {
            delete(dir, index, id)?;
            return Ok(false);
        }
        entry.mark(reason, now());
        if let (false, Some(track)) = (entry.has_meta(), &hint) {
            entry.describe(track);
        }
        let plan = self.plan(&index.tracks);
        apply(dir, index, &plan)?;
        index::save(dir, index)?;
        Ok(true)
    }

    /// Пачка изменений одной записью индекса (лайков бывают тысячи). Номера
    /// без копии пропускаются. Затем лишнее по лимитам вытесняется.
    pub fn update(&self, changes: &[Change]) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            let before = index.tracks.clone();
            let mut emptied = Vec::new();
            for change in changes {
                match change {
                    Change::Add(id, reason) => {
                        if let Some(entry) = index.tracks.get_mut(id) {
                            entry.mark(*reason, now());
                        }
                    }
                    Change::Drop(id, reason) => {
                        if let Some(entry) = index.tracks.get_mut(id)
                            && entry.reasons.remove(*reason)
                            && entry.reasons.is_empty()
                        {
                            emptied.push(id.clone());
                        }
                    }
                    Change::Describe(id, track) => {
                        if let Some(entry) = index.tracks.get_mut(id) {
                            entry.describe(track);
                        }
                    }
                }
            }
            for id in emptied {
                // Причину могли вернуть следующим изменением той же пачки.
                if index
                    .tracks
                    .get(&id)
                    .is_some_and(|entry| entry.reasons.is_empty())
                {
                    delete_file(dir, &id)?;
                    index.tracks.remove(&id);
                }
            }
            let plan = self.plan(&index.tracks);
            apply(dir, index, &plan)?;
            if index.tracks != before {
                index::save(dir, index)?;
            }
            Ok(())
        })
    }

    /// Снимает причину хранения (для лайка время не важно); без причин копия
    /// удаляется. `true` — удалена.
    pub fn remove_reason(&self, id: &str, reason: Reason) -> Result<bool, OfflineError> {
        self.with(|dir, index| {
            let Some(entry) = index.tracks.get_mut(id) else {
                return Ok(false);
            };
            if !entry.reasons.remove(reason) {
                return Ok(false);
            }
            if entry.reasons.is_empty() {
                delete(dir, index, id)?;
                return Ok(true);
            }
            index::save(dir, index)?;
            Ok(false)
        })
    }

    /// Приводит копии в согласие с лимитами (после их уменьшения).
    pub fn enforce(&self) -> Result<(), OfflineError> {
        self.update(&[])
    }

    /// Поместится ли по лимитам ещё один лайк порядка `rank`. Размер заранее
    /// не известен: берём средний у копий.
    pub fn fits_liked(&self, rank: u64) -> Result<bool, OfflineError> {
        self.with(|_, index| {
            let count = u64::try_from(index.tracks.len()).unwrap_or(u64::MAX);
            let size = index.used().checked_div(count).unwrap_or(1);
            let info = StreamInfo {
                codec: Codec::Mp3,
                kbps: None,
            };
            let mut next = index.tracks.clone();
            let mut entry = Entry::new(info, size, now());
            entry.reasons.liked = Some(rank);
            // Такого номера у настоящей копии не бывает.
            next.insert(String::new(), entry);
            Ok(self.plan(&next).rejects("").is_none())
        })
    }

    /// Лайк порядка `rank` не поместился: не качать его и более старые, пока
    /// лимит и занятое место не изменятся.
    pub fn note_full(&self, rank: u64) -> Result<(), OfflineError> {
        let bytes = self.limits().bytes;
        self.with(|dir, index| {
            index.stop = Some(Stop {
                bytes,
                used: index.used(),
                rank,
            });
            std::fs::create_dir_all(dir)?;
            index::save(dir, index)
        })
    }

    /// Удаляет одну копию.
    pub fn remove(&self, id: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            if index.tracks.contains_key(id) {
                delete(dir, index, id)?;
            }
            Ok(())
        })
    }

    /// Запоминает просьбу «Скачать» до сохранения или окончательного отказа.
    pub fn want(&self, track: &Track) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            index
                .wanted
                .insert(track.id.clone(), Wanted::new(track, now()));
            std::fs::create_dir_all(dir)?;
            index::save(dir, index)
        })
    }

    /// Просьба выполнена или отклонена окончательно.
    pub fn unwant(&self, origin: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            if index.wanted.remove(origin).is_some() {
                index::save(dir, index)?;
            }
            Ok(())
        })
    }

    /// Пишет снимок «Мне нравится», если он изменился.
    pub fn save_liked(&self, tracks: &[Track]) -> Result<(), OfflineError> {
        let stored: Vec<StoredTrack> = tracks.iter().map(StoredTrack::from).collect();
        let bytes =
            serde_json::to_vec(&stored).map_err(|err| OfflineError::Disk(err.to_string()))?;
        self.with(|dir, _| {
            if std::fs::read(dir.join(LIKED_FILE)).is_ok_and(|old| old == bytes) {
                return Ok(());
            }
            std::fs::create_dir_all(dir)?;
            index::write_atomic(dir, LIKED_FILE, &bytes)
        })
    }

    /// Снимок «Мне нравится»; нет или битый — `None`.
    pub fn load_liked(&self) -> Result<Option<Vec<Track>>, OfflineError> {
        self.with(|dir, _| {
            let bytes = match std::fs::read(dir.join(LIKED_FILE)) {
                Ok(bytes) => bytes,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            Ok(serde_json::from_slice::<Vec<StoredTrack>>(&bytes)
                .ok()
                .map(|stored| {
                    stored
                        .into_iter()
                        .filter_map(StoredTrack::into_track)
                        .collect()
                }))
        })
    }

    /// «Удалить из скачанного»: копии трека `origin` (под любым номером) и
    /// отказ качать его самому.
    pub fn refuse(&self, origin: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            let keys: Vec<String> = index
                .tracks
                .iter()
                .filter(|(key, entry)| *key == origin || entry.origin(key) == origin)
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys {
                delete_file(dir, &key)?;
                index.tracks.remove(&key);
            }
            index.refused.insert(origin.to_owned());
            index.wanted.remove(origin);
            std::fs::create_dir_all(dir)?;
            index::save(dir, index)
        })
    }

    /// Трек скачивают вручную: отказ и пометка о негодности снимаются.
    pub fn allow(&self, origin: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            let refused = index.refused.remove(origin);
            let bad = index.bad.remove(origin);
            if refused || bad {
                index::save(dir, index)?;
            }
            Ok(())
        })
    }

    /// Трек не скачать (недоступен): по кругу не пробуем, копии не трогаем.
    pub fn mark_bad(&self, origin: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            if index.bad.insert(origin.to_owned()) {
                std::fs::create_dir_all(dir)?;
                index::save(dir, index)?;
            }
            Ok(())
        })
    }

    /// Недоступный или не декодирующийся трек: его копии удаляются, сам он
    /// по кругу не качается.
    pub fn reject(&self, id: &str) -> Result<(), OfflineError> {
        self.with(|dir, index| {
            let origin = index
                .tracks
                .get(id)
                .map_or(id, |entry| entry.origin(id))
                .to_owned();
            if index.tracks.contains_key(id) {
                delete_file(dir, id)?;
                index.tracks.remove(id);
            }
            index.bad.insert(origin);
            std::fs::create_dir_all(dir)?;
            index::save(dir, index)
        })
    }

    /// «Удалить всё»: все копии этого и чужих аккаунтов. Хранилище остаётся
    /// рабочим, начатые загрузки ничего не запишут.
    pub fn clear(&self) -> Result<(), OfflineError> {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(OfflineError::Closed);
        }
        state.index = None;
        state.epoch = state.epoch.wrapping_add(1);
        match self.inner.dir.parent() {
            Some(root) => remove_tree(root),
            None => Ok(()),
        }
    }
}

/// Сведения о звуке по ссылке: сервис их не называет, узнаём по файлу.
fn url_info(data: &[u8]) -> Result<StreamInfo, OfflineError> {
    download::codec_of(data)
        .map(|codec| StreamInfo { codec, kbps: None })
        .ok_or(OfflineError::NotAudio)
}

/// Скачивает звук по прямой ссылке `url` в копию трека `track` — тем же
/// кодом, что «Сохранить файлом». Копия по этой ссылке уже есть — без трафика.
pub async fn save_url(
    offline: &Offline,
    access: &Access<'_>,
    track: &Track,
    url: &str,
    reason: Reason,
) -> Result<(), OfflineError> {
    let key = url_key(&track.id);
    if !safe_id(&key) {
        return Err(OfflineError::BadId);
    }
    offline.hint(url, track);
    let epoch = offline.epoch();
    let (store, id, link) = (offline.clone(), key.clone(), url.to_owned());
    let exists = blocking(move || {
        let same = store
            .entry(&id)?
            .is_some_and(|entry| entry.source.as_deref() == Some(link.as_str()));
        let exists = same && store.add_reason(&id, reason)?;
        if !exists {
            store.check_free(0)?;
        }
        Ok(exists)
    })
    .await?;
    if exists {
        return Ok(());
    }
    let data = download::fetch_url(access, url).await?;
    let info = url_info(&data)?;
    let (store, link) = (offline.clone(), url.to_owned());
    blocking(move || store.put_from(epoch, &key, Some(&link), &data, info, reason)).await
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
    let epoch = offline.epoch();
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
    blocking(move || store.put_at(epoch, &track, &data, info, reason)).await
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
fn delete(dir: &Path, index: &mut Index, id: &str) -> Result<(), OfflineError> {
    delete_file(dir, id)?;
    index.tracks.remove(id);
    index::save(dir, index)
}

/// Выполняет план вытеснения (индекс пишет вызывающий; при сбое — сразу).
fn apply(dir: &Path, index: &mut Index, plan: &limits::Plan) -> Result<(), OfflineError> {
    for id in &plan.unlike {
        if let Some(entry) = index.tracks.get_mut(id) {
            entry.reasons.liked = None;
        }
    }
    for (id, _) in &plan.remove {
        // Записи о новом, ещё не сохранённом треке здесь нет.
        if !index.tracks.contains_key(id) {
            continue;
        }
        if let Err(err) = delete_file(dir, id) {
            let _ = index::save(dir, index);
            return Err(err);
        }
        index.tracks.remove(id);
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
