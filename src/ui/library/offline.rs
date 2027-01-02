//! Офлайн в окне: «Скачать» и «Удалить из скачанного» в меню трека,
//! автозагрузка «Мне нравится» и раздел «Настройки → Офлайн».
//!
//! Очередь и порядок — в `crate::offline::sync`, хранилище — в
//! `crate::offline`; здесь загрузки и сообщения. Всё живёт внутри библиотеки,
//! то есть только при подтверждённом Плюсе. Таймеров нет: загрузки двигают
//! события окна и плеера, пауза после ошибок — один отложенный сигнал.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use iced::task::Handle;
use iced::{Element, Task};

use super::{App, Effect, Library, Likes, Message};
use crate::api::{self, AudioQuality, Track};
use crate::download::{Access, DownloadError};
use crate::net;
use crate::offline::sync::{self, Download, Like, Queue, Target};
use crate::offline::{self, Change, Index, Offline, OfflineError, Prefs, Reason, metered};
use crate::player::{Kept, Sound};
use crate::plugins::fckcensor::{self, Decision, ListState};
use crate::plugins::restored::own_track;
use crate::storage::token::StoredToken;
use crate::texts::sentence;
use crate::ui::settings::Entry;
use crate::ui::settings::controls::{segments, setting_row, switch};
use crate::ui::widgets::{self, Kind};

/// Как часто проверять, перестало ли подключение быть лимитным.
const METERED_RECHECK: Duration = Duration::from_secs(5 * 60);

fn needs_recheck(metered: bool, waiting: bool, paused: bool) -> bool {
    metered && waiting && !paused
}

const METERED_TOAST: &str = "Скачается, когда подключение станет обычным";

/// Состояние офлайна в окне.
#[derive(Default)]
pub(super) struct OfflineUi {
    store: Option<Offline>,
    /// `None` — окно их не задавало (режим колоды): офлайн ничего не трогает.
    prefs: Option<Prefs>,
    queue: Queue,
    /// Идущие загрузки по номеру трека из списка. `abort_on_drop`: библиотека
    /// уничтожается (выход из аккаунта) — загрузки прерываются сами.
    handles: HashMap<String, Handle>,
    /// Растёт при отмене всех загрузок: поздние ответы не считаются.
    generation: u64,
    /// Пора заново сверить копии с лайками.
    dirty: bool,
    scanning: bool,
    /// Что скачано: номера копий и треков из списка.
    have: HashSet<String>,
    used: u64,
    count: usize,
    /// Список лайков пришёл не целиком: причину «лайк» не снимаем.
    partial: bool,
    /// Когда отмечены лайки, секунды Unix.
    liked_at: HashMap<String, u64>,
    /// Подключение лимитное: ждём следующего повода.
    metered: bool,
    /// Пауза после ошибок: номер отложенного сигнала.
    backoff: Option<u64>,
    backoffs: u64,
    error: Option<String>,
    /// Номер копии по номеру трека из списка: замены и другие релизы.
    by_origin: HashMap<String, String>,
    /// Треки всех копий, новые впереди: раздел «Скачанное».
    downloaded: Arc<Vec<Track>>,
    /// Копии только из «прослушанного»: их ещё можно закрепить.
    played_only: HashSet<String>,
    /// Невыполненные просьбы прошлого запуска, ждут данных о заменах.
    wanted: Vec<Track>,
    wanted_seen: bool,
    /// «Мне нравится» взято из снимка, а не от сервиса.
    from_snapshot: bool,
    snapshot_dirty: bool,
    snapshot_saving: bool,
    /// Отложенная проверка, перестало ли подключение быть лимитным.
    metered_timer: Option<Handle>,
    /// О лимитном подключении уже сказали.
    metered_told: bool,
    /// Клиент для звука, создаётся при первой загрузке.
    audio_http: Option<reqwest::Client>,
    /// Данные восстановленных копий уже запрашивали в этом запуске.
    described: bool,
}

impl OfflineUi {
    /// «Мне нравится» изменилось: пора переписать снимок.
    pub(super) fn liked_changed(&mut self) {
        self.snapshot_dirty = true;
    }

    /// Список пришёл от сервиса.
    pub(super) fn liked_from_service(&mut self) {
        self.from_snapshot = false;
        self.snapshot_dirty = true;
    }

    pub(super) fn liked_from_snapshot(&mut self) {
        self.from_snapshot = true;
    }

    /// Сколько копий на устройстве.
    pub(super) fn count(&self) -> usize {
        self.count
    }

    /// Треки всех копий, новые впереди.
    pub(super) fn downloaded(&self) -> &Arc<Vec<Track>> {
        &self.downloaded
    }

    /// Сколько байт занимают копии.
    pub(super) fn used(&self) -> u64 {
        self.used
    }

    /// Сколько качается и ждёт.
    pub(super) fn pending(&self) -> usize {
        let (running, waiting) = self.queue.counts();
        running + waiting
    }

    /// Копия, из которой без сети играет трек `origin`: под тем номером, что
    /// играл бы с сетью (`wanted`), а нет такой — любая копия этого трека.
    pub(super) fn copy_for(&self, origin: &str, wanted: Option<&str>) -> Option<String> {
        copy_for(&self.have, &self.by_origin, origin, wanted)
    }

    /// Сеть пропала: загрузки прерываются и ждут.
    pub(super) fn network_lost(&mut self) {
        self.interrupt();
        self.metered_timer = None;
    }

    /// Сеть вернулась: паузы и потраченные попытки забываются.
    pub(super) fn network_back(&mut self) {
        self.backoff = None;
        self.metered = false;
        self.error = None;
        self.queue.forget_attempts();
        self.queue.succeeded();
        self.dirty = true;
    }

    fn prefs(&self) -> Prefs {
        self.prefs.unwrap_or_default()
    }

    pub(super) fn new(store: Option<Offline>) -> Self {
        Self {
            store,
            ..Self::default()
        }
    }

    /// Сердце поставили сейчас: это самый новый лайк.
    pub(super) fn liked_now(&mut self, id: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.liked_at.insert(id.to_owned(), now);
    }

