//! Воспроизведение: трек целиком в памяти (из сети или из офлайн-копии),
//! декодирование (symphonia) и вывод звука (rodio). На диск звук попадает
//! только через [`crate::offline`].
//! Плеер создаётся только с пропуском [`PlaybackPermit`], то есть после
//! успешной проверки подписки.
//!
//! Окно шлёт [`Command`] и получает [`Event`]. Внутри поток управления
//! (сеанс трека), поток звукового устройства, задача загрузки на своём
//! рантайме tokio и поток декодера на каждый трек. Окно ничего не ждёт.
//!
//! Звуковое устройство сеанс не держит: наушники сменили или отключили —
//! устройство открывается заново само, а трек не останавливается и ошибок не
//! показывает. Пока устройства нет, трек «ждёт» (`buffering`), позиция стоит;
//! появилось — звук идёт с того же места.

/// Отладка: строка трассировки потока в stderr, когда задано
/// `PLASTINKA_TRACE_STREAM=1` (только отладочная сборка). Время в строке —
/// от начала трека. Ни токена, ни ссылок в трассировке нет.
macro_rules! trace {
    ($buffer:expr, $($arg:tt)*) => {
        #[cfg(debug_assertions)]
        {
            if $buffer.tracing() {
                $buffer.trace(format_args!($($arg)*));
            }
        }
    };
}

mod buffer;
mod copy;
mod decode;
mod device;
mod download;
pub mod eq;
#[cfg(debug_assertions)]
mod fake;
mod local;
#[cfg(test)]
mod measure;
#[cfg(test)]
mod memory_tests;
mod output;

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc as async_mpsc, oneshot};

use crate::api::{self, AudioQuality, Codec, OfflinePermit, PlaybackPermit, StreamInfo};
use crate::net;
use crate::offline::{self, Offline, OfflineError, Reason};
use crate::storage::token::StoredToken;
pub use buffer::MAX_LEN;
use buffer::{Failure, LinkFailure, StreamBuffer};
pub use copy::Kept;
use device::{Devices, Ready};
use eq::{EqControl, EqSettings};
use output::{Outlet, Shared, Volume};
pub use output::{TAP_LEN, Tap};

/// Как часто поток управления сообщает позицию.
const TICK: Duration = Duration::from_millis(200);

/// Откуда звук: поток трека Яндекса, файл, который выбрал сам пользователь
/// (замена в плагине FckCensor), или прямая ссылка из хранилищ списка
/// FckCensor (только https, тот же источник, что и сам список).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sound {
    Track(String),
    File(PathBuf),
    Url(String),
}

/// Байты поддельного потока: тишина в MP3 или FLAC. Для проверки скачивания
/// без сети (хук `PLASTINKA_TEST_STREAM`). Только в отладочной сборке.
#[cfg(debug_assertions)]
pub(crate) fn fake_audio(flac: bool, seconds: usize) -> Vec<u8> {
    if flac {
        fake::silent_flac(seconds)
    } else {
        fake::silent_mp3(seconds)
    }
}

/// Команды окна.
#[derive(Debug, Clone)]
pub enum Command {
    /// Играть с позиции `start`. `id` окно выбирает само и узнаёт по нему
    /// свои события.
    Play {
        id: u64,
        sound: Sound,
        start: Duration,
        /// Множитель нормализации громкости трека (1 — без поправки).
        norm: f32,
    },
    Pause,
    Resume,
    Seek(Duration),
    /// Громкость 0…1, уже с учётом «без звука».
    Volume(f32),
    /// Качество звука: действует со следующего запроса потока (следующий
    /// трек), текущий доигрывает как начат.
    Quality(AudioQuality),
    /// Множитель нормализации громкости текущего трека (1 — без поправки):
    /// применяется сразу, без перезапуска.
    Norm(f32),
    /// Параметры эквалайзера: действуют сразу и на следующие треки.
    Equalizer(EqSettings),
    Stop,
}

/// События для окна.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Позиция трека. `buffering` — звук ждёт сеть. `stream` — кодек и
    /// битрейт, когда ссылка уже получена. `seeks` — сколько перемоток этого трека
    /// плеер уже получил: по нему окно отбрасывает позицию до перемотки.
    Progress {
        id: u64,
        position: Duration,
        buffering: bool,
        stream: Option<StreamInfo>,
        seeks: u64,
    },
    /// Текущий трек целиком в памяти: сеть свободна для других загрузок.
    Loaded {
        id: u64,
    },
    /// Трек доигран до конца.
    Ended {
        id: u64,
    },
    Failed {
        id: u64,
        error: PlayError,
    },
}

/// Почему трек не играет. Тексты — для окна.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlayError {
    #[error("трек недоступен для прослушивания")]
    Unavailable,
    #[error("нет сети, а трек не скачан")]
    NotDownloaded,
    #[error("сервис музыки не принял токен")]
    Unauthorized,
    #[error("{0}")]
    Offline(String),
    #[error("загрузка прервалась: {0}")]
    Network(String),
    #[error("не удалось получить ссылку на трек: {0}")]
    Link(String),
    #[error("{0}")]
    Storage(String),
    #[error("{0}")]
    Format(String),
    #[error("трек слишком большой для воспроизведения")]
    TooLarge,
    #[error("плеер не запустился: {0}")]
    Internal(String),
}