    /// Пришёл список FckCensor: у копий без данных может найтись описание.
    pub(super) fn describe_again(&mut self) {
        self.described = false;
    }

    /// Копии могли добавиться мимо окна (плеер сохранил сыгранный трек).
    pub(super) fn rescan(&mut self) {
        self.dirty = true;
    }

    /// Повод снова спросить, лимитное ли подключение.
    pub(super) fn retry_metered(&mut self) {
        self.metered = false;
    }

    /// Прерывает идущие загрузки; они возвращаются в начало очереди.
    fn interrupt(&mut self) {
        for (_, handle) in self.handles.drain() {
            handle.abort();
        }
        self.generation = self.generation.wrapping_add(1);
        self.queue.interrupt();
    }
}

/// Итог просмотра копий.
#[derive(Debug, Clone, Default)]
pub struct Scanned {
    /// `None` — список лайков не сверялся, очередь не трогаем.
    downloads: Option<Vec<Download>>,
    have: HashSet<String>,
    by_origin: HashMap<String, String>,
    played_only: HashSet<String>,
    /// Невыполненные просьбы «Скачать», раньше попрошенные впереди.
    wanted: Vec<Track>,
    used: u64,
    count: usize,
    /// Копии без данных трека.
    undescribed: Vec<String>,
    /// Треки всех копий, новые впереди.
    downloaded: Vec<Track>,
    /// Индекс целиком: ищем копии с устаревшей ссылкой.
    index: Arc<Index>,
}

/// Снят ли локальный лайк трека из списка FckCensor: в списке сервиса его нет
/// никогда, а сам список сердец (`local`) мог ещё не прочитаться.
fn keeps_local_like(origin: &str, local: Option<&HashSet<String>>) -> bool {
    own_track(origin) && local.is_none_or(|local| local.contains(origin))
}

fn copy_for(
    have: &HashSet<String>,
    by_origin: &HashMap<String, String>,
    origin: &str,
    wanted: Option<&str>,
) -> Option<String> {
    wanted
        .filter(|id| have.contains(*id))
        .map(str::to_owned)
        .or_else(|| by_origin.get(origin).cloned())
        .or_else(|| have.get(origin).cloned())
}

/// Чем кончилась загрузка.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// Номер сохранённой копии.
    Saved(String),
    /// Подключение лимитное.
    Metered,
    /// Не помещается по лимитам.
    Full,
    /// Сверх лимита числа.
    OverCount,
    /// Недоступен или прислали не то: по кругу не качаем.
    Bad,
    /// Диск: дальше качать незачем.
    Disk(String),
    Unauthorized,
    /// Временная неудача; `limited` — сервис просит подождать.
    Failed {
        limited: bool,
        text: String,
    },
    /// Сети нет: попытки трека не тратятся.
    NoNetwork(String),
    Cancelled,
}

impl From<OfflineError> for Done {
    fn from(err: OfflineError) -> Self {
        match err {
            OfflineError::Limit => Self::Full,
            OfflineError::OverCount => Self::OverCount,
            OfflineError::DiskFull
            | OfflineError::NoSpace
            | OfflineError::NoAccess
            | OfflineError::Disk(_) => Self::Disk(err.to_string()),
            OfflineError::Closed | OfflineError::Cancelled | OfflineError::Interrupted => {
                Self::Cancelled
            }
            OfflineError::BadId | OfflineError::NotAudio => Self::Bad,
            OfflineError::Download(err) => match err {
                DownloadError::Unauthorized => Self::Unauthorized,
                DownloadError::Unavailable | DownloadError::Format | DownloadError::Flac(_) => {
                    Self::Bad
                }
                DownloadError::Cancelled => Self::Cancelled,
                DownloadError::Net(text) => Self::NoNetwork(text),
                err => Self::Failed {
                    limited: matches!(err, DownloadError::Limited),
                    text: err.to_string(),
                },
            },
        }
    }
}

#[derive(Clone)]
pub enum Msg {
    /// «Скачать» в меню трека.
    Download(Track),
    /// «Удалить из скачанного».
    Remove(Track),
    /// Копии сверены.
    Scanned(Result<Scanned, String>),
    /// Время лайков из API и пришёл ли список целиком.
    LikeTimes(Arc<HashMap<String, u64>>, bool),
    /// Закончилась загрузка трека (номер из списка) поколения `u64`.
    Done(u64, String, Done),
    /// Пауза после ошибок кончилась.
    Resume(u64),
    /// Данные восстановленных копий.
    Described(Vec<(String, Track)>),
    /// «Удалить всё» или «Удалить из скачанного» выполнено.
    Removed(Result<(), String>),
    /// Пора снова спросить, лимитное ли подключение.
    MeteredRetry,
    /// Снимок «Мне нравится» с диска: им показываем список без сети.
    Snapshot(Option<Arc<Vec<Track>>>),
    SnapshotSaved,
    /// Копиям дозаписаны данные треков.
    Rescan,
}

fn msg(msg: Msg) -> Message {
    Message::Offline(msg)
}

/// Работа с диском вне потока интерфейса.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, OfflineError> + Send + 'static,
) -> Result<T, OfflineError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| OfflineError::Interrupted)?
}

/// Всё, что нужно одной загрузке.
struct Run {
    store: Offline,
    http: reqwest::Client,
    audio_http: reqwest::Client,
    token: Arc<StoredToken>,
    quality: AudioQuality,
    job: Download,
    manual: bool,
    block_metered: bool,
}

async fn run(
    run: Run,
    keep: Option<tokio::sync::oneshot::Receiver<Result<Kept, OfflineError>>>,
) -> Done {
    match run_inner(run, keep).await {
        Ok(done) => done,
        Err(err) => err.into(),
    }
}

async fn run_inner(
    run: Run,
    keep: Option<tokio::sync::oneshot::Receiver<Result<Kept, OfflineError>>>,
) -> Result<Done, OfflineError> {
    let Run {
        store,
        http,
        audio_http,
        token,
        quality,
        job,
        manual,
        block_metered,
    } = run;
    if manual {
        let (copies, track) = (store.clone(), job.track.clone());
        blocking(move || {
            copies.allow(&track.id)?;
            copies.want(&track)
        })
        .await?;
    }
    // Трек целиком в памяти плеера: трафик не нужен.
    if let Some(answer) = keep
        && let Ok(kept) = answer.await
        && kept? == Kept::Saved
    {
        finished(&store, manual, &job).await;
        return Ok(Done::Saved(job.id));
    }
    let (copies, id, url) = (store.clone(), job.id.clone(), job.url.clone());
    let exists = !job.search
        && blocking(move || {
            Ok(copies.entry(&id)?.is_some_and(|entry| {
                url.as_deref()
                    .is_none_or(|url| entry.source.as_deref() == Some(url))
            }))
        })
        .await?;
    if !exists {
        if block_metered
            && tokio::task::spawn_blocking(metered::is_metered)
                .await
                .unwrap_or(false)
        {
            return Ok(Done::Metered);
        }
        if let (false, Reason::Liked(rank)) = (manual, job.reason) {
            let copies = store.clone();
            if !blocking(move || copies.fits_liked(rank)).await? {
                return Ok(Done::Full);
            }
        }
    }
    let id = if job.search {
        let search = fckcensor::find_explicit(&http, &token.access_token, &job.track);
        // Ошибка или долго — берём сам трек, как плеер.
        match tokio::time::timeout(fckcensor::SEARCH_TIMEOUT, search).await {
            Ok(Ok(Some(found))) => found,
            _ => job.track.id.clone(),
        }
    } else {
        job.id.clone()
    };
    let access = Access {
        http: &http,
        audio_http: &audio_http,
        token: &token.access_token,
        quality,
    };
    match &job.url {
        Some(url) => offline::save_url(&store, &access, &job.track, url, job.reason).await?,
        None => {
            store.hint(&id, &job.track);
            offline::save(&store, &access, &id, job.reason).await?;
        }
    }
    finished(&store, manual, &job).await;
    Ok(Done::Saved(id))
}

/// Просьба выполнена. Не записалось — выполним ещё раз в следующий запуск,
/// без трафика.
async fn finished(store: &Offline, manual: bool, job: &Download) {
    if manual {
        let (copies, origin) = (store.clone(), job.track.id.clone());
        let _ = blocking(move || copies.unwant(&origin)).await;
    }
}

/// Сверка копий с лайками. Блокирует поток.
fn scan(
    store: &Offline,
    prefs: Prefs,
    likes: Option<&[Like]>,
    partial: bool,
    local: Option<&HashSet<String>>,
) -> Result<Scanned, OfflineError> {
    let limits = prefs.limits();
    store.set_limits(limits);
    let downloads = match likes {
        Some(likes) => {
            let mut found = sync::scan(&store.snapshot()?, &limits, likes, prefs.liked);
            if partial {
                found
                    .changes
                    .retain(|change| !matches!(change, Change::Drop(..)));
            }
            let index = store.snapshot()?;
            found.changes.retain(|change| match change {
                Change::Drop(key, _) => !index
                    .tracks
                    .get(key)
                    .is_some_and(|entry| keeps_local_like(entry.origin(key), local)),
                _ => true,
            });
            store.update(&found.changes)?;
            Some(found.downloads)
        }
        None => {
            store.enforce()?;
            None
        }
    };
    let index = store.snapshot()?;
    let mut have = HashSet::new();
    let mut by_origin = HashMap::new();
    let mut played_only = HashSet::new();
    let mut undescribed = Vec::new();
    for (key, entry) in &index.tracks {
        have.insert(key.clone());
        have.insert(entry.origin(key).to_owned());
        by_origin.insert(entry.origin(key).to_owned(), key.clone());
        if entry.reasons.liked.is_none() && !entry.reasons.single {
            played_only.insert(key.clone());
            played_only.insert(entry.origin(key).to_owned());
        }
        if !entry.has_meta() {
            undescribed.push(key.clone());
        }
    }
    Ok(Scanned {
        downloads,
        used: index.used(),
        count: index.tracks.len(),
        have,
        by_origin,
        played_only,
        wanted: index.wanted_tracks(),
        downloaded: super::downloaded::tracks(&index),
        undescribed,
        index: Arc::new(index),
    })
}

/// «1,2 ГБ», «340 МБ».
pub(super) fn size_text(bytes: u64) -> String {
    let megabytes = bytes >> 20;
    if megabytes < 1024 {
        format!("{megabytes} МБ")
    } else {
        format!("{:.1} ГБ", megabytes as f64 / 1024.0).replace('.', ",")
    }
}

impl Library {
    /// Настройки офлайна из `config.toml`; приходят от приложения.
    pub fn set_offline_prefs(&mut self, prefs: Prefs) -> Task<Message> {
        if self.off.prefs == Some(prefs) {
            return Task::none();
        }
        let before = self.off.prefs.replace(prefs).unwrap_or_default();
        if let Some(store) = &self.off.store {
            store.set_limits(prefs.limits());
        }
        if let Ok(engine) = &self.engine {
            engine.set_keep_played(prefs.played);
        }
        if !prefs.liked {
            self.off.queue.clear_auto();
        }
        if prefs.paused && !before.paused {
            self.off.interrupt();
        }
        self.off.error = None;
        self.off.backoff = None;
        self.off.queue.forget_attempts();
        self.offline_changed();
        self.offline_pump()
    }