impl PlayError {
    /// Беда с самим треком: следующий, скорее всего, сыграет.
    pub fn track_specific(&self) -> bool {
        matches!(
            self,
            Self::Unavailable
                | Self::NotDownloaded
                | Self::Storage(_)
                | Self::Format(_)
                | Self::TooLarge
        )
    }
}

impl From<Failure> for PlayError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Network(reason) => Self::Network(reason),
            Failure::NoCopy => Self::NotDownloaded,
            Failure::Link(reason) => Self::Link(reason),
            Failure::Storage(reason) => Self::Storage(reason),
            Failure::TooLarge => Self::TooLarge,
            Failure::NoLink(failure) => failure.into(),
        }
    }
}

impl From<LinkFailure> for PlayError {
    fn from(failure: LinkFailure) -> Self {
        match failure {
            LinkFailure::Unavailable => Self::Unavailable,
            LinkFailure::Unauthorized => Self::Unauthorized,
            LinkFailure::Offline(reason) => Self::Offline(reason),
            LinkFailure::Other(reason) => Self::Link(reason),
        }
    }
}

/// Плеер окна. При удалении останавливает звук.
pub struct Player {
    commands: mpsc::Sender<Message>,
    events: Events,
    tap: Arc<Tap>,
}

enum Message {
    Command(Command),
    /// Поток устройства ответил на попытку открыть устройство.
    DeviceReady(Ready),
    /// Офлайн-копии аккаунта: из них играют треки.
    Offline(Offline),
    KeepPlayed(bool),
    /// Можно ли запрашивать поток.
    Streaming(bool),
    Keep {
        track: String,
        reason: Reason,
        reply: oneshot::Sender<Result<Kept, OfflineError>>,
    },
    Shutdown,
}

/// Поток событий для `iced::Subscription::run_with`. Сравнивается по номеру
/// плеера: приёмник забирается один раз.
#[derive(Clone)]
pub struct Events {
    id: u64,
    receiver: Arc<Mutex<Option<async_mpsc::UnboundedReceiver<Event>>>>,
}

impl Hash for Events {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl Events {
    /// Поток событий. Второй вызов даёт пустой поток.
    pub fn stream(&self) -> impl iced::futures::Stream<Item = Event> + use<> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        iced::futures::stream::unfold(receiver, |receiver| async move {
            let mut receiver = receiver?;
            let event = receiver.recv().await?;
            Some((event, Some(receiver)))
        })
    }
}

impl Player {
    /// Запускает плеер. Звуковое устройство открывается при первом треке.
    /// `http` — клиент для запросов к API музыки (ссылки на треки).
    pub fn new(
        _permit: &PlaybackPermit,
        http: reqwest::Client,
        token: Arc<StoredToken>,
    ) -> Result<Self, PlayError> {
        Self::start(true, http, token)
    }

    /// Плеер без сети: играет только офлайн-копии и ничего не запрашивает, пока
    /// не получит [`Player::allow_stream`].
    pub fn new_offline(
        _permit: &OfflinePermit,
        http: reqwest::Client,
        token: Arc<StoredToken>,
    ) -> Result<Self, PlayError> {
        Self::start(false, http, token)
    }

    /// Сеть пропала: со следующего трека играют только копии.
    pub fn copies_only(&self) {
        let _ = self.commands.send(Message::Streaming(false));
    }

    /// Плюс подтверждён по сети: поток снова доступен.
    pub fn allow_stream(&self, _permit: &PlaybackPermit) {
        let _ = self.commands.send(Message::Streaming(true));
    }