    /// Удаляет копии других аккаунтов (в фоне).
    pub(super) fn offline_forget_others(&self) -> Task<Message> {
        let Some(store) = self.off.store.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                // Не вышло — попробуем в следующий запуск.
                let _ = blocking(move || store.remove_other_accounts()).await;
            },
            |()| Message::Noop,
        )
    }

    /// Есть ли куда скачивать (плеер создан — Плюс подтверждён, сеть есть).
    pub(super) fn can_offline(&self) -> bool {
        self.off.store.is_some() && self.engine.is_ok() && self.http.is_some() && !self.net_off
    }

    /// Копия только из «прослушанного»: «Скачать» её закрепит.
    pub(super) fn is_played_only(&self, track: &Track) -> bool {
        self.off.played_only.contains(&track.id)
            || matches!(
                self.decide(track),
                Decision::Play(Sound::Track(id)) if self.off.played_only.contains(&id)
            )
    }

    /// Скачан ли трек.
    pub(super) fn is_offline(&self, track: &Track) -> bool {
        self.off.have.contains(&track.id)
            || matches!(
                self.decide(track),
                Decision::Play(Sound::Track(id)) if self.off.have.contains(&id)
            )
    }

    /// Трек сейчас заиграет под номером `id`: копия, которую сохранит плеер,
    /// получит данные этого трека.
    pub(super) fn offline_hint(&self, id: &str, track: &Track) {
        if let Some(store) = &self.off.store {
            store.hint(id, track);
        }
    }

    /// Лайки, копии или подключение могли измениться.
    pub(super) fn offline_changed(&mut self) {
        self.off.dirty = true;
        self.off.metered = false;
    }

    /// Что хранить вместо трека.
    fn offline_target(&self, track: &Track) -> Target {
        match self.decide(track) {
            Decision::Play(Sound::Track(id)) => Target::Copy(id),
            Decision::Play(Sound::Url(url)) => Target::Url(url),
            Decision::Search => Target::Search,
            Decision::Play(Sound::File(_)) | Decision::Silent => Target::Skip,
        }
    }

    /// Задание на трек: под каким ключом и откуда брать звук.
    fn offline_job(&self, track: Track, reason: Reason) -> Option<Download> {
        let (id, search, url) = match self.offline_target(&track) {
            Target::Copy(id) => (id, false, None),
            Target::Url(url) => (offline::url_key(&track.id), false, Some(url)),
            Target::Search => (track.id.clone(), true, None),
            Target::Skip => return None,
        };
        Some(Download {
            track,
            id,
            search,
            reason,
            url,
            refresh: false,
        })
    }

    /// Списки для сверки: `None` — ещё не всё загружено (без данных FckCensor
    /// и копий недоступных треков скачали бы не то).
    fn offline_likes(&self) -> Option<Vec<Like>> {
        // Причину «лайк» снимаем только по списку сервиса этого сеанса.
        if self.net_off || self.off.from_snapshot {
            return None;
        }
        let Likes::Ready(tracks) = &self.likes else {
            return None;
        };
        if !self.replacements_ready() {
            return None;
        }
        let targets: Vec<Target> = tracks
            .iter()
            .map(|track| self.offline_target(track))
            .collect();
        // Время лайка — порядок; нет хоть одного — берём место в списке.
        let timed = tracks.iter().zip(&targets).all(|(track, target)| {
            *target == Target::Skip || self.off.liked_at.contains_key(&track.id)
        });
        let count = tracks.len();
        Some(
            tracks
                .iter()
                .zip(targets)
                .enumerate()
                .map(|(place, (track, target))| Like {
                    rank: match self.off.liked_at.get(&track.id) {
                        Some(at) if timed => *at,
                        _ => u64::try_from(count - place).unwrap_or(0),
                    },
                    track: track.clone(),
                    target,
                })
                .collect(),
        )
    }

    /// Известно ли, чем играются треки: без данных FckCensor и копий
    /// недоступных треков скачали бы не то.
    fn replacements_ready(&self) -> bool {
        let censor_ready = !self.plugins.fckcensor
            || matches!(
                self.censor.state,
                ListState::Ready(_) | ListState::Failed(_)
            );
        censor_ready && self.relinks.ready
    }

    /// Просьбы прошлого запуска возвращаются в очередь.
    fn offline_restore_wanted(&mut self) {
        if self.off.wanted.is_empty() || self.net_off || !self.replacements_ready() {
            return;
        }
        let mut dropped = Vec::new();
        for track in std::mem::take(&mut self.off.wanted) {
            let origin = track.id.clone();
            match self.offline_job(track, Reason::Single) {
                Some(job) => {
                    self.off.queue.push_manual(job);
                }
                None => dropped.push(origin),
            }
        }
        self.offline_unwant(dropped);
    }

    /// Окончательный отказ: просьбы забываются.
    fn offline_unwant(&mut self, origins: Vec<String>) {
        let Some(store) = self.off.store.clone() else {
            return;
        };
        if origins.is_empty() {
            return;
        }
        self.tasks.push(Task::perform(
            async move {
                let _ =
                    blocking(move || origins.iter().try_for_each(|origin| store.unwant(origin)))
                        .await;
            },
            |()| Message::Noop,
        ));
    }

    /// Снимок «Мне нравится» с диска.
    pub(super) fn offline_load_snapshot(&self) -> Task<Message> {
        let store = self.off.store.clone();
        Task::perform(
            async move {
                let store = store?;
                blocking(move || store.load_liked())
                    .await
                    .ok()
                    .flatten()
                    .map(Arc::new)
            },
            |tracks| msg(Msg::Snapshot(tracks)),
        )
    }

    /// Пишет снимок «Мне нравится», если список от сервиса изменился.
    fn offline_save_snapshot(&mut self, store: &Offline) -> Option<Task<Message>> {
        let off = &self.off;
        if !off.snapshot_dirty || off.snapshot_saving || off.from_snapshot || self.net_off {
            return None;
        }
        let tracks = self.liked_tracks()?;
        self.off.snapshot_dirty = false;
        self.off.snapshot_saving = true;
        let store = store.clone();
        Some(Task::perform(
            async move {
                // Не записалось — запишем после следующего изменения.
                let _ = blocking(move || store.save_liked(&tracks)).await;
            },
            |()| msg(Msg::SnapshotSaved),
        ))
    }

    /// Пока подключение лимитное и есть что качать — одна отложенная проверка.
    fn offline_metered_timer(&mut self) -> Option<Task<Message>> {
        let wanted = needs_recheck(
            self.off.metered,
            self.off.queue.has_waiting(),
            self.off.prefs().paused || self.net_off,
        );
        if !wanted {
            self.off.metered_timer = None;
            return None;
        }
        if self.off.metered_timer.is_some() {
            return None;
        }
        let (task, handle) = Task::perform(tokio::time::sleep(METERED_RECHECK), |()| {
            msg(Msg::MeteredRetry)
        })
        .abortable();
        self.off.metered_timer = Some(handle.abort_on_drop());
        Some(task)
    }

    /// Сверяет копии, если пора, и запускает ждущие загрузки.
    pub(super) fn offline_pump(&mut self) -> Task<Message> {
        let (Some(store), Some(prefs)) = (self.off.store.clone(), self.off.prefs) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        if self.off.dirty && !self.off.scanning {
            self.off.dirty = false;
            self.off.scanning = true;
            let store = store.clone();
            let likes = self.offline_likes();
            let partial = self.off.partial;
            let local = self.local_like_ids();
            tasks.push(Task::perform(
                async move {
                    blocking(move || scan(&store, prefs, likes.as_deref(), partial, local.as_ref()))
                        .await
                        .map_err(|err| err.to_string())
                },
                |result| msg(Msg::Scanned(result)),
            ));
        }
        self.offline_restore_wanted();
        tasks.extend(self.offline_save_snapshot(&store));
        tasks.extend(self.offline_start(&store));
        tasks.extend(self.offline_metered_timer());
        Task::batch(tasks)
    }

    /// Не больше двух сразу; пока плеер дозагружает трек, новые ждут.
    fn offline_start(&mut self, store: &Offline) -> Vec<Task<Message>> {
        let mut tasks = Vec::new();
        // Плюс пропал — ничего не качаем (правило 2).
        while self.can_download()
            && !self.off.prefs().paused
            && !self.off.metered
            && self.off.backoff.is_none()
            && !self.player.fetching
            && self.off.queue.has_waiting()
        {
            let Some(http) = self.http.clone() else {
                break;
            };
            let audio_http = match &self.off.audio_http {
                Some(client) => client.clone(),
                None => match net::audio_client() {
                    Ok(client) => {
                        self.off.audio_http = Some(client.clone());
                        client
                    }
                    Err(_) => break,
                },
            };
            let Some(job) = self.off.queue.start() else {
                break;
            };
            let manual = !job.refresh && !matches!(job.reason, Reason::Liked(_));
            // Играющий трек, уже открытый в плеере, берём из памяти. Плеер
            // узнаёт его по номеру, а звук по ссылке — по самой ссылке.
            let sound = job.url.clone().unwrap_or_else(|| job.id.clone());
            let playing = self.player.loaded
                && !job.search
                && self
                    .current()
                    .is_some_and(|track| match self.decide(track) {
                        Decision::Play(Sound::Track(id)) => job.url.is_none() && id == sound,
                        Decision::Play(Sound::Url(url)) => url == sound,
                        _ => false,
                    });
            let keep = match &self.engine {
                Ok(engine) if playing => {
                    store.hint(&sound, &job.track);
                    Some(engine.keep(sound, job.reason))
                }
                _ => None,
            };
            let origin = job.track.id.clone();
            let work = Run {
                store: store.clone(),
                http,
                audio_http,
                token: self.token.clone(),
                quality: self.off.prefs().quality.unwrap_or(self.quality),
                job,
                manual,
                block_metered: self.off.prefs().metered_block && metered::SUPPORTED,
            };
            let generation = self.off.generation;
            let id = origin.clone();
            let (task, handle) = Task::perform(run(work, keep), move |done| {
                msg(Msg::Done(generation, id.clone(), done))
            })
            .abortable();
            self.off.handles.insert(origin, handle.abort_on_drop());
            tasks.push(task);
        }
        tasks
    }

    /// «Удалить всё»: сначала отменяем загрузки, потом удаляем.
    pub fn offline_clear(&mut self) -> Task<Message> {
        let Some(store) = self.off.store.clone() else {
            return Task::none();
        };
        self.off.interrupt();
        self.off.queue.clear();
        self.off.have.clear();
        self.off.used = 0;
        self.off.count = 0;
        self.off.by_origin.clear();
        self.off.played_only.clear();
        self.off.wanted.clear();
        self.off.downloaded = Arc::default();
        self.downloaded_changed();
        self.off.metered_timer = None;
        self.off.error = None;
        self.off.backoff = None;
        Task::perform(
            async move {
                blocking(move || store.clear())
                    .await
                    .map_err(|err| err.to_string())
            },
            |result| msg(Msg::Removed(result)),
        )
    }

    pub(super) fn offline_update(&mut self, message: Msg) -> (Task<Message>, Option<Effect>) {
        match message {
            Msg::Download(track) => {
                self.menu = None;
                (Task::none(), self.offline_request(track))
            }
            Msg::Remove(track) => {
                self.menu = None;
                self.offline_remove(track)
            }
            Msg::Scanned(result) => {
                self.off.scanning = false;
                match result {
                    Ok(found) => (self.offline_scanned(found), None),
                    Err(text) => {
                        self.off.error = Some(text);
                        (Task::none(), None)
                    }
                }
            }
            Msg::LikeTimes(times, complete) => {
                self.off.partial = !complete;
                self.off.liked_at = times.as_ref().clone();
                self.offline_changed();
                (Task::none(), None)
            }
            Msg::Done(generation, origin, done) => {
                if generation != self.off.generation {
                    return (Task::none(), None);
                }
                self.off.handles.remove(&origin);
                self.offline_done(&origin, done)
            }
            Msg::Resume(number) => {
                if self.off.backoff == Some(number) {
                    self.off.backoff = None;
                }
                (Task::none(), None)
            }
            Msg::Described(tracks) => {
                let Some(store) = self.off.store.clone() else {
                    return (Task::none(), None);
                };
                let changes: Vec<Change> = tracks
                    .into_iter()
                    .map(|(key, track)| Change::Describe(key, Box::new(track)))
                    .collect();
                let task = Task::perform(
                    async move {
                        // Не записалось — спросим в следующий запуск.
                        let _ = blocking(move || store.update(&changes)).await;
                    },
                    |()| msg(Msg::Rescan),
                );
                (task, None)
            }
            Msg::Removed(result) => {
                self.offline_changed();
                // «Удалить всё» убрало и снимок: он вернётся при следующей сверке.
                self.off.liked_changed();
                let effect = result.err().map(|text| Effect::Toast(sentence(&text)));
                (Task::none(), effect)
            }
            Msg::MeteredRetry => {
                self.off.metered_timer = None;
                self.off.metered = false;
                (Task::none(), None)
            }
            Msg::Snapshot(tracks) => {
                self.show_snapshot(tracks);
                (Task::none(), None)
            }
            Msg::Rescan => {
                self.offline_changed();
                (Task::none(), None)
            }
            Msg::SnapshotSaved => {
                self.off.snapshot_saving = false;
                (Task::none(), None)
            }
        }
    }

    /// «Скачать»: в начало дела, перед лайками.
    fn offline_request(&mut self, track: Track) -> Option<Effect> {
        if !self.can_offline() {
            return None;
        }
        let title = self.shown(&track).display_title();
        let own_file = matches!(self.decide(&track), Decision::Play(Sound::File(_)));
        let Some(job) = self.offline_job(track, Reason::Single) else {
            let why = if own_file {
                "он играет из вашего файла, а тот уже на этом устройстве"
            } else {
                "трек недоступен"
            };
            return Some(Effect::Toast(format!("«{title}» нельзя скачать: {why}")));
        };
        let wanted = Some(job.track.clone());
        if !self.off.queue.push_manual(job) {
            return None;
        }
        self.off.error = None;
        self.off.metered = false;
        self.off.metered_told = false;
        self.off.backoff = None;
        // Просьба переживает перезапуск, даже пока ждёт своей очереди.
        if let (Some(store), Some(track)) = (self.off.store.clone(), wanted) {
            self.tasks.push(Task::perform(
                async move {
                    let _ = blocking(move || store.want(&track)).await;
                },
                |()| Message::Noop,
            ));
        }
        Some(Effect::Toast(if self.off.prefs().paused {
            format!("«{title}» в очереди: загрузки приостановлены")
        } else {
            format!("Скачивается «{title}»")
        }))
    }

    fn offline_remove(&mut self, track: Track) -> (Task<Message>, Option<Effect>) {
        let Some(store) = self.off.store.clone() else {
            return (Task::none(), None);
        };
        let origin = track.id.clone();
        if let Some(handle) = self.off.handles.remove(&origin) {
            handle.abort();
        }
        self.off.queue.remove(&origin);
        self.off.wanted.retain(|wanted| wanted.id != origin);
        self.off.have.remove(&origin);
        if let Target::Copy(id) = self.offline_target(&track) {
            self.off.have.remove(&id);
        }
        self.off.have.remove(&offline::url_key(&origin));
        let title = self.shown(&track).display_title();
        let task = Task::perform(
            async move {
                blocking(move || store.refuse(&origin))
                    .await
                    .map_err(|err| err.to_string())
            },
            |result| msg(Msg::Removed(result)),
        );
        let toast = Effect::Toast(format!("«{title}» удалён из скачанного"));
        (task, Some(toast))
    }

    fn offline_scanned(&mut self, found: Scanned) -> Task<Message> {
        self.off.have = found.have;
        self.off.by_origin = found.by_origin;
        self.off.played_only = found.played_only;
        if !self.off.wanted_seen {
            self.off.wanted_seen = true;
            self.off.wanted = found.wanted;
        }
        self.off.used = found.used;
        self.off.count = found.count;
        if self.off.downloaded.as_ref() != &found.downloaded {
            self.off.downloaded = Arc::new(found.downloaded);
            self.downloaded_changed();
        } else {
            // Названия те же, а что отмечено скачанным, могло измениться.
            self.refresh_only_downloaded();
        }
        if let Some(mut downloads) = found.downloads {
            // Устаревшая сверка: следом придёт свежая.
            if !self.off.dirty {
                // Копии по ссылке, чья ссылка в списке сменилась.
                if !self.net_off && self.replacements_ready() {
                    let queued = downloads.iter().map(|job| job.track.id.clone()).collect();
                    let url = |track: &Track| match self.decide(track) {
                        Decision::Play(Sound::Url(url)) => Some(url),
                        _ => None,
                    };
                    downloads.extend(sync::stale(&found.index, url, &queued));
                }
                self.off.queue.set_auto(downloads);
            }
        }
        // Без сети не спрашиваем: спросим, когда она вернётся.
        if found.undescribed.is_empty() || self.off.described || self.net_off {
            return Task::none();
        }
        let Some(http) = self.http.clone() else {
            return Task::none();
        };
        self.off.described = true;
        let (token, keys) = (self.token.clone(), found.undescribed);
        // Номера треков из списка FckCensor Яндексу не шлём.
        let listed: Vec<(String, Track)> = keys
            .iter()
            .filter(|key| own_track(offline::key_track(key)))
            .filter_map(|key| {
                let track = self.censor_list()?.listed_track(offline::key_track(key))?;
                Some((key.clone(), track))
            })
            .collect();
        let keys: Vec<String> = keys
            .into_iter()
            .filter(|key| !own_track(offline::key_track(key)))
            .collect();
        Task::perform(
            async move {
                let ids: Vec<String> = keys
                    .iter()
                    .map(|key| offline::key_track(key).to_owned())
                    .collect();
                let tracks = if ids.is_empty() {
                    Vec::new()
                } else {
                    api::fetch_tracks(&http, &token.access_token, &ids, |_| {})
                        .await
                        .unwrap_or_default()
                };
                let mut described = listed;
                for key in keys {
                    let id = offline::key_track(&key);
                    if let Some(track) = tracks
                        .iter()
                        .find(|track| track.id == id && track.title.is_some())
                    {
                        described.push((key.clone(), track.clone()));
                    }
                }
                described
            },
            |tracks| msg(Msg::Described(tracks)),
        )
    }

    fn offline_done(&mut self, origin: &str, done: Done) -> (Task<Message>, Option<Effect>) {
        let Some((job, manual)) = self.off.queue.finish(origin) else {
            return (Task::none(), None);
        };
        let title = self.shown(&job.track).display_title();
        // Окончательный отказ: просьбу больше не повторяем.
        if manual && matches!(done, Done::Bad | Done::Full | Done::OverCount) {
            self.offline_unwant(vec![origin.to_owned()]);
        }
        let mut task = Task::none();
        let mut effect = None;
        match done {
            Done::Saved(id) => {
                self.off.queue.succeeded();
                self.off.error = None;
                self.off.by_origin.insert(origin.to_owned(), id.clone());
                if manual {
                    self.off.played_only.remove(&id);
                    self.off.played_only.remove(origin);
                }
                self.off.have.insert(id);
                self.off.have.insert(origin.to_owned());
                // Обновить «Занято N из M».
                self.off.dirty = true;
                if manual {
                    effect = Some(Effect::Toast(format!("«{title}» скачан")));
                }
            }
            Done::Metered => {
                self.off.queue.put_back(job, manual);
                self.off.metered = true;
                if manual && !self.off.metered_told {
                    self.off.metered_told = true;
                    effect = Some(Effect::Toast(METERED_TOAST.to_owned()));
                }
            }
            Done::Full => {
                self.off.queue.give_up(origin);
                let text = OfflineError::Limit.to_string();
                if manual {
                    effect = Some(Effect::Toast(sentence(&text)));
                } else if let (Some(store), Reason::Liked(rank)) =
                    (self.off.store.clone(), job.reason)
                {
                    // Лайки идут от новых к старым: остальные тем более не
                    // поместятся.
                    self.off.queue.clear_auto();
                    task = Task::perform(
                        async move {
                            let _ = blocking(move || store.note_full(rank)).await;
                        },
                        |()| Message::Noop,
                    );
                }
                self.off.error = Some(text);
            }
            Done::OverCount => self.off.queue.give_up(origin),
            Done::Cancelled => {}
            Done::Bad => {
                if let Some(store) = self.off.store.clone() {
                    let origin = origin.to_owned();
                    task = Task::perform(
                        async move {
                            let _ = blocking(move || store.mark_bad(&origin)).await;
                        },
                        |()| Message::Noop,
                    );
                }
                if manual {
                    effect = Some(Effect::Toast(format!(
                        "«{title}» не скачать: трек недоступен"
                    )));
                }
            }
            Done::Disk(text) => {
                self.off.queue.clear_auto();
                if manual {
                    effect = Some(Effect::Toast(sentence(&text)));
                }
                self.off.error = Some(text);
            }
            Done::Unauthorized => {
                self.off.interrupt();
                self.off.queue.clear();
                effect = Some(Effect::Relogin);
            }
            Done::NoNetwork(text) => {
                self.off.queue.requeue(job, manual);
                self.off.error = Some(text);
                if let Some(pause) = self.off.queue.failed(false) {
                    task = self.offline_backoff(pause);
                }
            }
            Done::Failed { limited, text } => {
                if !self.off.queue.retry(job, manual) && manual {
                    // Попытки кончились — просьбу больше не повторяем.
                    self.offline_unwant(vec![origin.to_owned()]);
                    effect = Some(Effect::Toast(sentence(&format!(
                        "Не удалось скачать «{title}»: {text}"
                    ))));
                }
                self.off.error = Some(text);
                if let Some(pause) = self.off.queue.failed(limited) {
                    task = self.offline_backoff(pause);
                }
            }
        }
        (task, effect)
    }

    fn offline_backoff(&mut self, pause: Duration) -> Task<Message> {
        self.off.backoffs = self.off.backoffs.wrapping_add(1);
        let number = self.off.backoffs;
        self.off.backoff = Some(number);
        Task::perform(tokio::time::sleep(pause), move |()| {
            msg(Msg::Resume(number))
        })
    }

    /// Номера сердец треков из списка FckCensor; `None` — ещё не прочитаны.
    fn local_like_ids(&self) -> Option<HashSet<String>> {
        let uid = self.status.account().uid;
        self.local_likes.as_ref().map(|likes| likes.ids(uid))
    }

    /// Ход загрузки одной строкой.
    pub(super) fn offline_status(&self) -> String {
        let (running, waiting) = self.off.queue.counts();
        let mut text = if running + waiting == 0 {
            "Загрузок нет".to_owned()
        } else if self.off.prefs().paused {
            format!("Приостановлено, в очереди: {}", running + waiting)
        } else if self.off.metered {
            format!("Ждём обычного подключения, в очереди: {waiting}")
        } else if self.off.backoff.is_some() {
            format!("Пауза после ошибок, повторим позже. В очереди: {waiting}")
        } else {
            format!("Скачивается: {running}, в очереди: {waiting}")
        };
        if let Some(error) = &self.off.error {
            text.push_str(". ");
            text.push_str(&sentence(error));
        }
        text
    }

    /// Раздел «Настройки → Офлайн».
    pub(in crate::ui) fn offline_entries(&self, prefs: Prefs) -> Vec<Entry<'_>> {
        let set = |prefs: Prefs| Some(App::SetOffline(prefs));
        let row = |title: &'static str,
                   hint: String,
                   keywords: &'static str,
                   control: Element<'static, App>| {
            Entry::new(
                title,
                hint.clone(),
                keywords,
                setting_row(title, hint, control),
            )
        };
        let liked_counts = Prefs::LIKED_COUNTS.map(|count| {
            let title = match count {
                Some(100) => "100",
                Some(300) => "300",
                Some(500) => "500",
                Some(_) => "1000",
                None => "Все",
            };
            (count, title)
        });
        let played_counts = Prefs::PLAYED_COUNTS.map(|count| {
            let title = match count {
                50 => "50",
                100 => "100",
                _ => "300",
            };
            (count, title)
        });
        let spaces = Prefs::SPACES_GB.map(|space| {
            let title = match space {
                1 => "1 ГБ",
                5 => "5 ГБ",
                10 => "10 ГБ",
                20 => "20 ГБ",
                _ => "50 ГБ",
            };
            (space, title)
        });
        let qualities = [
            (None, "Как в плеере"),
            (Some(AudioQuality::Lossless), "Превосходное"),
            (Some(AudioQuality::Normal), "Оптимальное"),
            (Some(AudioQuality::Low), "Экономичное"),
        ];
        let mut entries = vec![
            row(
                "Скачивать «Мне нравится»",
                "Треки с сердцем скачиваются сами, новые первыми".to_owned(),
                "офлайн скачать лайки без интернета автоматически",
                switch(prefs.liked, move |liked| {
                    App::SetOffline(Prefs { liked, ..prefs })
                }),
            ),
            row(
                "Сохранять прослушанное",
                "Трек, доигранный до конца, остаётся на устройстве".to_owned(),
                "офлайн история недавно сыгранное",
                switch(prefs.played, move |played| {
                    App::SetOffline(Prefs { played, ..prefs })
                }),
            ),
            row(
                "Сколько лайков хранить",
                "Последние отмеченные".to_owned(),
                "офлайн лимит число мне нравится",
                segments(liked_counts, prefs.liked_count, move |liked_count| {
                    set(Prefs {
                        liked_count,
                        ..prefs
                    })
                }),
            ),
            row(
                "Сколько прослушанных хранить",
                "Последние сыгранные без сердца".to_owned(),
                "офлайн лимит число история",
                segments(played_counts, prefs.played_count, move |played_count| {
                    set(Prefs {
                        played_count,
                        ..prefs
                    })
                }),
            ),
            row(
                "Место для офлайна",
                "Лишнее удаляется само: сначала давно не игравшее. Скачанное вручную остаётся"
                    .to_owned(),
                "офлайн лимит гигабайты диск память",
                segments(spaces, prefs.space_gb, move |space_gb| {
                    set(Prefs { space_gb, ..prefs })
                }),
            ),
            row(
                "Качество скачанного",
                "Действует на новые загрузки".to_owned(),
                "офлайн качество lossless flac mp3",
                segments(qualities, prefs.quality, move |quality| {
                    set(Prefs { quality, ..prefs })
                }),
            ),
        ];
        if metered::SUPPORTED {
            entries.push(row(
                "Не скачивать через лимитное подключение",
                "Загрузки ждут обычного подключения".to_owned(),
                "офлайн wifi вай-фай мобильный интернет трафик",
                switch(prefs.metered_block, move |metered_block| {
                    App::SetOffline(Prefs {
                        metered_block,
                        ..prefs
                    })
                }),
            ));
        }
        let occupied = format!(
            "Занято {} из {} ГБ, треков {}",
            size_text(self.off.used),
            prefs.space_gb,
            self.off.count
        );
        entries.push(Entry::new(
            "Занято",
            occupied.clone(),
            "офлайн место размер удалить всё очистить",
            setting_row(
                "Занято",
                occupied,
                widgets::action(
                    Kind::OnCard,
                    None,
                    "Удалить всё",
                    self.off
                        .store
                        .is_some()
                        .then_some(App::OpenDialog(crate::ui::Dialog::ConfirmOfflineClear)),
                ),
            ),
        ));
        let status = self.offline_status();
        entries.push(Entry::new(
            "Загрузка",
            status.clone(),
            "офлайн ход приостановить продолжить пауза",
            setting_row(
                "Загрузка",
                status,
                widgets::action(
                    Kind::OnCard,
                    None,
                    if prefs.paused {
                        "Продолжить"
                    } else {
                        "Приостановить"
                    },
                    set(Prefs {
                        paused: !prefs.paused,
                        ..prefs
                    }),
                ),
            ),
        ));
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size_text(0), "0 МБ");
        assert_eq!(size_text(340 << 20), "340 МБ");
        assert_eq!(size_text(1536 << 20), "1,5 ГБ");
    }

    #[test]
    fn metered_connection_is_rechecked_only_while_something_waits() {
        assert!(needs_recheck(true, true, false));
        for (metered, waiting, paused) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            assert!(!needs_recheck(metered, waiting, paused));
        }
    }

    #[test]
    fn hearts_kept_on_the_device_are_not_taken_for_removed_likes() {
        let local: HashSet<String> = ["600000001000001".to_owned()].into();
        assert!(keeps_local_like("600000001000001", Some(&local)));
        assert!(!keeps_local_like("600000001000002", Some(&local)));
        // Сердца ещё не прочитаны: свои треки не трогаем.
        assert!(keeps_local_like("600000001000002", None));
        assert!(!keeps_local_like("5", None));
    }

    #[test]
    fn without_network_any_copy_of_the_track_plays() {
        let have: HashSet<String> = ["1", "9", "2"].map(str::to_owned).into();
        let by_origin: HashMap<String, String> = [("1".to_owned(), "9".to_owned())].into();
        let copy = |origin: &str, wanted| copy_for(&have, &by_origin, origin, wanted);
        // Тот же номер, что с сетью.
        assert_eq!(copy("2", Some("2")).as_deref(), Some("2"));
        // Замена не скачана — играет копия под другим номером.
        assert_eq!(copy("1", Some("5")).as_deref(), Some("9"));
        assert_eq!(copy("1", None).as_deref(), Some("9"));
        assert_eq!(copy("3", Some("3")), None);
    }

    #[test]
    fn errors_become_outcomes() {
        assert!(matches!(
            Done::from(OfflineError::Download(DownloadError::Net("x".to_owned()))),
            Done::NoNetwork(_)
        ));
        assert_eq!(Done::from(OfflineError::Limit), Done::Full);
        assert_eq!(
            Done::from(OfflineError::Download(DownloadError::Unavailable)),
            Done::Bad
        );
        assert_eq!(
            Done::from(OfflineError::Download(DownloadError::Unauthorized)),
            Done::Unauthorized
        );
        assert!(matches!(
            Done::from(OfflineError::Download(DownloadError::Limited)),
            Done::Failed { limited: true, .. }
        ));
        assert!(matches!(Done::from(OfflineError::DiskFull), Done::Disk(_)));
    }
}