    fn start(
        streaming: bool,
        http: reqwest::Client,
        token: Arc<StoredToken>,
    ) -> Result<Self, PlayError> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let audio_http = net::audio_client().map_err(|err| PlayError::Internal(err.to_string()))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("plastinka-net")
            .enable_all()
            .build()
            .map_err(|err| PlayError::Internal(err.to_string()))?;
        let (commands, inbox) = mpsc::channel();
        let wake = commands.clone();
        let devices = Devices::new(
            move |ready| {
                let _ = wake.send(Message::DeviceReady(ready));
            },
            Instant::now(),
        )
        .map_err(|err| PlayError::Internal(err.to_string()))?;
        let (events_tx, events_rx) = async_mpsc::unbounded_channel();
        let tap = Arc::new(Tap::default());
        let control = Control {
            runtime,
            api_http: http,
            audio_http,
            token,
            events: events_tx,
            devices,
            volume: Arc::new(Volume::default()),
            eq: Arc::new(EqControl::default()),
            tap: tap.clone(),
            quality: AudioQuality::default(),
            offline: None,
            keep_played: false,
            streaming,
            session: None,
            last_progress: None,
        };
        std::thread::Builder::new()
            .name("plastinka-player".to_owned())
            .spawn(move || control.run(&inbox))
            .map_err(|err| PlayError::Internal(err.to_string()))?;
        Ok(Self {
            commands,
            events: Events {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                receiver: Arc::new(Mutex::new(Some(events_rx))),
            },
            tap,
        })
    }

    /// Отправляет команду. Поток плеера завершился — команда пропадает,
    /// окно узнает об этом по отсутствию событий.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(Message::Command(command));
    }

    /// Офлайн-копии: треки Яндекса сначала ищутся в них. Действует со
    /// следующего трека.
    pub fn set_offline(&self, offline: Offline) {
        let _ = self.commands.send(Message::Offline(offline));
    }

    /// Сохранять ли копию каждого трека, доигранного до конца.
    pub fn set_keep_played(&self, keep: bool) {
        let _ = self.commands.send(Message::KeepPlayed(keep));
    }

    /// Сохранить копию играющего трека из памяти, без нового трафика.
    /// [`Kept::NotReady`] — это не он, он ещё не скачан целиком или офлайна
    /// нет: тогда трек качают [`crate::offline::save`]. Ответ придёт после
    /// записи; канал закрылся — плеер остановлен.
    pub fn keep(
        &self,
        track: String,
        reason: Reason,
    ) -> oneshot::Receiver<Result<Kept, OfflineError>> {
        let (reply, answer) = oneshot::channel();
        let _ = self.commands.send(Message::Keep {
            track,
            reason,
            reply,
        });
        answer
    }

    pub fn events(&self) -> Events {
        self.events.clone()
    }

    /// Отвод звука для визуализатора (только память).
    pub fn tap(&self) -> Arc<Tap> {
        self.tap.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.commands.send(Message::Shutdown);
    }
}

/// Трек, который играет сейчас.
struct Session {
    id: u64,
    seeks: u64,
    sound: Sound,
    norm: f32,
    /// Поток запрошен запасным путём (MP3 через `download-info`).
    mp3_only: bool,
    /// [`Event::Loaded`] уже отправлено.
    loaded: bool,
    /// Играет офлайн-копия (ставит задача загрузки).
    from_copy: Arc<AtomicBool>,
    shared: Arc<Shared>,
    /// Связь сеанса со звуковым устройством.
    outlet: Arc<Outlet>,
    download: tokio::task::JoinHandle<()>,
}

/// Нужно ли молча перезапустить трек запасным путём: поток Яндекса не
/// открылся или не декодируется, а получен он был не как MP3 и не запасным
/// путём. Повтор один: у запасного пути `mp3_only` уже `true`.
fn should_fall_back(
    error: &PlayError,
    mp3_only: bool,
    sound: &Sound,
    stream: Option<StreamInfo>,
) -> bool {
    matches!(error, PlayError::Format(_))
        && !mp3_only
        && matches!(sound, Sound::Track(_))
        && stream.is_some_and(|stream| stream.codec != Codec::Mp3)
}

impl Session {
    fn stop(self) {
        self.shared.stop();
        self.download.abort();
        // Поток декодера сам заметит остановку и выйдет.
    }
}

struct Control {
    runtime: tokio::runtime::Runtime,
    api_http: reqwest::Client,
    audio_http: reqwest::Client,
    token: Arc<StoredToken>,
    events: async_mpsc::UnboundedSender<Event>,
    devices: Devices,
    volume: Arc<Volume>,
    eq: Arc<EqControl>,
    tap: Arc<Tap>,
    quality: AudioQuality,
    offline: Option<Offline>,
    keep_played: bool,
    /// `false` — играют только копии (нет сети).
    streaming: bool,
    session: Option<Session>,
    last_progress: Option<Event>,
}

impl Control {
    fn run(mut self, inbox: &mpsc::Receiver<Message>) {
        loop {
            match inbox.recv_timeout(TICK) {
                Ok(Message::Command(command)) => self.handle(command),
                Ok(Message::DeviceReady(ready)) => self.device_ready(ready),
                Ok(Message::Offline(offline)) => self.offline = Some(offline),
                Ok(Message::KeepPlayed(keep)) => self.keep_played = keep,
                Ok(Message::Streaming(on)) => self.streaming = on,
                Ok(Message::Keep {
                    track,
                    reason,
                    reply,
                }) => self.keep(track, reason, reply),
                Ok(Message::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.poll();
        }
        if let Some(session) = self.session.take() {
            session.stop();
        }
        // Рантайм не ждёт задачи загрузки: они уже отменены.
        self.runtime.shutdown_background();
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Play {
                id,
                sound,
                start,
                norm,
            } => self.play(id, sound, start, norm, false, false, 0, false),
            Command::Pause => self.with_session(|shared| shared.set_paused(true)),
            Command::Resume => self.with_session(|shared| shared.set_paused(false)),
            Command::Seek(to) => {
                if let Some(session) = &mut self.session {
                    session.seeks = session.seeks.wrapping_add(1);
                    session.shared.request_seek(to);
                }
            }
            Command::Volume(volume) => self.volume.set(volume),
            Command::Quality(quality) => self.set_quality(quality),
            Command::Norm(norm) => self.with_session(|shared| shared.set_norm(norm)),
            Command::Equalizer(settings) => self.eq.set(settings),
            Command::Stop => {
                if let Some(session) = self.session.take() {
                    session.stop();
                }
                self.mark_playing(None);
            }
        }
    }

    /// Сообщает офлайну играющий трек: его не вытесняют.
    fn mark_playing(&self, sound: Option<&Sound>) {
        if let Some(offline) = &self.offline {
            match sound {
                Some(Sound::Track(id)) => offline.set_playing(Some(id)),
                // Ключ копии по ссылке ищется в индексе: не в этом потоке.
                Some(Sound::Url(url)) => {
                    let (offline, url) = (offline.clone(), url.clone());
                    self.runtime.spawn_blocking(move || {
                        let key = offline.find_url(&url).ok().flatten();
                        offline.set_playing(key.as_deref());
                    });
                }
                _ => offline.set_playing(None),
            }
        }
    }

    fn with_session(&self, action: impl FnOnce(&Shared)) {
        if let Some(session) = &self.session {
            action(&session.shared);
        }
    }

    /// Устройство вывода подготовлено потоком устройства: сеанс играет в
    /// него с того же места.
    fn device_ready(&mut self, ready: Ready) {
        if let Some(mixer) = self.devices.on_ready(ready)
            && let Some(session) = &self.session
        {
            session.outlet.connect(mixer);
        }
    }

    /// Следит за устройством: потерянное отключает от сеанса, пока оно нужно
    /// сеансу, просит открыть заново (первая попытка сразу, дальше по
    /// расписанию). Трек при этом не останавливается.
    fn pump_device(&mut self) {
        let wanted = self.session.is_some();
        if self.devices.update(wanted, Instant::now())
            && let Some(session) = &self.session
        {
            session.outlet.disconnect();
        }
    }

    /// Новое качество. Если сейчас играет поток Яндекса, трек перезапускается
    /// с той же позиции (пауза сохраняется); свой файл не трогаем.
    fn set_quality(&mut self, quality: AudioQuality) {
        if quality == self.quality {
            return;
        }
        self.quality = quality;
        let Some(session) = self.session.take() else {
            return;
        };
        // У копии качество своё: перезапускать нечего.
        if !matches!(session.sound, Sound::Track(_)) || session.from_copy.load(Ordering::SeqCst) {
            self.session = Some(session);
            return;
        }
        let (id, seeks, sound, norm) = (
            session.id,
            session.seeks,
            session.sound.clone(),
            session.norm,
        );
        let (position, paused) = (session.shared.position(), session.shared.is_paused());
        session.stop();
        self.play(id, sound, position, norm, false, paused, seeks, false);
    }

    /// Запускает трек. `mp3_only` — запасной путь (MP3 через `download-info`);
    /// `paused` и `seeks` переносятся при перезапуске; `skip_copy` — копия
    /// оказалась битой, берём поток.
    #[allow(clippy::too_many_arguments)]
    fn play(
        &mut self,
        id: u64,
        sound: Sound,
        start: Duration,
        norm: f32,
        mp3_only: bool,
        paused: bool,
        seeks: u64,
        skip_copy: bool,
    ) {
        if let Some(session) = self.session.take() {
            session.stop();
        }
        self.last_progress = None;
        let shared = Shared::new(
            StreamBuffer::new(),
            self.volume.clone(),
            self.tap.clone(),
            self.eq.clone(),
            start,
        );
        shared.set_norm(norm);
        shared.set_paused(paused);
        trace!(
            shared.buffer,
            "старт трека с {start:?}, качество {:?}, только MP3 = {mp3_only}", self.quality
        );

        self.mark_playing(Some(&sound));
        let from_copy = Arc::new(AtomicBool::new(false));
        // Без сети играют только копии: прямая ссылка и свой файл — нет.
        if !self.streaming && !matches!(sound, Sound::Track(_)) {
            self.mark_playing(None);
            return self.emit(Event::Failed {
                id,
                error: PlayError::NotDownloaded,
            });
        }
        let (download, extension) = match &sound {
            Sound::Track(track_id) => {
                let offline = self.offline.clone().filter(|_| !skip_copy);
                let task = self.track(&shared, track_id.clone(), mp3_only, offline, &from_copy);
                (task, None)
            }
            Sound::Url(url) => {
                let offline = self.offline.clone().filter(|_| !skip_copy);
                let task = self.direct(&shared, url.clone(), offline, &from_copy);
                (task, None)
            }
            Sound::File(path) => {
                let path = path.clone();
                let extension = path
                    .extension()
                    .map(|extension| extension.to_string_lossy().to_lowercase());
                let buffer = shared.buffer.clone();
                let read = self
                    .runtime
                    .spawn_blocking(move || local::run(&buffer, &path));
                (read, extension)
            }
        };

        // Устройство есть и живо — подключаем сразу, иначе трек ждёт его.
        let outlet = Arc::new(Outlet::new(shared.clone()));
        match self.devices.mixer() {
            Some(mixer) => outlet.connect(mixer),
            None => outlet.disconnect(),
        }
        let decoder_shared = shared.clone();
        let decoder_outlet = outlet.clone();
        let spawned = std::thread::Builder::new()
            .name("plastinka-decoder".to_owned())
            .spawn(move || decode::run(decoder_shared, decoder_outlet, extension));
        let session = Session {
            id,
            seeks,
            sound,
            norm,
            mp3_only,
            loaded: false,
            from_copy,
            shared,
            outlet,
            download,
        };
        if let Err(err) = spawned {
            session.stop();
            return self.emit(Event::Failed {
                id,
                error: PlayError::Internal(err.to_string()),
            });
        }
        self.session = Some(session);
        self.pump_device();
    }

    /// Трек Яндекса в буфер сеанса: из офлайн-копии, а без неё потоком.
    fn track(
        &self,
        shared: &Arc<Shared>,
        track_id: String,
        mp3_only: bool,
        offline: Option<Offline>,
        from_copy: &Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<()> {
        let (http, token) = (self.api_http.clone(), self.token.clone());
        // Качество берётся один раз на трек: повторные ссылки (перемотка,
        // обрыв) просят тот же формат, иначе размер файла изменился бы.
        let quality = self.quality;
        let copy_id = track_id.clone();
        // Без пропуска к потоку запроса нет вовсе, как и для копии по ссылке:
        // Яндекс такого номера не знает.
        let streaming = self.streaming && !offline::is_url_key(&track_id);
        let relink: Option<download::Relink> = streaming.then(|| -> download::Relink {
            Box::new(move || {
                let (http, token, track_id) = (http.clone(), token.clone(), track_id.clone());
                Box::pin(async move {
                    if mp3_only {
                        api::fetch_mp3_source(&http, &token.access_token, &track_id).await
                    } else {
                        api::fetch_stream_source(&http, &token.access_token, &track_id, quality)
                            .await
                    }
                })
            })
        });
        self.runtime.spawn(copy::track(
            offline,
            copy_id,
            shared.clone(),
            from_copy.clone(),
            self.audio_http.clone(),
            relink,
        ))
    }

    /// Загрузка звука по прямой ссылке из списка FckCensor. Ссылка
    /// постоянная: «переполучение» возвращает её же. Кодек в значке — MP3,
    /// битрейт неизвестен; формат определяет декодер.
    fn direct(
        &self,
        shared: &Arc<Shared>,
        url: String,
        offline: Option<Offline>,
        from_copy: &Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<()> {
        let link = url.clone();
        let relink: download::Relink = Box::new(move || {
            let url = link.clone();
            Box::pin(async move {
                Ok(api::StreamSource::Url {
                    url,
                    kbps: 0,
                    codec: api::Codec::Mp3,
                })
            })
        });
        self.runtime.spawn(copy::linked(
            offline,
            url,
            shared.clone(),
            from_copy.clone(),
            self.audio_http.clone(),
            relink,
        ))
    }

    /// Копия играющего трека по просьбе окна ([`Player::keep`]).
    fn keep(
        &self,
        track: String,
        reason: Reason,
        reply: oneshot::Sender<Result<Kept, OfflineError>>,
    ) {
        let playing = self
            .session
            .as_ref()
            .filter(|session| match &session.sound {
                Sound::Track(id) => *id == track,
                Sound::Url(url) => *url == track,
                Sound::File(_) => false,
            });
        let (Some(offline), Some(session)) = (self.offline.clone(), playing) else {
            let _ = reply.send(Ok(Kept::NotReady));
            return;
        };
        let from_copy = session.from_copy.load(Ordering::SeqCst);
        let shared = session.shared.clone();
        let linked = matches!(session.sound, Sound::Url(_));
        self.runtime.spawn_blocking(move || {
            let data = if from_copy {
                None
            } else {
                shared.buffer.complete()
            };
            let result = if linked {
                copy::keep_url(&offline, &track, data, reason)
            } else {
                copy::keep(&offline, &track, data, shared.stream(), reason)
            };
            let _ = reply.send(result);
        });
    }

    /// Трек доигран до конца: при [`Player::set_keep_played`] он остаётся
    /// копией (или получает причину «сыграно»).
    fn keep_finished(&self, sound: &Sound, shared: &Arc<Shared>, from_copy: bool) {
        let (true, Some(offline)) = (self.keep_played, self.offline.clone()) else {
            return;
        };
        let (track, linked) = match sound {
            Sound::Track(id) => (id.clone(), false),
            Sound::Url(url) => (url.clone(), true),
            Sound::File(_) => return,
        };
        let shared = shared.clone();
        self.runtime.spawn_blocking(move || {
            let data = if from_copy {
                None
            } else {
                shared.buffer.take_complete()
            };
            // Нет места или прав — музыка играет дальше, копии просто нет.
            let _ = if linked {
                copy::keep_url(&offline, &track, data, Reason::Played)
            } else {
                copy::keep(&offline, &track, data, shared.stream(), Reason::Played)
            };
        });
    }

    /// Позиция, конец трека, ошибки.
    fn poll(&mut self) {
        self.pump_device();
        if let Some(session) = &mut self.session
            && !session.loaded
            && session.shared.buffer.is_complete()
        {
            session.loaded = true;
            let id = session.id;
            self.emit(Event::Loaded { id });
        }
        let Some(session) = &self.session else {
            return;
        };
        let (id, seeks, shared) = (session.id, session.seeks, session.shared.clone());
        let result = if shared.finished() {
            Some(match (shared.buffer.failure(), shared.decode_error()) {
                (Some(failure), _) => Err(failure.into()),
                (None, Some(text)) => Err(PlayError::Format(text)),
                (None, None) => Ok(()),
            })
        } else {
            None
        };
        if let Some(result) = result {
            let Some(session) = self.session.take() else {
                return;
            };
            let from_copy = session.from_copy.load(Ordering::SeqCst);
            // Копия не декодируется: удаляем её и играем поток с той же
            // позиции.
            if let Err(error) = &result
                && copy::broken(error, from_copy)
                && !matches!(session.sound, Sound::File(_))
            {
                if let Some(offline) = self.offline.clone() {
                    let sound = session.sound.clone();
                    // Пометка: эту копию офлайн по кругу не качает.
                    self.runtime.spawn_blocking(move || match sound {
                        Sound::Track(track) => offline.reject(&track),
                        Sound::Url(url) => match offline.find_url(&url)? {
                            Some(key) => offline.reject(&key),
                            None => Ok(()),
                        },
                        Sound::File(_) => Ok(()),
                    });
                }
                let (sound, norm) = (session.sound.clone(), session.norm);
                let (position, paused) = (shared.position(), shared.is_paused());
                session.stop();
                self.last_progress = None;
                return self.play(id, sound, position, norm, false, paused, seeks, true);
            }
            // Поток не открылся: один раз молча пробуем MP3 с той же позиции.
            if let Err(error) = &result
                && should_fall_back(error, session.mp3_only, &session.sound, shared.stream())
            {
                let (sound, norm) = (session.sound.clone(), session.norm);
                let (position, paused) = (shared.position(), shared.is_paused());
                session.stop();
                self.last_progress = None;
                return self.play(id, sound, position, norm, true, paused, seeks, true);
            }
            let sound = session.sound.clone();
            session.stop();
            self.mark_playing(None);
            if result.is_ok() {
                self.keep_finished(&sound, &shared, from_copy);
            }
            return self.emit(match result {
                Ok(()) => Event::Ended { id },
                Err(error) => Event::Failed { id, error },
            });
        }
        let progress = Event::Progress {
            id,
            // Окну хватает десятых долей секунды.
            position: Duration::from_millis(
                u64::try_from(shared.position().as_millis()).unwrap_or(u64::MAX) / 100 * 100,
            ),
            buffering: shared.buffering(),
            stream: shared.stream(),
            seeks,
        };
        if should_send(self.last_progress.as_ref(), &progress) {
            self.last_progress = Some(progress.clone());
            self.emit(progress);
        }
    }
}

/// Отправлять ли позицию окну. Окну хватает целых секунд: событие уходит,
/// когда сменилась секунда позиции или что-то ещё (трек, буферизация, поток,
/// число перемоток). Так окно без фокуса просыпается раз в секунду, а не
/// пять раз. Внутри события позиция остаётся точной (с шагом 0,1 с).
fn should_send(last: Option<&Event>, new: &Event) -> bool {
    let (
        Some(Event::Progress {
            id: last_id,
            position: last_position,
            buffering: last_buffering,
            stream: last_stream,
            seeks: last_seeks,
        }),
        Event::Progress {
            id,
            position,
            buffering,
            stream,
            seeks,
        },
    ) = (last, new)
    else {
        return true;
    };
    last_id != id
        || last_buffering != buffering
        || last_stream != stream
        || last_seeks != seeks
        || last_position.as_secs() != position.as_secs()
}

#[cfg(test)]
mod send_tests {
    use super::*;

    fn progress(millis: u64, buffering: bool, seeks: u64) -> Event {
        Event::Progress {
            id: 1,
            position: Duration::from_millis(millis),
            buffering,
            stream: None,
            seeks,
        }
    }

    #[test]
    fn progress_is_sent_once_per_second() {
        let first = progress(1_000, false, 0);
        assert!(should_send(None, &first));
        assert!(!should_send(Some(&first), &progress(1_200, false, 0)));
        assert!(!should_send(Some(&first), &progress(1_900, false, 0)));
        assert!(should_send(Some(&first), &progress(2_000, false, 0)));
        // Позиция вернулась назад (например, повтор трека): секунда другая.
        assert!(should_send(Some(&progress(5_000, false, 0)), &first));
    }

    #[test]
    fn other_changes_are_sent_at_once() {
        let base = progress(1_000, false, 0);
        assert!(should_send(Some(&base), &progress(1_100, true, 0)));
        assert!(should_send(Some(&base), &progress(1_100, false, 1)));
        let mut other = progress(1_100, false, 0);
        if let Event::Progress { id, .. } = &mut other {
            *id = 2;
        }
        assert!(should_send(Some(&base), &other));
        let mut stream = progress(1_100, false, 0);
        if let Event::Progress { stream, .. } = &mut stream {
            *stream = Some(StreamInfo {
                codec: Codec::Mp3,
                kbps: None,
            });
        }
        assert!(should_send(Some(&base), &stream));
    }
}

// Поддельный поток есть только в отладочной сборке.
#[cfg(test)]
#[cfg(debug_assertions)]
mod tests {
    use std::num::NonZero;
    use std::time::Instant;

    use super::*;

    /// Когда перематывать в тесте.
    #[derive(Clone, Copy)]
    enum SeekAt {
        Never,
        /// Когда звук пошёл.
        Playing(Duration),
        /// Сразу после запуска декодера, пока он ждёт заголовок.
        Start(Duration),
    }

    /// Прогоняет поддельный поток через загрузку, декодер и микшер, забирая
    /// звук быстрее, чем он играет. Возвращает сеанс после конца.
    fn run_fake(name: &'static str, seek_at: SeekAt) -> Arc<Shared> {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let volume = Arc::new(Volume::default());
        volume.set(1.0);
        let shared = Shared::new(
            StreamBuffer::new(),
            volume,
            Arc::new(Tap::default()),
            Arc::new(EqControl::default()),
            Duration::ZERO,
        );
        let relink: download::Relink =
            Box::new(move || Box::pin(async move { Ok(api::StreamSource::Fake(name.to_owned())) }));
        let buffer = shared.buffer.clone();
        runtime.spawn(async move {
            download::run(buffer, reqwest::Client::new(), relink, |_| {}).await;
        });
        let (mixer, mut source) =
            rodio::mixer::mixer(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap());
        let outlet = Arc::new(Outlet::new(shared.clone()));
        outlet.connect(mixer);
        let decoder = shared.clone();
        std::thread::spawn(move || decode::run(decoder, outlet, None));
        if let SeekAt::Start(to) = seek_at {
            std::thread::sleep(Duration::from_millis(50));
            shared.request_seek(to);
        }
        let started = Instant::now();
        let mut seeked = false;
        while !shared.finished() {
            assert!(started.elapsed() < Duration::from_secs(60), "поток завис");
            for _ in 0..44_100 {
                let _ = source.next();
            }
            if let SeekAt::Playing(to) = seek_at
                && !seeked
                && shared.position() > Duration::ZERO
            {
                shared.request_seek(to);
                seeked = true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        shared.stop();
        shared
    }

    #[test]
    fn silence_plays_to_the_end() {
        let shared = run_fake("silence", SeekAt::Never);
        assert_eq!(shared.buffer.failure(), None);
        assert_eq!(shared.decode_error(), None);
        assert!(
            shared.position() > Duration::from_secs(59),
            "{:?}",
            shared.position()
        );
    }

    /// FLAC из памяти играет до конца, перемотка внутри него работает.
    /// Проверка форматов на настоящих файлах из каталога, который назван в
    /// `PLASTINKA_TEST_AUDIO_DIR` (файлы лежат вне репозитория, их делает
    /// ffmpeg). Каждый файл читается в память и идёт через тот же декодер,
    /// что и поток Яндекса (без подсказки расширения), затем перематывается
    /// на середину. Запуск: `cargo test decode_formats_from_dir -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "нужны файлы из PLASTINKA_TEST_AUDIO_DIR"]
    fn decode_formats_from_dir() {
        let Ok(dir) = std::env::var("PLASTINKA_TEST_AUDIO_DIR") else {
            return;
        };
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        names.sort();
        for path in names {
            let volume = Arc::new(Volume::default());
            volume.set(1.0);
            let shared = Shared::new(
                StreamBuffer::new(),
                volume,
                Arc::new(Tap::default()),
                Arc::new(EqControl::default()),
                Duration::ZERO,
            );
            local::run(&shared.buffer, &path);
            let (mixer, mut source) =
                rodio::mixer::mixer(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap());
            let outlet = Arc::new(Outlet::new(shared.clone()));
            outlet.connect(mixer);
            let decoder = shared.clone();
            std::thread::spawn(move || decode::run(decoder, outlet, None));
            let started = Instant::now();
            let mut seeked = false;
            while !shared.finished() && started.elapsed() < Duration::from_secs(30) {
                for _ in 0..44_100 {
                    let _ = source.next();
                }
                if !seeked && shared.position() > Duration::ZERO {
                    shared.request_seek(Duration::from_secs(6));
                    seeked = true;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let ok = shared.decode_error().is_none() && shared.position() > Duration::from_secs(9);
            eprintln!(
                "{:<18} {} позиция {:?} ошибка {:?} перемотка {}",
                path.file_name().unwrap().to_string_lossy(),
                if ok { "ОК" } else { "СБОЙ" },
                shared.position(),
                shared.decode_error(),
                seeked,
            );
            shared.stop();
        }
    }

    #[test]
    fn flac_plays_and_seeks() {
        let shared = run_fake("silence-flac", SeekAt::Never);
        assert_eq!(shared.buffer.failure(), None);
        assert_eq!(shared.decode_error(), None);
        assert!(shared.position() > Duration::from_secs(58));
        let shared = run_fake("silence-flac", SeekAt::Playing(Duration::from_secs(40)));
        assert_eq!(shared.decode_error(), None);
        assert!(shared.position() > Duration::from_secs(58));
    }

    #[test]
    fn seek_forward_skips_ahead() {
        let started = Instant::now();
        let shared = run_fake("silence", SeekAt::Playing(Duration::from_secs(50)));
        assert_eq!(shared.decode_error(), None);
        assert!(shared.position() > Duration::from_secs(59));
        // Отыграть 60 секунд в тесте заняло бы заметно дольше.
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// На медленной сети весь файл качался бы 80 секунд. Перемотка на 50-ю
    /// секунду начинает новый запрос с её позиции.
    #[test]
    fn slow_seek_downloads_from_new_position() {
        let started = Instant::now();
        let shared = run_fake("slow", SeekAt::Playing(Duration::from_secs(50)));
        assert_eq!(shared.buffer.failure(), None);
        assert!(shared.position() > Duration::from_secs(59));
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn flaky_and_expired_recover() {
        for name in ["flaky", "expired"] {
            let shared = run_fake(name, SeekAt::Never);
            assert_eq!(shared.buffer.failure(), None, "{name}");
            assert!(shared.position() > Duration::from_secs(59), "{name}");
        }
    }

    /// Перемотка, пока декодер ещё разбирает заголовок, не ломает разбор:
    /// декодер выполнит её, когда начнёт.
    #[test]
    fn seek_before_header_is_applied_later() {
        let shared = run_fake("slow", SeekAt::Start(Duration::from_secs(55)));
        assert_eq!(shared.decode_error(), None);
        assert_eq!(shared.buffer.failure(), None);
        assert!(shared.position() > Duration::from_secs(59));
    }

    /// Запасной путь: один повтор, только для формата и только не-MP3.
    #[test]
    fn fallback_happens_once_for_format_errors() {
        let aac = Some(StreamInfo {
            codec: Codec::Aac,
            kbps: Some(256),
        });
        let mp3 = Some(StreamInfo {
            codec: Codec::Mp3,
            kbps: Some(320),
        });
        let track = Sound::Track("1".to_owned());
        let format = PlayError::Format("x".to_owned());
        assert!(should_fall_back(&format, false, &track, aac));
        // Уже запасной путь — второго повтора нет.
        assert!(!should_fall_back(&format, true, &track, aac));
        // MP3 повторять нечем; ссылки нет — тоже.
        assert!(!should_fall_back(&format, false, &track, mp3));
        assert!(!should_fall_back(&format, false, &track, None));
        // Сеть и недоступность — не про формат.
        assert!(!should_fall_back(
            &PlayError::Unavailable,
            false,
            &track,
            aac
        ));
        // Свой файл не трогаем.
        let file = Sound::File("a.mp3".into());
        assert!(!should_fall_back(&format, false, &file, aac));
    }

    #[test]
    fn garbage_is_format_error() {
        let shared = run_fake("garbage", SeekAt::Never);
        assert!(shared.decode_error().is_some());
    }
}

/// Для тестов офлайна: трек идёт тем же путём, что в плеере, а звук забирает
/// тестовый микшер вместо устройства.
#[cfg(test)]
#[cfg(debug_assertions)]
pub(crate) mod test_support {
    use std::num::NonZero;
    use std::sync::atomic::AtomicUsize;

    use super::*;

    pub(crate) struct Played {
        /// Сколько раз просили ссылку на поток.
        pub links: usize,
        pub from_copy: bool,
        pub stream: Option<StreamInfo>,
        pub position: Duration,
    }

    /// Играет трек `id` до конца; поток поддельный (10 с тишины).
    pub(crate) fn play_track(offline: Option<Offline>, id: &str) -> Played {
        play_with(offline, id, true)
    }

    /// То же; без `streaming` — как плеер без сети: только копии.
    pub(crate) fn play_with(offline: Option<Offline>, id: &str, streaming: bool) -> Played {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let volume = Arc::new(Volume::default());
        volume.set(1.0);
        let shared = Shared::new(
            StreamBuffer::new(),
            volume,
            Arc::new(Tap::default()),
            Arc::new(EqControl::default()),
            Duration::ZERO,
        );
        let links = Arc::new(AtomicUsize::new(0));
        let counted = links.clone();
        let relink: download::Relink = Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(api::StreamSource::Fake("silence".to_owned())) })
        });
        let from_copy = Arc::new(AtomicBool::new(false));
        runtime.spawn(copy::track(
            offline,
            id.to_owned(),
            shared.clone(),
            from_copy.clone(),
            reqwest::Client::new(),
            streaming.then_some(relink),
        ));
        let (mixer, mut source) =
            rodio::mixer::mixer(NonZero::new(2).unwrap(), NonZero::new(44_100).unwrap());
        let outlet = Arc::new(Outlet::new(shared.clone()));
        outlet.connect(mixer);
        let decoder = shared.clone();
        std::thread::spawn(move || decode::run(decoder, outlet, None));
        let started = Instant::now();
        while !shared.finished() {
            assert!(started.elapsed() < Duration::from_secs(60), "трек завис");
            for _ in 0..44_100 {
                let _ = source.next();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        shared.stop();
        assert_eq!(shared.decode_error(), None);
        assert!(streaming || from_copy.load(Ordering::SeqCst) || shared.buffer.failure().is_some());
        Played {
            links: links.load(Ordering::SeqCst),
            from_copy: from_copy.load(Ordering::SeqCst),
            stream: shared.stream(),
            position: shared.position(),
        }
    }
}
