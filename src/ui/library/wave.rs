//! «Моя волна»: состояние, очередь, обратная связь и экран.
//!
//! Волна — обычная очередь плеера (`ListKey::Wave`), которая растёт по мере
//! догрузки. Звук идёт тем же путём, что у остальных списков (`start`,
//! `launch`, `decide`), поэтому FckCensor и Slopless работают и здесь. Окно
//! шлёт события обратной связи по одному, в порядке возникновения: следующее
//! уходит только после ответа на предыдущее. Подробности запросов и источники
//! — `docs/api/stage-8.md`.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use iced::widget::{Space, button, center, column, container, row, stack};
use iced::{Alignment, Border, Color, Element, Length, Task, mouse};

use super::super::Moment;
use super::super::anim;
use super::super::covers::Covers;
use super::super::icons::{Icon, icon, spinner};
use super::super::marquee::marquee;
use super::super::queue::{ListKey, Queue};
use super::super::queue_store;
use super::super::scroll;
use super::super::theme::{self, Style};
use super::super::visualizer;
use super::super::widgets::{self, Kind, Size};
use super::{
    App, Effect, Failure, FailureKind, Lib, Library, Message, Section, browse, crossfade_cover,
    plugins, quality_badge, sentence, state_block,
};
use crate::api::{
    self, Activity, Diversity, Language, Mood, QUEUE_LEN, Track, WaveBatch, WaveColors, WaveEvent,
    WaveSettings, WaveTracks, fetch_activities, fetch_wave_tracks, send_wave_feedback,
    start_wave_seeds,
};
use crate::plugins::vibe;
use iced::animation::Animation;
use iced::time::Instant;

/// Сколько последних идентификаторов сессии помним для отсева повторов.
const SEEN_LIMIT: usize = 500;
/// Догружаем, когда впереди текущего трека осталось не больше стольких.
const TOP_UP_AHEAD: usize = 2;
/// Сколько пустых (после отсева повторов) порций подряд ещё пробуем.
const MAX_EMPTY: u8 = 2;
/// Сколько неотправленных событий храним (при долгом обрыве связи).
const FEEDBACK_LIMIT: usize = 100;
/// Обложка играющего трека: сторона в просторном окне и скругление.
const COVER: f32 = 304.0;
const COVER_RADIUS: f32 = widgets::RADIUS_L;
/// Доля высоты страницы под обложку и место под остальное: ряд с источником,
/// название, кнопки и подпись «Далее».
const COVER_SHARE: f32 = 0.43;
const AROUND_COVER: f32 = 278.0;
/// Отступы между частями экрана, на глаз: от букв до букв и значков, а не от
/// рамок. Крупный отделяет обложку, подписи и кнопки, [`GAP_FOOT`] — строки
/// под кнопками, [`GAP_TEXT`] держит исполнителя у названия
/// и оставляет место хвостам букв.
const GAP: f32 = 32.0;
const GAP_FOOT: f32 = 24.0;
const GAP_TEXT: f32 = 22.0;
/// Пустое место в рамке над и под значком «играть», строкой «Далее» и
/// плашкой качества.
const PLAY_INSET: f32 = 13.0;
const NEXT_INSET: f32 = 5.0;
const QUALITY_INSET: f32 = 1.0;
/// Насколько обложка меньше на паузе.
const COVER_REST: f32 = 0.06;
/// Подпись выхода из «Моей волны по треку».
const PLAIN_WAVE: &str = "Вернуть обычную волну";
/// Ширина названия, исполнителя и подписи «Далее».
const TEXT_WIDTH: f32 = 560.0;
/// Период пульсации колец и размах масштаба.
const PULSE_SECONDS: f32 = 2.4;
const PULSE_SCALE: f32 = 0.06;
/// Смена цвета волны (трек, включение плагина).
const TINT_FADE: Duration = Duration::from_millis(300);

/// Время накапливается только на видимых кадрах. После паузы и
/// сворачивания нет скачка на всё пропущенное время.
#[derive(Default)]
struct Flow {
    last: Option<Instant>,
    elapsed: Duration,
    pulse: f32,
}

impl Flow {
    fn advance(&mut self, now: Instant, moving: bool, energy: f32) {
        if !moving {
            self.last = None;
            return;
        }
        let Some(last) = self.last.replace(now) else {
            return;
        };
        let dt = now
            .saturating_duration_since(last)
            .min(Duration::from_millis(64));
        self.elapsed += dt;
        self.pulse += (energy - self.pulse) * (1.0 - (-dt.as_secs_f32() * 5.0).exp());
    }
}

/// При малой высоте сначала уменьшается обложка, чтобы управление
/// оставалось под названием и не уходило за край.
fn cover_side(size: iced::Size) -> f32 {
    (size.height * COVER_SHARE)
        .min(size.height - AROUND_COVER)
        .min(size.width - 40.0)
        .clamp(72.0, COVER)
}

/// Отступ, который на глаз равен `gap`: пустое место внутри рамок соседей
/// (`above` и `below`) в него уже входит. В низком окне все отступы ужимаются
/// вместе, и соотношение между ними остаётся.
fn breath(height: f32, gap: f32, above: f32, below: f32) -> Space {
    let air = (height / 660.0).clamp(0.8, 1.0);
    Space::new().height((gap * air - above - below).max(0.0))
}

/// Пустое место в строке над заглавными буквами; под ними столько же.
fn text_inset(style: Style) -> f32 {
    /// Высота заглавных букв Inter, доля кегля.
    const CAPS: f32 = 0.727;
    let (size, line, _) = style.metrics();
    (line - size * CAPS) / 2.0
}

/// Сообщения волны.
#[derive(Clone)]
pub enum Msg {
    /// Запустить новую сессию (кнопка Play, «Повторить» после ошибки старта).
    Start,
    Started(u64, Result<WaveBatch, Failure>),
    Fetched(u64, Result<WaveTracks, Failure>),
    /// Сессия протухла, пришла новая.
    Renewed(u64, Result<WaveBatch, Failure>),
    /// Волна встала (очередь кончилась, догрузка не удалась): ещё раз.
    Retry,
    /// «Не нравится»: пропуск, запись в аккаунт и следующий трек.
    Dislike,
    DislikeDone(Result<(), Failure>),
    FeedbackDone,
    /// Таблетка источника: открыть или закрыть меню настроек волны.
    Menu,
    CloseMenu,
    /// Ответ со списком занятий.
    Stations(Result<Vec<Activity>, Failure>),
    /// Выбор в меню.
    Pick(Pick),
}

/// Выбор в меню настроек волны; `None` — «по умолчанию».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Activity(Option<Activity>),
    Diversity(Option<Diversity>),
    Mood(Option<Mood>),
    Language(Option<Language>),
    /// Кнопка «Сбросить».
    Reset,
}

/// Занятия для меню: грузятся при первом открытии меню. Не загрузились —
/// раздел скрыт, при следующем открытии пробуем ещё раз.
#[derive(Clone)]
enum Stations {
    Idle,
    Loading,
    Ready(Vec<Activity>),
    Failed,
}

/// Настройки после выбора: прежние, если выбор ничего не меняет.
fn picked(current: &WaveSettings, pick: Pick) -> WaveSettings {
    let mut next = current.clone();
    match pick {
        Pick::Activity(activity) => next.activity = activity,
        Pick::Diversity(diversity) => next.diversity = diversity,
        Pick::Mood(mood) => next.mood = mood,
        Pick::Language(language) => next.language = language,
        Pick::Reset => next = WaveSettings::default(),
    }
    next
}

/// Что видно, пока волна не в очереди.
#[derive(Clone)]
enum Phase {
    Idle,
    Starting,
    Failed(Failure),
    Empty,
}

/// Данные трека волны, лежат рядом с очередью под тем же номером.
#[derive(Clone)]
struct Meta {
    session: String,
    /// Порция, в которой пришёл трек. Пустая — трек вставил пользователь
    /// («Играть следующим», «В конец очереди»): о нём событий волне не шлём.
    batch_id: String,
    from: Option<String>,
    liked: bool,
    /// Для VibeColorizer (цвет под обложку): оттенок и цвета из ответа.
    hue: Option<f64>,
    colors: Option<WaveColors>,
}

/// Идентификаторы, которые уже были в сессии (последние [`SEEN_LIMIT`]).
#[derive(Default)]
struct Seen {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Seen {
    /// `true` — идентификатор новый.
    fn insert(&mut self, id: &str) -> bool {
        if !self.set.insert(id.to_owned()) {
            return false;
        }
        self.order.push_back(id.to_owned());
        while self.order.len() > SEEN_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

/// Нужна ли догрузка: впереди трека `current` в очереди из `len` треков
/// осталось не больше [`TOP_UP_AHEAD`].
fn needs_more(current: usize, len: usize) -> bool {
    len.saturating_sub(current.saturating_add(1)) <= TOP_UP_AHEAD
}

/// Только новые треки порции, вместе с данными для очереди.
fn take_fresh(seen: &mut Seen, batch: &WaveBatch) -> Vec<(Track, Meta)> {
    batch
        .tracks
        .iter()
        .filter(|wave| seen.insert(&wave.track.id))
        .map(|wave| {
            let meta = Meta {
                session: batch.session.clone(),
                batch_id: wave.batch_id.clone(),
                from: batch.from.clone(),
                liked: wave.liked,
                hue: wave.hue,
                colors: wave.colors.clone(),
            };
            (wave.track.clone(), meta)
        })
        .collect()
}

/// Повтор в волне — только «выкл ↔ трек».
fn toggled_repeat(one: bool) -> bool {
    !one
}

/// Событие, которое ждёт отправки.
#[derive(Debug, Clone, PartialEq)]
struct Pending {
    session: String,
    batch_id: String,
    from: Option<String>,
    event: WaveEvent,
}

/// Как трек покинули.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leave {
    /// Доигран до конца.
    Finish,
    /// Пропущен: «Следующий», «Не нравится», другой трек или другой список.
    Skip,
}

#[derive(Clone)]
struct Announced {
    session: String,
    batch_id: String,
    from: Option<String>,
    track_id: String,
}

/// Какой трек волны уже объявлен («trackStarted» ушёл). Закрывающее событие
/// (`skip` или `trackFinished`) возможно только для объявленного трека и
/// только один раз.
#[derive(Default)]
struct Tracker {
    announced: Option<Announced>,
}

impl Tracker {
    fn started(&mut self, meta: &Meta, track_id: String) -> Option<Pending> {
        if self.announced.is_some() {
            return None;
        }
        self.announced = Some(Announced {
            session: meta.session.clone(),
            batch_id: meta.batch_id.clone(),
            from: meta.from.clone(),
            track_id: track_id.clone(),
        });
        Some(Pending {
            session: meta.session.clone(),
            batch_id: meta.batch_id.clone(),
            from: meta.from.clone(),
            event: WaveEvent::TrackStarted { track_id },
        })
    }

    fn leave(&mut self, how: Leave, played: Duration) -> Option<Pending> {
        let announced = self.announced.take()?;
        let track_id = announced.track_id;
        let event = match how {
            Leave::Finish => WaveEvent::TrackFinished { track_id, played },
            Leave::Skip => WaveEvent::Skipped { track_id, played },
        };
        Some(Pending {
            session: announced.session,
            batch_id: announced.batch_id,
            from: announced.from,
            event,
        })
    }
}

/// Очередь событий: один запрос в полёте, порядок сохраняется.
#[derive(Default)]
struct Feedback {
    queue: VecDeque<Pending>,
    in_flight: bool,
}

impl Feedback {
    fn push(&mut self, pending: Pending) {
        self.queue.push_back(pending);
        while self.queue.len() > FEEDBACK_LIMIT {
            self.queue.pop_front();
        }
    }

    /// Следующее событие к отправке, если предыдущее уже закончено.
    fn next(&mut self) -> Option<Pending> {
        if self.in_flight {
            return None;
        }
        let pending = self.queue.pop_front()?;
        self.in_flight = true;
        Some(pending)
    }

    fn done(&mut self) {
        self.in_flight = false;
    }
}

/// Цвет волны на экране: плавно переходит к новому за [`TINT_FADE`].
struct Tint {
    from: Color,
    to: Color,
    since: Instant,
}

impl Tint {
    fn new(color: Color) -> Self {
        Self {
            from: color,
            to: color,
            since: Instant::now(),
        }
    }

    /// Доля перехода от 0 до 1 (с замедлением к концу).
    fn progress(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.since).as_secs_f32();
        let t = (elapsed / TINT_FADE.as_secs_f32()).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    fn at(&self, now: Instant) -> Color {
        // В конце возвращаем сам цвет без погрешности интерполяции.
        if self.animating(now) {
            theme::mix(self.from, self.to, self.progress(now))
        } else {
            self.to
        }
    }

    fn animating(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.since) < TINT_FADE
    }

    /// Новая цель: переход идёт от цвета, который виден сейчас.
    fn retarget(&mut self, target: Color, now: Instant) {
        if target == self.to {
            return;
        }
        self.from = self.at(now);
        self.to = target;
        self.since = now;
    }
}

/// Состояние волны в окне.
pub(super) struct Wave {
    phase: Phase,
    /// Номер запуска: ответы прежних запусков отбрасываются.
    serial: u64,
    session: Option<String>,
    /// Данные треков очереди под теми же номерами.
    items: Vec<Meta>,
    seen: Seen,
    fetching: bool,
    /// Сессию уже пересоздавали из-за `unknownSession`.
    renewed: bool,
    empty_streak: u8,
    /// Догрузка не удалась: сама не повторяется, пока пользователь не
    /// попросит (следующий трек или «Повторить»).
    blocked: bool,
    /// Пользователь ждёт следующий трек, которого пока нет.
    waiting: bool,
    /// Номер в очереди, с которого продолжить, когда придёт порция.
    resume_at: usize,
    repeat_one: bool,
    tracker: Tracker,
    feedback: Feedback,
    /// От этого момента считается пульсация колец.
    started: Instant,
    flow: Flow,
    /// Цвет экрана волны.
    tint: Tint,
    /// Откуда построена очередь, если играет не волна: подпись в таблетке.
    pub(super) source: String,
    /// Выбор в меню настроек (в `config.toml`, не в аккаунте).
    settings: WaveSettings,
    /// «Моя волна по треку»: seed вместо настроек. Хранится, пока волна не
    /// запущена обычным способом или не выбраны настройки; по нему же
    /// создаётся новая сессия, если прежняя протухла.
    seed: Option<TrackSeed>,
    /// Меню настроек: открыто или закрыто (плавно).
    menu: Animation<bool>,
    stations: Stations,
}

/// Трек, по которому запущена волна.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrackSeed {
    /// Номер трека (без `:альбом`).
    pub id: String,
    /// Название для подписи.
    pub title: String,
}

/// Подпись волны: «Моя волна по треку «…»», с настройками — выбранное кратко.
fn wave_caption(seed: Option<&TrackSeed>, settings: &WaveSettings) -> String {
    match seed {
        Some(seed) => format!("Моя волна по треку «{}»", seed.title),
        None => settings.label(),
    }
}

/// Seeds новой сессии: по треку или по настройкам.
fn session_seeds(seed: Option<&TrackSeed>, settings: &WaveSettings) -> Vec<String> {
    seed.and_then(|seed| api::track_seed(&seed.id))
        .map(|seed| vec![seed])
        .unwrap_or_else(|| settings.seeds())
}

impl Wave {
    pub(super) fn new() -> Self {
        Self {
            phase: Phase::Idle,
            serial: 0,
            session: None,
            items: Vec::new(),
            seen: Seen::default(),
            fetching: false,
            renewed: false,
            empty_streak: 0,
            blocked: false,
            waiting: false,
            resume_at: 0,
            repeat_one: false,
            tracker: Tracker::default(),
            feedback: Feedback::default(),
            started: Instant::now(),
            flow: Flow::default(),
            tint: Tint::new(theme::accent()),
            source: String::new(),
            settings: WaveSettings::default(),
            seed: None,
            menu: anim::popover(false),
            stations: Stations::Idle,
        }
    }
}

/// Что показывает экран «Моя волна».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    /// Играет волна.
    Wave,
    /// Играет (или на паузе) трек не из волны: тот же экран с таблеткой
    /// источника и крестиком.
    Foreign,
    /// Ничего не играет или волна запускается/не запустилась: стартовый вид
    /// по фазе.
    Start,
}

/// Выбор вида экрана. `idle` — волна не запускается и не в ошибке (фаза
/// `Idle`): пока она грузится, остаётся «Загружаем волну…», а не чужой трек.
fn screen_for(in_wave: bool, idle: bool, has_track: bool) -> Screen {
    if in_wave {
        Screen::Wave
    } else if idle && has_track {
        Screen::Foreign
    } else {
        Screen::Start
    }
}

/// Метаданные нужны, когда обложка цвета не дала.
fn vibe_sources(meta: Option<&Meta>, cover: Option<[u8; 3]>) -> vibe::Sources<'_> {
    let colors = meta.and_then(|meta| meta.colors.as_ref());
    vibe::Sources {
        accent: colors.and_then(|c| c.accent.as_deref()),
        average: colors.and_then(|c| c.average.as_deref()),
        hue: meta.and_then(|meta| meta.hue),
        cover,
    }
}

/// Подпись источника очереди для таблетки. `title` — название страницы
/// (альбома, плейлиста, исполнителя), если оно известно.
fn source_text(key: &ListKey, title: Option<&str>) -> String {
    let with = |kind: &str| match title {
        Some(title) => format!("{kind} «{title}»"),
        None => kind.to_owned(),
    };
    match key {
        // Отвязанная очередь осталась от «Мне нравится».
        ListKey::Liked | ListKey::LikedFound(_) | ListKey::Detached => "Мне нравится".to_owned(),
        ListKey::Album(_) => with("Альбом"),
        ListKey::Playlist(_) => with("Плейлист"),
        ListKey::ArtistPopular(_) | ListKey::ArtistTracks(_) => match title {
            Some(name) => format!("Исполнитель {name}"),
            None => "Исполнитель".to_owned(),
        },
        ListKey::TopTracks(_) => "Топ месяца".to_owned(),
        ListKey::Downloaded | ListKey::DownloadedFound(_) => "Скачанное".to_owned(),
        ListKey::LocalFound(_) => "Поиск".to_owned(),
        ListKey::SearchTracks(_) | ListKey::SearchAll(_) | ListKey::SearchBest(_) => {
            "Поиск".to_owned()
        }
        ListKey::Wave => "Моя волна".to_owned(),
        ListKey::History => "История".to_owned(),
        ListKey::Restored => "Очередь".to_owned(),
        ListKey::Remote => "Слушаю вместе".to_owned(),
    }
}

impl Library {
    /// Играющая очередь — «Моя волна».
    pub(super) fn in_wave(&self) -> bool {
        self.queue
            .as_ref()
            .is_some_and(|queue| queue.key == ListKey::Wave)
    }

    /// Что сейчас показывает экран волны.
    fn wave_screen(&self) -> Screen {
        let has_track =
            (self.player.loaded || self.player.restored) && self.current_shown().is_some();
        screen_for(
            self.in_wave(),
            matches!(self.wave.phase, Phase::Idle),
            has_track,
        )
    }

    /// Запоминает, откуда построена очередь `key` (для таблетки на экране
    /// волны): название берём у страницы в стопке, пока она есть.
    pub(super) fn remember_source(&mut self, key: &ListKey) {
        let title = self.stack.iter().find_map(|entry| {
            let serial = match key {
                ListKey::Album(serial)
                | ListKey::Playlist(serial)
                | ListKey::ArtistPopular(serial)
                | ListKey::ArtistTracks(serial) => *serial,
                _ => return None,
            };
            if entry.serial != serial {
                return None;
            }
            match &entry.page {
                super::pages::Page::Album { load, .. } => {
                    load.ready().map(|view| view.card.title.clone())
                }
                super::pages::Page::Playlist { load, .. } => {
                    load.ready().map(|view| view.card.title.clone())
                }
                super::pages::Page::Artist { load, .. } => {
                    load.ready().map(|view| view.card.name.clone())
                }
                super::pages::Page::ArtistTracks { name, .. } => Some(name.clone()),
                super::pages::Page::TopArtists { .. } => None,
            }
        });
        self.wave.source = source_text(key, title.as_deref());
    }

    /// Фон движется и при выключенном спектре, но не под полноэкранным плеером.
    pub(super) fn wave_animating(&self) -> bool {
        if self.net_off
            || self.section != Section::Wave
            || !self.stack.is_empty()
            || self.fullscreen.value()
        {
            return false;
        }
        match self.wave_screen() {
            Screen::Wave => self.wave.waiting || self.player.playing,
            Screen::Foreign => self.player.playing,
            Screen::Start => matches!(self.wave.phase, Phase::Idle | Phase::Starting),
        }
    }

    pub(super) fn advance_wave(&mut self, now: Instant) {
        let moving = self.wave_animating();
        let energy = self.spectrum.levels().into_iter().take(16).sum::<f32>() / 16.0;
        self.wave.flow.advance(now, moving, energy);
    }

    /// Цвет волны на экране в момент `now` (с плавным переходом).
    pub(super) fn wave_color(&self, now: Instant) -> Color {
        self.wave.tint.at(now)
    }

    /// Идёт переход цвета: нужны кадры.
    pub(super) fn wave_tint_running(&self, now: Instant) -> bool {
        self.wave.tint.animating(now)
    }

    /// Данные волны для играющего трека: есть, только когда играет волна.
    fn current_wave_meta(&self) -> Option<&Meta> {
        if !self.in_wave() {
            return None;
        }
        self.wave.items.get(self.queue.as_ref()?.current)
    }

    /// При выключенном плагине всегда используется акцент темы.
    fn wave_target(&self, covers: &Covers) -> Color {
        let accent = theme::accent();
        if !self.plugins.vibe {
            return accent;
        }
        let Some(track) = self.current_shown() else {
            return accent;
        };
        let cover = covers.dominant(track.cover_uri.as_deref());
        vibe::pick(vibe_sources(self.current_wave_meta(), cover)).unwrap_or(accent)
    }

    /// Обновляет цель перехода цвета. Зовётся после каждого сообщения окна
    /// и когда загрузилась обложка. Пока обложка трека ожидается, цвет
    /// прежний: переход один, а не через цвет из метаданных.
    pub fn sync_wave_tint(&mut self, covers: &Covers, now: Instant) {
        let waiting = self.plugins.vibe
            && self
                .current_shown()
                .is_some_and(|track| covers.big_pending(track.cover_uri.as_deref()));
        if waiting {
            return;
        }
        let target = self.wave_target(covers);
        self.wave.tint.retarget(target, now);
    }

    /// Обложка нужна VibeColorizer и за пределами экрана волны.
    pub fn wave_cover(&self) -> Option<&str> {
        // На стартовом экране волны обложки не видно.
        let visible = self.section == Section::Wave
            && self.stack.is_empty()
            && self.wave_screen() != Screen::Start;
        if !(visible || self.plugins.vibe) {
            return None;
        }
        self.current_shown()?.cover_uri.as_deref()
    }

    /// Повтор текущего трека: в волне свой, в списках — настройка плеера.
    pub(super) fn repeat_one(&self) -> bool {
        if self.in_wave() {
            self.wave.repeat_one
        } else {
            self.player.repeat == super::Repeat::One
        }
    }

    /// «Повтор» в плеере: в волне переключает «выкл ↔ трек».
    pub(super) fn cycle_wave_repeat(&mut self) {
        self.wave.repeat_one = toggled_repeat(self.wave.repeat_one);
    }

    // ---------------------------------------------------------- события

    /// Закрывает объявленный трек волны: `skip` или `trackFinished`. Если
    /// звук трека так и не пошёл, события нет.
    pub(super) fn wave_leave(&mut self, how: Leave) {
        let position = Duration::try_from_secs_f32(self.player.position).unwrap_or_default();
        let played = match how {
            Leave::Finish => self
                .current_duration()
                .and_then(|seconds| Duration::try_from_secs_f32(seconds).ok())
                .unwrap_or(position),
            Leave::Skip => position,
        };
        if let Some(pending) = self.wave.tracker.leave(how, played) {
            self.wave.feedback.push(pending);
        }
    }

    /// Звук трека пошёл: объявляем его (`trackStarted`).
    pub(super) fn wave_sounded(&mut self) {
        if !self.in_wave() {
            return;
        }
        let Some(queue) = &self.queue else {
            return;
        };
        let (Some(track), Some(meta)) = (queue.track(), self.wave.items.get(queue.current)) else {
            return;
        };
        // Вставленный пользователем трек волне не объявляем.
        if meta.batch_id.is_empty() {
            return;
        }
        if let Some(pending) = self.wave.tracker.started(meta, api::queue_id(track)) {
            self.wave.feedback.push(pending);
        }
    }

    /// Следующее событие уходит, когда закончился предыдущий запрос.
    fn feedback_pump(&mut self) {
        let Some(http) = self.http.clone() else {
            return;
        };
        let Some(pending) = self.wave.feedback.next() else {
            return;
        };
        let token = self.token.clone();
        self.tasks.push(Task::perform(
            async move {
                // Ошибки обратной связи не показываем: звуку они не мешают.
                let _ = send_wave_feedback(
                    &http,
                    &token.access_token,
                    &pending.session,
                    &pending.batch_id,
                    pending.from.as_deref(),
                    &pending.event,
                )
                .await;
            },
            |()| Message::Wave(Msg::FeedbackDone),
        ));
    }

    /// После каждого сообщения: догрузка и отправка событий.
    pub(super) fn wave_pump(&mut self) {
        if self.net_off {
            return;
        }
        self.wave_top_up();
        self.feedback_pump();
    }

    // ---------------------------------------------------------- очередь

    fn wave_top_up(&mut self) {
        // Волна прошлого запуска на паузе ничего не просит, пока не зазвучит.
        if !self.in_wave() || self.wave.fetching || self.wave.blocked || self.player.restored {
            return;
        }
        let Some(queue) = &self.queue else {
            return;
        };
        if !needs_more(queue.current, queue.tracks.len()) {
            return;
        }
        let (Some(session), Some(http)) = (self.wave.session.clone(), self.http.clone()) else {
            return;
        };
        let skip = queue.tracks.len().saturating_sub(QUEUE_LEN);
        let ids: Vec<String> = queue.tracks.iter().skip(skip).map(api::queue_id).collect();
        let token = self.token.clone();
        let serial = self.wave.serial;
        self.wave.fetching = true;
        self.tasks.push(Task::perform(
            async move { fetch_wave_tracks(&http, &token.access_token, &session, &ids).await },
            move |result| Message::Wave(Msg::Fetched(serial, result.map_err(Failure::from))),
        ));
    }

    /// Новые треки в конец очереди.
    fn wave_append(&mut self, fresh: Vec<(Track, Meta)>) {
        let Some(queue) = &mut self.queue else {
            return;
        };
        if queue.key != ListKey::Wave {
            return;
        }
        let tracks = Arc::make_mut(&mut queue.tracks);
        for (track, meta) in fresh {
            if meta.liked {
                self.liked.insert(track.id.clone());
            }
            tracks.push(track);
            self.wave.items.push(meta);
        }
    }

    /// Данные треков волны для тестов: `count` одинаковых.
    #[cfg(test)]
    pub(super) fn test_wave_items(&mut self, count: usize) {
        let meta = Meta {
            session: "s".to_owned(),
            batch_id: "b".to_owned(),
            from: None,
            liked: false,
            hue: None,
            colors: None,
        };
        self.wave.items = vec![meta; count];
    }

    /// Для тестов: данные трека `index` без порции (его вставил пользователь).
    #[cfg(test)]
    pub(super) fn test_wave_silent(&self, index: usize) -> bool {
        self.wave
            .items
            .get(index)
            .is_some_and(|meta| meta.batch_id.is_empty())
    }

    /// Для тестов: сессия, число данных треков, идёт ли догрузка, есть ли
    /// неотправленные события.
    #[cfg(test)]
    pub(super) fn test_wave_probe(&mut self) -> (Option<String>, usize, bool, bool) {
        (
            self.wave.session.clone(),
            self.wave.items.len(),
            self.wave.fetching,
            self.wave.feedback.next().is_some(),
        )
    }

    /// Данные волны для снимка очереди: по одному на трек окна `range`.
    pub(super) fn wave_snapshot(
        &self,
        range: std::ops::Range<usize>,
    ) -> Option<queue_store::WaveState> {
        let items = self
            .wave
            .items
            .get(range)?
            .iter()
            .map(|meta| queue_store::WaveItem {
                session: meta.session.clone(),
                batch_id: meta.batch_id.clone(),
                from: meta.from.clone(),
                liked: meta.liked,
                hue: meta.hue,
                colors: meta.colors.clone(),
            })
            .collect();
        Some(queue_store::WaveState {
            items,
            repeat_one: self.wave.repeat_one,
            seed: self.wave.seed.as_ref().map(|seed| queue_store::WaveSeed {
                id: seed.id.clone(),
                title: seed.title.clone(),
            }),
        })
    }

    /// Волна из снимка прошлого запуска: очередь уже стоит (`tracks` — её
    /// треки), здесь данные треков и сессия. Сессия продолжается; если
    /// сервер её не знает, при догрузке начнётся новая с теми же настройками
    /// (`Expired` в [`Msg::Fetched`]). Звука и событий здесь нет.
    pub(super) fn wave_restore(&mut self, state: queue_store::WaveState, tracks: &[Track]) {
        self.wave.items = state
            .items
            .into_iter()
            .map(|item| Meta {
                session: item.session,
                batch_id: item.batch_id,
                from: item.from,
                liked: item.liked,
                hue: item.hue,
                colors: item.colors,
            })
            .collect();
        self.wave.seen = Seen::default();
        // Метку «нравится» из снимка в сердца не переносим: она могла
        // устареть, а «Мне нравится» придёт с сервера.
        for track in tracks {
            self.wave.seen.insert(&track.id);
        }
        self.wave.session = self.wave.items.last().map(|meta| meta.session.clone());
        self.wave.phase = Phase::Idle;
        self.wave.fetching = false;
        self.wave.renewed = false;
        self.wave.empty_streak = 0;
        self.wave.blocked = false;
        self.wave.waiting = false;
        self.wave.resume_at = 0;
        self.wave.repeat_one = state.repeat_one;
        self.wave.seed = state.seed.map(|seed| TrackSeed {
            id: seed.id,
            title: seed.title,
        });
        self.wave.tracker = Tracker::default();
    }

    /// Порция пришла (из догрузки или из новой сессии).
    fn wave_take(&mut self, batch: &WaveBatch) -> Option<Effect> {
        let fresh = take_fresh(&mut self.wave.seen, batch);
        self.wave.session = Some(batch.session.clone());
        if fresh.is_empty() {
            self.wave.empty_streak = self.wave.empty_streak.saturating_add(1);
            if self.wave.empty_streak > MAX_EMPTY {
                self.wave.blocked = true;
                self.wave.waiting = false;
                return Some(Effect::Toast(
                    "Волна пока не нашла новых треков. Попробуйте позже.".to_owned(),
                ));
            }
            // Пустая порция: `wave_pump` попросит следующую.
            return None;
        }
        self.wave.empty_streak = 0;
        self.wave_append(fresh);
        if self.wave.waiting {
            self.wave.waiting = false;
            return self.start_toward(self.wave.resume_at, 0.0, true);
        }
        None
    }

    /// Очередь кончилась, а пользователю нужен следующий трек: ждём порцию.
    pub(super) fn wave_exhausted(&mut self) -> Option<Effect> {
        if self.net_off || !self.in_wave() {
            return None;
        }
        self.wave_leave(Leave::Skip);
        self.send(crate::player::Command::Stop);
        self.halt();
        self.player.set_position(0.0);
        self.wave.resume_at = self.queue.as_ref().map_or(0, |queue| queue.tracks.len());
        self.wave.waiting = true;
        self.wave.blocked = false;
        self.wave.empty_streak = 0;
        None
    }

    fn wave_fetch_failed(&mut self, failure: &Failure) -> Option<Effect> {
        self.wave.fetching = false;
        self.wave.blocked = true;
        self.wave.waiting = false;
        if failure.kind == FailureKind::Unauthorized {
            return Some(Effect::Relogin);
        }
        Some(Effect::Toast(sentence(&format!(
            "Не удалось загрузить продолжение волны: {}",
            failure.text
        ))))
    }

    fn wave_event_radio_started(&mut self, batch: &WaveBatch) {
        self.wave.feedback.push(Pending {
            session: batch.session.clone(),
            batch_id: batch.batch_id.clone(),
            from: batch.from.clone(),
            event: WaveEvent::RadioStarted,
        });
    }

    fn wave_new_session(&mut self) -> Option<Task<Message>> {
        let http = self.http.clone()?;
        let token = self.token.clone();
        let serial = self.wave.serial;
        let seeds = session_seeds(self.wave.seed.as_ref(), &self.wave.settings);
        Some(Task::perform(
            async move { start_wave_seeds(&http, &token.access_token, &seeds).await },
            move |result| Message::Wave(Msg::Renewed(serial, result.map_err(Failure::from))),
        ))
    }

    // ---------------------------------------------------------- сообщения

    pub(super) fn wave_update(&mut self, msg: Msg) -> (Task<Message>, Option<Effect>) {
        match msg {
            Msg::Start => {
                // Обычный запуск: «по треку» кончается, и ещё не пришедший
                // ответ с ним отменяется номером сессии.
                if self.wave.seed.take().is_some() && matches!(self.wave.phase, Phase::Starting) {
                    self.wave.phase = Phase::Idle;
                }
                self.wave_start()
            }
            Msg::Menu => {
                let open = !self.wave.menu.value();
                self.wave.menu.go_mut(open, Instant::now());
                (
                    if open {
                        self.wave_load_stations()
                    } else {
                        Task::none()
                    },
                    None,
                )
            }
            Msg::CloseMenu => {
                self.close_wave_menu();
                (Task::none(), None)
            }
            Msg::Stations(result) => {
                match result {
                    Ok(list) => self.wave.stations = Stations::Ready(list),
                    Err(failure) if failure.kind == FailureKind::Unauthorized => {
                        self.wave.stations = Stations::Idle;
                        return (Task::none(), Some(Effect::Relogin));
                    }
                    // Занятий нет: раздел скрыт, остальное меню работает.
                    Err(_) => self.wave.stations = Stations::Failed,
                }
                (Task::none(), None)
            }
            Msg::Pick(pick) => self.wave_pick(pick),
            Msg::Started(serial, result) => {
                if serial != self.wave.serial {
                    return (Task::none(), None);
                }
                (Task::none(), self.wave_started(result))
            }
            Msg::Fetched(serial, result) => {
                if serial != self.wave.serial {
                    return (Task::none(), None);
                }
                self.wave.fetching = false;
                if !self.in_wave() {
                    return (Task::none(), None);
                }
                match result {
                    Ok(WaveTracks::Batch(batch)) => {
                        self.wave.renewed = false;
                        (Task::none(), self.wave_take(&batch))
                    }
                    Ok(WaveTracks::Expired) if self.wave.renewed => {
                        self.wave.blocked = true;
                        self.wave.waiting = false;
                        let toast = Effect::Toast(
                            "Сеанс волны истёк. Запустите «Мою волну» заново.".to_owned(),
                        );
                        (Task::none(), Some(toast))
                    }
                    Ok(WaveTracks::Expired) => match self.wave_new_session() {
                        Some(task) => {
                            self.wave.renewed = true;
                            self.wave.fetching = true;
                            (task, None)
                        }
                        None => (Task::none(), None),
                    },
                    Err(failure) => (Task::none(), self.wave_fetch_failed(&failure)),
                }
            }
            Msg::Renewed(serial, result) => {
                if serial != self.wave.serial {
                    return (Task::none(), None);
                }
                self.wave.fetching = false;
                if !self.in_wave() {
                    return (Task::none(), None);
                }
                match result {
                    Ok(batch) => {
                        self.wave.renewed = false;
                        self.wave_event_radio_started(&batch);
                        (Task::none(), self.wave_take(&batch))
                    }
                    Err(failure) => (Task::none(), self.wave_fetch_failed(&failure)),
                }
            }
            Msg::Retry => {
                if self.in_wave() {
                    (Task::none(), self.wave_exhausted())
                } else {
                    self.wave_start()
                }
            }
            Msg::Dislike => self.wave_dislike(),
            Msg::DislikeDone(result) => {
                let effect = match result {
                    Ok(()) => None,
                    Err(failure) if failure.kind == FailureKind::Unauthorized => {
                        Some(Effect::Relogin)
                    }
                    Err(failure) => Some(Effect::Toast(sentence(&format!(
                        "Не удалось поставить «Не нравится»: {}",
                        failure.text
                    )))),
                };
                (Task::none(), effect)
            }
            Msg::FeedbackDone => {
                self.wave.feedback.done();
                (Task::none(), None)
            }
        }
    }

    /// Новая сессия «Моей волны».
    fn wave_start(&mut self) -> (Task<Message>, Option<Effect>) {
        if self.net_off {
            let toast = Effect::Toast("Нет сети: волна недоступна".to_owned());
            return (Task::none(), Some(toast));
        }
        if matches!(self.wave.phase, Phase::Starting) {
            return (Task::none(), None);
        }
        let Some(http) = self.http.clone() else {
            let toast = Effect::Toast(sentence("не удалось подготовить сетевое соединение"));
            return (Task::none(), Some(toast));
        };
        self.wave.phase = Phase::Starting;
        self.wave.serial = self.wave.serial.wrapping_add(1);
        self.wave.fetching = false;
        let token = self.token.clone();
        let serial = self.wave.serial;
        let seeds = session_seeds(self.wave.seed.as_ref(), &self.wave.settings);
        let task = Task::perform(
            async move { start_wave_seeds(&http, &token.access_token, &seeds).await },
            move |result| Message::Wave(Msg::Started(serial, result.map_err(Failure::from))),
        );
        (task, None)
    }

    /// «Моя волна по треку»: новая сессия с seed `track:{id}`. Идёт прежний
    /// запуск — он отменяется номером сессии. Настройки волны не меняются.
    pub(super) fn wave_start_track(&mut self, track: &Track) -> (Task<Message>, Option<Effect>) {
        let Some(id) = track
            .id
            .split(':')
            .next()
            .filter(|id| api::track_seed(id).is_some())
        else {
            let toast = Effect::Toast("Для этого трека «Моя волна» недоступна".to_owned());
            return (Task::none(), Some(toast));
        };
        self.wave.seed = Some(TrackSeed {
            id: id.to_owned(),
            title: self.shown(track).display_title(),
        });
        if matches!(self.wave.phase, Phase::Starting) {
            self.wave.phase = Phase::Idle;
        }
        self.wave_start()
    }

    /// Для плагина Steam Deck: запускается ли волна и чем кончился запуск,
    /// если неудачей. Пока волна играет, прежней ошибки на экране нет.
    pub(super) fn wave_start_state(&self) -> (bool, Option<String>) {
        let error = match &self.wave.phase {
            _ if self.in_wave() => None,
            Phase::Failed(failure) => Some(format!("Не удалось запустить волну: {}", failure.text)),
            Phase::Empty => Some("Волна пока не нашла треков. Попробуйте позже.".to_owned()),
            Phase::Idle | Phase::Starting => None,
        };
        (matches!(self.wave.phase, Phase::Starting), error)
    }

    /// Подпись волны для таблетки.
    pub(super) fn wave_label(&self) -> String {
        wave_caption(self.wave.seed.as_ref(), &self.wave.settings)
    }

    /// В очередь волны под номером `at` вставили `track`: данные рядом с
    /// очередью, чтобы они не разошлись. Данные берутся у играющего трека
    /// (та же сессия), порция пустая — событий о треке нет. Повтор из
    /// сервера этот трек больше не пришлёт.
    pub(super) fn wave_inserted(&mut self, at: usize, track: &Track) {
        let current = self.queue.as_ref().map_or(0, |queue| queue.current);
        let mut meta = self
            .wave
            .items
            .get(current)
            .or_else(|| self.wave.items.last())
            .cloned()
            .unwrap_or_else(|| Meta {
                session: self.wave.session.clone().unwrap_or_default(),
                batch_id: String::new(),
                from: None,
                liked: false,
                hue: None,
                colors: None,
            });
        meta.batch_id = String::new();
        meta.from = None;
        meta.hue = None;
        meta.colors = None;
        meta.liked = self.liked.contains(&track.id);
        let at = at.min(self.wave.items.len());
        self.wave.items.insert(at, meta);
        self.wave.seen.insert(&track.id);
    }

    /// Занятия для меню: заранее при запуске окна (чтобы первое открытие
    /// меню было сразу в полный размер) и снова при открытии, если прошлый
    /// запрос не удался.
    pub(super) fn wave_load_stations(&mut self) -> Task<Message> {
        if !matches!(self.wave.stations, Stations::Idle | Stations::Failed) {
            return Task::none();
        }
        let Some(http) = self.http.clone() else {
            self.wave.stations = Stations::Failed;
            return Task::none();
        };
        self.wave.stations = Stations::Loading;
        let token = self.token.clone();
        Task::perform(
            async move { fetch_activities(&http, &token.access_token).await },
            |result| Message::Wave(Msg::Stations(result.map_err(Failure::from))),
        )
    }

    /// Выбор в меню: смена любой настройки — новая сессия волны, она сразу
    /// запускается. Выбор запоминается в `config.toml` (эффект), в аккаунт не
    /// пишется.
    fn wave_pick(&mut self, pick: Pick) -> (Task<Message>, Option<Effect>) {
        let next = picked(&self.wave.settings, pick);
        // Волна по треку сменяется обычной и при тех же настройках.
        if next == self.wave.settings && self.wave.seed.is_none() {
            return (Task::none(), None);
        }
        self.wave.settings = next.clone();
        self.wave.seed = None;
        // Прежний запуск (если ещё идёт) отменяется номером сессии.
        if matches!(self.wave.phase, Phase::Starting) {
            self.wave.phase = Phase::Idle;
        }
        let (task, _) = self.wave_start();
        (task, Some(Effect::WaveSettings(next)))
    }

    /// Настройки волны из `config.toml`.
    pub fn set_wave_settings(&mut self, settings: WaveSettings) {
        self.wave.settings = settings;
    }

    /// Esc или щелчок вне меню. `false` — оно и не было открыто.
    pub fn close_wave_menu(&mut self) -> bool {
        let open = self.wave.menu.value();
        if open {
            self.wave.menu.go_mut(false, Instant::now());
        }
        open
    }

    /// Меню движется: ему нужны кадры.
    pub fn wave_menu_running(&self, now: Instant) -> bool {
        self.wave.menu.is_animating(now)
    }

    fn wave_started(&mut self, result: Result<WaveBatch, Failure>) -> Option<Effect> {
        let batch = match result {
            Ok(batch) => batch,
            Err(failure) if failure.kind == FailureKind::Unauthorized => {
                self.wave.phase = Phase::Idle;
                return Some(Effect::Relogin);
            }
            Err(failure) => {
                self.wave.phase = Phase::Failed(failure);
                return None;
            }
        };
        // Данные прежней сессии не нужны; события, что ещё не ушли, остаются.
        self.wave.seen = Seen::default();
        self.wave.items.clear();
        let fresh = take_fresh(&mut self.wave.seen, &batch);
        if fresh.is_empty() {
            self.wave.phase = Phase::Empty;
            return None;
        }
        self.wave.phase = Phase::Idle;
        self.wave.session = Some(batch.session.clone());
        self.wave.renewed = false;
        self.wave.empty_streak = 0;
        self.wave.blocked = false;
        self.wave.waiting = false;
        self.wave.repeat_one = false;
        self.wave.resume_at = 0;
        self.wave_event_radio_started(&batch);
        self.queue = Some(Queue::new(ListKey::Wave, Arc::new(Vec::new()), 0));
        self.wave_append(fresh);
        self.chosen = None;
        self.player.skipped = 0;
        self.start(0, 0.0)
    }

    /// «Не нравится»: `skip`, запись в аккаунт (настоящему треку, не
    /// подмене) и следующий трек. Запись в аккаунт — решение пользователя:
    /// он сам нажал кнопку.
    fn wave_dislike(&mut self) -> (Task<Message>, Option<Effect>) {
        if !self.in_wave() {
            return (Task::none(), None);
        }
        let Some(track) = self.current().cloned() else {
            return (Task::none(), None);
        };
        self.wave_leave(Leave::Skip);
        // Сервер сам снимает «Нравится» при «Не нравится».
        if self.liked.contains(&track.id) {
            self.set_liked(&track, false);
        }
        let task = match self.http.clone() {
            Some(http) => {
                let token = self.token.clone();
                let uid = self.status.account().uid;
                let ids = vec![track.id.clone()];
                Task::perform(
                    async move {
                        api::add_disliked_tracks(&http, &token.access_token, uid, &ids)
                            .await
                            .map_err(Failure::from)
                    },
                    |result| Message::Wave(Msg::DislikeDone(result)),
                )
            }
            None => Task::none(),
        };
        self.player.skipped = 0;
        let index = self.queue.as_ref().map_or(0, |queue| queue.current);
        let effect = self.step(index, true);
        (task, effect)
    }

    // ------------------------------------------------------------ вид

    /// Экран «Моя волна».
    pub(super) fn wave_view<'a>(
        &'a self,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
    ) -> Element<'a, App> {
        if self.net_off {
            return self.nonet_wave();
        }
        let screen = self.wave_screen();
        let playing = screen != Screen::Start;
        let body = if playing {
            iced::widget::responsive(move |size| {
                self.wave_playing(covers, turn, now, screen == Screen::Foreign, size)
            })
            .into()
        } else {
            match &self.wave.phase {
                Phase::Idle => self.wave_idle(now),
                Phase::Starting => center(
                    column![
                        spinner(40.0, self.wave_color(now), turn),
                        theme::line("Загружаем волну…", Style::Body, theme::text_secondary()),
                    ]
                    .spacing(14)
                    .align_x(Alignment::Center),
                )
                .into(),
                Phase::Failed(failure) => wave_problem(
                    "Не удалось запустить волну",
                    failure.text.clone(),
                    self.wave.seed.is_some(),
                ),
                Phase::Empty => wave_problem(
                    "Волна пока не нашла треков",
                    "Попробуйте позже.".to_owned(),
                    self.wave.seed.is_some(),
                ),
            }
        };
        let backdrop = visualizer::backdrop(
            self.wave_color(now),
            super::PAGE_RADIUS,
            self.wave.flow.elapsed.as_secs_f32(),
            self.wave.flow.pulse,
        );
        let mut layers = stack![backdrop, body];
        // Полноэкранный плеер: значок в правом верхнем углу.
        if playing {
            layers = layers.push(
                container(widgets::with_tooltip(
                    on_backdrop(Icon::Expand, 20.0, Lib(Message::Fullscreen(true))),
                    "Полноэкранный плеер",
                    iced::widget::tooltip::Position::Left,
                ))
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding(HEAD_INSET),
            );
        }
        layers.into()
    }

    /// Волна не запущена: большая кнопка и кольца, что медленно пульсируют.
    fn wave_idle<'a>(&'a self, now: Instant) -> Element<'a, App> {
        let seconds = now
            .saturating_duration_since(self.wave.started)
            .as_secs_f32();
        let accent = self.wave_color(now);
        let ring = move |size: f32, shift: f32, alpha: f32| -> Element<'a, App> {
            let wave =
                0.5 - 0.5 * (std::f32::consts::TAU * (seconds / PULSE_SECONDS + shift)).cos();
            let side = size * (1.0 + PULSE_SCALE * wave);
            center(
                container(Space::new())
                    .width(side)
                    .height(side)
                    .style(move |_| container::Style {
                        background: Some(theme::alpha(accent, alpha).into()),
                        border: Border::default().rounded(side / 2.0),
                        ..container::Style::default()
                    }),
            )
            .into()
        };
        let (fill, caption) = theme::fill_of(accent);
        let play = button(center(icon(Icon::PlayFilled, 40.0, caption)))
            .width(96)
            .height(96)
            .padding(0)
            .style(move |_, status| button::Style {
                background: Some(
                    match status {
                        button::Status::Hovered => theme::mix(fill, Color::WHITE, 0.1),
                        button::Status::Pressed => theme::mix(fill, Color::BLACK, 0.14),
                        _ => fill,
                    }
                    .into(),
                ),
                border: Border::default().rounded(48.0),
                ..button::Style::default()
            })
            .on_press(Lib(Message::Wave(Msg::Start)));
        let rings = container(stack![
            ring(280.0, 0.5, 0.05),
            ring(220.0, 0.25, 0.08),
            ring(160.0, 0.0, 0.14),
            center(mouse_pointer(play)),
        ])
        .width(300)
        .height(300);
        center(
            column![
                rings,
                theme::line("Моя волна", Style::Display, theme::text_primary()),
                theme::label(
                    "Бесконечный поток музыки под ваш вкус. «Нравится» и «Не нравится» настраивают его на ходу.",
                    Style::Body,
                    theme::text_secondary(),
                )
                .center()
                .width(420),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .into()
    }

    /// Волна играет: обложка, название, кнопки, «Далее».
    /// `foreign` — играет не волна: сверху таблетка источника и крестик,
    /// кнопки как в плеере снизу для обычной очереди.
    fn wave_playing<'a>(
        &'a self,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
        foreign: bool,
        size: iced::Size,
    ) -> Element<'a, App> {
        let side = cover_side(size);
        let radius = COVER_RADIUS;
        let narrow = size.width <= super::NARROW_PAGE;
        let text_width = (size.width - 40.0).clamp(1.0, TEXT_WIDTH + 160.0);
        let Some(queue) = &self.queue else {
            return Space::new().into();
        };
        let (Some(original), Some(track)) = (self.current(), self.current_shown()) else {
            return Space::new().into();
        };
        let exhausted = queue.current + 1 >= queue.tracks.len();
        // Очередь кончилась и догрузка не удалась: волна встала.
        if !foreign && self.wave.blocked && exhausted && !self.player.loaded && !self.wave.waiting {
            return wave_problem(
                "Волна прервалась",
                "Не удалось получить продолжение. Проверьте соединение.".to_owned(),
                self.wave.seed.is_some(),
            );
        }
        // Обложка: сначала маленькая, большая проявляется поверх неё.
        let base = crossfade_cover(
            covers,
            track,
            self.motion.cover_from.as_ref(),
            super::anim::progress(&self.motion.cover_fade, now),
            side,
            radius,
        );
        let cover: Element<'a, App> = match covers.big(track.cover_uri.as_deref(), now) {
            Some((big, opacity)) if opacity >= 1.0 => {
                widgets::picture(&big.cover, side, radius, 1.0)
            }
            Some((big, opacity)) => {
                stack![base, widgets::picture(&big.cover, side, radius, opacity)].into()
            }
            None => base,
        };
        // Щелчок по обложке открывает полноэкранный плеер; при наведении
        // проступает значок «развернуть», как в плеере снизу.
        let glyph: Element<'a, App> = icon(Icon::Expand, 24.0, Color::WHITE).into();
        let badge = container(center(glyph))
            .width(side)
            .height(side)
            .style(move |_| container::Style {
                background: Some(theme::alpha(Color::BLACK, 0.5).into()),
                border: Border::default().rounded(radius),
                ..container::Style::default()
            });
        let cover: Element<'a, App> = iced::widget::mouse_area(widgets::with_tooltip(
            super::anim::hover_reveal(cover, badge),
            "Полноэкранный плеер",
            iced::widget::tooltip::Position::Top,
        ))
        .interaction(mouse::Interaction::Pointer)
        .on_press(Lib(Message::Fullscreen(true)))
        .into();
        let art = container(cover).style(move |_| container::Style {
            border: Border::default().rounded(radius),
            shadow: widgets::cover_shadow(),
            ..container::Style::default()
        });
        // На паузе обложка чуть отходит назад.
        let rest = 1.0 - anim::progress(&self.motion.playing, now);
        let art = anim::motion(art).scale(1.0 - COVER_REST * rest);

        // Метки трека: без них строки под исполнителем нет вовсе.
        let (ai, replaced) = (self.ai_track(original), self.replaced(original));
        let tags = (ai || replaced).then(|| {
            container(
                row![]
                    .push(ai.then(|| plugins::tag("ИИ", theme::error())))
                    .push(replaced.then(|| plugins::tag("Замена", theme::accent_text())))
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([4, 0])
        });
        let artists: Element<'a, App> = if track.artists.iter().any(|artist| artist.id.is_some()) {
            container(browse::artist_links(
                &track.artists,
                Style::Subhead,
                theme::text_secondary(),
            ))
            .width(text_width)
            .align_x(Alignment::Center)
            .clip(true)
            .into()
        } else {
            container(
                marquee(
                    track.artists_text(),
                    Style::Subhead,
                    theme::text_secondary(),
                )
                .centered(),
            )
            .width(text_width)
            .into()
        };
        let liked = self.liked.contains(&original.id);
        // Тот же ряд, что в плеере снизу: по три кнопки с каждой стороны, и
        // пауза ровно под серединой обложки.
        let side_of_button = if narrow { 38.0 } else { 44.0 };
        let control = |name: Icon, active: bool, on_press: Option<App>| {
            widgets::icon_button_sized(name, side_of_button, 20.0, active, on_press)
        };
        let mut buttons = row![]
            .spacing(if narrow { 2 } else { 10 })
            .align_y(Alignment::Center);
        buttons = if foreign {
            // Как в плеере снизу вне волны: «Не нравится» не работает.
            buttons
                .push(control(Icon::Dislike, false, None))
                .push(control(
                    Icon::Shuffle,
                    self.player.shuffle,
                    Some(Lib(Message::ToggleShuffle)),
                ))
        } else {
            buttons
                .push(widgets::with_tooltip(
                    control(Icon::Dislike, false, Some(Lib(Message::Wave(Msg::Dislike)))),
                    "Не нравится: пропустить трек",
                    iced::widget::tooltip::Position::Top,
                ))
                .push(widgets::with_tooltip(
                    control(Icon::Shuffle, false, None),
                    "В «Моей волне» перемешивания нет",
                    iced::widget::tooltip::Position::Top,
                ))
        };
        let repeat_one = if foreign {
            self.repeat_one()
        } else {
            self.wave.repeat_one
        };
        let repeat_on = if foreign {
            self.player.repeat != super::Repeat::Off
        } else {
            repeat_one
        };
        let repeat_icon = if repeat_one {
            Icon::RepeatOne
        } else {
            Icon::Repeat
        };
        // Play здесь без заливки: цвет волны уже вокруг, второе яркое пятно
        // спорило бы с обложкой.
        let play = button(center(self.play_glyph(26.0, theme::accent_text(), now)))
            .width(48)
            .height(48)
            .padding(0)
            .style(|_, status| button::Style {
                background: match status {
                    button::Status::Pressed => Some(theme::tint(widgets::TINT_PRESSED).into()),
                    _ => None,
                },
                border: Border::default().rounded(widgets::ROUND),
                ..button::Style::default()
            })
            .on_press(Lib(Message::TogglePlay));
        let play = anim::hover_fill(
            play,
            theme::tint(0.0),
            theme::tint(widgets::TINT_HOVER),
            widgets::ROUND,
        );
        let squeeze = (std::f32::consts::PI * anim::progress(&self.motion.pulse, now)).sin();
        let play = anim::motion(play).scale(1.0 - 0.1 * squeeze);
        let buttons = buttons.extend([
            control(
                Icon::PreviousFilled,
                false,
                // В волне назад можно, только если в ней уже что-то играло.
                (foreign || queue.current > 0).then_some(Lib(Message::Previous)),
            ),
            play.into(),
            control(Icon::NextFilled, false, Some(Lib(Message::Next))),
            widgets::with_tooltip(
                control(repeat_icon, repeat_on, Some(Lib(Message::CycleRepeat))),
                if foreign {
                    "Повтор"
                } else {
                    "Повторять трек"
                },
                iced::widget::tooltip::Position::Top,
            ),
            control(
                if liked {
                    Icon::HeartFilled
                } else {
                    Icon::Heart
                },
                liked,
                Some(Lib(Message::ToggleLike(original.clone()))),
            ),
        ]);

        // Качество потока — последней строкой. Место под неё есть всегда, даже
        // пока качества не знаем: ничего не прыгает.
        let quality =
            container(row![].push(self.player.stream.map(|info| quality_badge(info, true))))
                .center_y(20);
        // Над ней — что дальше.
        let next: Option<Element<'a, App>> = if foreign {
            None
        } else if self.wave.waiting {
            Some(widgets::waiting("Загружаем волну…".to_owned(), turn))
        } else {
            let text = match queue.tracks.get(queue.current + 1) {
                Some(next) => {
                    let next = self.shown(next);
                    format!("Далее: {} — {}", next.display_title(), next.artists_text())
                }
                None if self.wave.blocked => "Далее: пока неизвестно".to_owned(),
                None => "Далее: загружаем…".to_owned(),
            };
            Some(theme::line(text, Style::Secondary, theme::text_secondary()).into())
        };
        let next = next.map(|next| container(next).center_y(20).max_width(text_width));
        let title_style = if narrow {
            Style::Title
        } else if size.height < 600.0 {
            Style::Display
        } else {
            Style::Hero
        };
        // Длинное название прокручивается, как в плеере снизу.
        let title = container(
            marquee(track.display_title(), title_style, theme::text_primary()).centered(),
        )
        .width(text_width);
        // Над названием: «Моя волна» или (чужая очередь, волна по треку)
        // таблетка источника и крестик, что запускает обычную волну.
        let close = if foreign {
            let label = if self.wave.source.is_empty() {
                "Очередь"
            } else {
                self.wave.source.as_str()
            };
            Some((label.to_owned(), "Запустить «Мою волну»"))
        } else if self.wave.seed.is_some() {
            Some((self.wave_label(), PLAIN_WAVE))
        } else {
            None
        };
        // Справа в том же ряду кнопка полного экрана: длинное название
        // источника до неё не доходит.
        let room = (size.width - 2.0 * (HEAD_INSET + 48.0) - 42.0 - PILL_CHROME).clamp(40.0, 360.0);
        // Таблетка открывает то же меню, что и у волны: выбор запускает волну
        // с этими настройками.
        let menu = Some(Lib(Message::Wave(Msg::Menu)));
        let head: Element<'a, App> = if let Some((label, tip)) = close {
            row![
                source_pill(label, room, menu),
                widgets::with_tooltip(
                    on_backdrop(Icon::Close, 18.0, Lib(Message::Wave(Msg::Start))),
                    tip,
                    iced::widget::tooltip::Position::Right,
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            source_pill(self.wave_label(), room, menu)
        };
        let (title_inset, artist_inset) = (text_inset(title_style), text_inset(Style::Subhead));
        // Качество стоит под «Далее», а вне волны — сразу под кнопками.
        let over_quality = if next.is_some() {
            NEXT_INSET
        } else {
            PLAY_INSET
        };
        let details = center(
            column![
                art,
                breath(size.height, GAP, 0.0, title_inset),
                title,
                breath(size.height, GAP_TEXT, title_inset, artist_inset),
                artists,
            ]
            .push(tags)
            .push(breath(size.height, GAP, artist_inset, PLAY_INSET))
            .push(buttons)
            .push(
                next.is_some()
                    .then(|| breath(size.height, GAP_FOOT, PLAY_INSET, NEXT_INSET)),
            )
            .push(next)
            .push(breath(size.height, GAP_FOOT, over_quality, QUALITY_INSET))
            .push(quality)
            .align_x(Alignment::Center),
        );
        // Кнопка не меняет положение из-за высоты обложки и меток трека.
        let mut layers = stack![column![
            Space::new().height(HEAD_INSET + HEAD_HEIGHT),
            details
        ]];
        // Под открытыми настройками приглушаем всю страницу, кроме кнопки:
        // край затемнения совпадает с краем фона.
        let shade = anim::Popover::at(&self.wave.menu, now).fade;
        if shade > 0.0 {
            layers = layers.push(widgets::block(
                Length::Fill,
                Length::Fill,
                theme::alpha(theme::bg(), 0.58 * shade),
                super::PAGE_RADIUS,
            ));
        }
        layers
            .push(
                container(head)
                    .center_x(Length::Fill)
                    .padding(iced::Padding::default().top(HEAD_INSET)),
            )
            .into()
    }
}

/// Всё в таблетке источника, кроме подписи: значки, промежутки и поля.
const PILL_CHROME: f32 = 12.0 + 16.0 + 8.0 + 8.0 + 16.0 + 10.0;

/// Непрозрачность подложки у кнопок поверх фона волны.
const PLATE: f32 = 0.4;
const PLATE_HOVER: f32 = 0.7;

/// Кнопка со значком поверх фона волны: с подложкой цвета страницы, иначе на
/// ярком фоне значок теряется.
fn on_backdrop<'a>(name: Icon, glyph: f32, on_press: App) -> Element<'a, App> {
    let button = button(center(icon(name, glyph, theme::text_primary())))
        .width(HEAD_HEIGHT)
        .height(HEAD_HEIGHT)
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press(on_press);
    anim::hover_fill(
        button,
        theme::alpha(theme::surface_1(), PLATE),
        theme::alpha(theme::surface_1(), PLATE_HOVER),
        widgets::RADIUS_M,
    )
    .into()
}

/// Таблетка источника над названием: подпись не шире `room` и ⌄. `on_press` —
/// меню настроек волны; без него таблетка не нажимается, без наведения и
/// курсора-руки.
fn source_pill<'a>(label: String, room: f32, on_press: Option<App>) -> Element<'a, App> {
    const REST: f32 = 0.62;
    const HOVER: f32 = 0.82;
    // Одно целое: подпись и шеврон в одном ряду, у шеврона ни подложки, ни
    // своей кнопки.
    let content = row![
        icon(Icon::Wave, 16.0, theme::text_primary()),
        container(theme::line(label, Style::BodyStrong, theme::text_primary()))
            .max_width(room)
            .clip(true),
        icon(Icon::ChevronDown, 16.0, theme::text_primary()),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let content = container(content)
        .height(HEAD_HEIGHT)
        .center_y(HEAD_HEIGHT)
        .padding(iced::Padding::default().left(12).right(10));
    let plate = |share: f32| theme::alpha(theme::surface_1(), share);
    match on_press {
        Some(message) => mouse_pointer(anim::hover_fill(
            button(content)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(message),
            plate(REST),
            plate(HOVER),
            widgets::RADIUS_M,
        )),
        None => anim::hover_fill(content, plate(REST), plate(REST), widgets::RADIUS_M).into(),
    }
}

impl Library {
    /// Меню под кнопкой источника. В узкой панели смещаем его внутрь
    /// окна, чтобы настройки оставались доступны и с открытой очередью.
    pub fn wave_menu(
        &self,
        now: Instant,
        window: iced::Size,
        moment: &Moment,
    ) -> Option<Element<'_, App>> {
        let frame = anim::Popover::at(&self.wave.menu, now);
        if !frame.visible() || self.section != Section::Wave || !self.stack.is_empty() {
            return None;
        }
        let settings = &self.wave.settings;
        let pick = |pick: Pick| Lib(Message::Wave(Msg::Pick(pick)));
        let header = row![
            container(theme::line(
                "Настройки волны",
                Style::Headline,
                theme::text_primary()
            ))
            .width(Length::Fill),
            widgets::icon_button(
                Icon::Close,
                Size::S,
                false,
                Some(Lib(Message::Wave(Msg::CloseMenu)))
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let (left, top, width, height) =
            menu_bounds(window, moment.sidebar + self.panel_width / 2.0, moment.top);
        let room = width - 2.0 * MENU_PAD;
        let mut groups = column![].spacing(16);
        // Занятия — только если список получен.
        if let Stations::Ready(activities) = &self.wave.stations
            && !activities.is_empty()
        {
            let chosen = settings.activity.as_ref();
            // Выбранное раньше занятие сервис мог убрать из списка: показываем
            // его, пока выбор не сменят, — волна ведь играет по нему.
            let gone = chosen.filter(|chosen| activities.iter().all(|a| a.tag != chosen.tag));
            let mut pills = vec![(
                "Любое".to_owned(),
                chosen.is_none(),
                pick(Pick::Activity(None)),
            )];
            for activity in activities.iter().chain(gone) {
                pills.push((
                    activity.name.clone(),
                    chosen.is_some_and(|chosen| chosen.tag == activity.tag),
                    pick(Pick::Activity(Some(activity.clone()))),
                ));
            }
            groups = groups.push(group("Занятие", pills, room));
        } else if matches!(self.wave.stations, Stations::Loading) {
            // Список ещё едет: место под него занято сразу, чтобы меню не
            // вырастало у пользователя на глазах.
            groups = groups.push(placeholder_group("Занятие", room));
        }
        groups = groups
            .push(group(
                "Характер",
                choices(
                    "По умолчанию",
                    settings.diversity,
                    Diversity::ALL,
                    Diversity::title,
                    |value| pick(Pick::Diversity(value)),
                ),
                room,
            ))
            .push(group(
                "Настроение",
                choices(
                    "Любое",
                    settings.mood,
                    Mood::ALL,
                    Mood::title,
                    |value| pick(Pick::Mood(value)),
                ),
                room,
            ))
            .push(group(
                "Язык",
                choices(
                    "Любой",
                    settings.language,
                    Language::ALL,
                    Language::title,
                    |value| pick(Pick::Language(value)),
                ),
                room,
            ));
        let reset = widgets::action(
            Kind::Secondary,
            Some(Icon::Retry),
            "Сбросить",
            (!settings.is_default()).then(|| pick(Pick::Reset)),
        );
        let footer = row![
            container(theme::label(
                "Выбор сразу запускает новую волну",
                Style::Caption,
                theme::text_tertiary(),
            ))
            .width(Length::Fill),
            reset,
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        // Поля у каждой части свои: полоса прокрутки ложится в правое поле, и
        // строки таблеток кончаются там же, где заголовок и «Сбросить».
        let inset = |part: Element<'static, App>| container(part).padding([0.0, MENU_PAD]);
        let groups = scroll::smooth(
            iced::widget::scrollable(container(groups).padding([0.0, MENU_PAD]))
                .width(Length::Fill)
                .direction(scroll::bar(scroll::EDGE))
                .style(scroll::thin),
        );
        let content = column![inset(header.into()), groups, inset(footer.into())].spacing(12);
        let card = container(content)
            .width(width)
            .max_height(height)
            .padding([12, 0])
            .style(|_| widgets::menu_card());
        let card = anim::motion(iced::widget::opaque(card))
            .fade(frame.fade)
            .offset(0.0, -7.0 * (1.0 - frame.motion));
        let placed = container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding::default().top(top).left(left));
        if !self.wave.menu.value() {
            return Some(
                stack![
                    placed,
                    iced::widget::opaque(Space::new().width(Length::Fill).height(Length::Fill))
                ]
                .into(),
            );
        }
        Some(iced::widget::opaque(
            iced::widget::mouse_area(placed).on_press(Lib(Message::Wave(Msg::CloseMenu))),
        ))
    }
}

/// Отступ таблетки источника от верха страницы и её высота.
const HEAD_INSET: f32 = 16.0;
const HEAD_HEIGHT: f32 = 36.0;
/// Ширина меню: в неё «Любое» и пять занятий встают одной строкой.
const WAVE_MENU_WIDTH: f32 = 680.0;
/// Поле по бокам меню.
const MENU_PAD: f32 = 16.0;
const WAVE_MENU_MARGIN: f32 = 10.0;

/// `page_top` — отступ страницы от верха окна.
fn menu_bounds(window: iced::Size, center: f32, page_top: f32) -> (f32, f32, f32, f32) {
    let margin = WAVE_MENU_MARGIN;
    let width = (window.width - 2.0 * margin).clamp(1.0, WAVE_MENU_WIDTH);
    let left = (center - width / 2.0).clamp(margin, (window.width - width - margin).max(margin));
    let top = page_top + HEAD_INSET + HEAD_HEIGHT + margin;
    // При большом масштабе оставляем место хотя бы для одной строки выбора.
    let room = (window.height - top - margin).max(1.0);
    let height = (room - super::PLAYER_HEIGHT).max(228.0).min(room);
    (left, top, width, height)
}

/// Таблетка меню: подпись, выбрана ли, что отправить по щелчку.
type Pill = (String, bool, App);

/// Группа таблеток с подписью в ширине `room`.
fn group<'a>(title: &'a str, pills: Vec<Pill>, room: f32) -> Element<'a, App> {
    let chars = pills
        .iter()
        .map(|(caption, ..)| caption.chars().count())
        .max()
        .unwrap_or_default();
    let rows = grid(pills.len(), pill_width(chars), room);
    let cells = pills
        .into_iter()
        .map(|(caption, selected, on_press)| widgets::choice_cell(caption, selected, on_press));
    titled(title, rows, cells)
}

/// Заголовок и строки ячеек: в каждой строке они равной ширины и занимают её
/// целиком, поэтому края у всех групп ровные.
fn titled<'a>(
    title: &'a str,
    rows: Vec<usize>,
    mut cells: impl Iterator<Item = Element<'a, App>>,
) -> Element<'a, App> {
    let mut lines = column![].spacing(PILL_GAP);
    for count in rows {
        lines = lines.push(row(cells.by_ref().take(count)).spacing(PILL_GAP));
    }
    column![
        theme::line(title, Style::Secondary, theme::text_secondary()),
        lines,
    ]
    .spacing(8)
    .into()
}

/// Промежуток между таблетками.
const PILL_GAP: f32 = 6.0;
/// Ширина знака подписи таблетки, с запасом: самая широкая подпись видна
/// целиком.
const PILL_CHAR: f32 = 8.6;

/// Сколько места нужно таблетке с подписью в `chars` знаков.
fn pill_width(chars: usize) -> f32 {
    chars as f32 * PILL_CHAR + 2.0 * f32::from(widgets::CHOICE_CELL_PAD)
}

/// Сколько таблеток в каждой строке, если их `count`, самой широкой нужно
/// `widest`, а места — `room`. Строк как можно меньше, таблетки поделены между
/// ними поровну, с разницей не больше одной.
fn grid(count: usize, widest: f32, room: f32) -> Vec<usize> {
    let fits = |cells: usize| cells as f32 * (widest + PILL_GAP) - PILL_GAP <= room;
    let per_row = (1..=count).rev().find(|&cells| fits(cells)).unwrap_or(1);
    let rows = count.div_ceil(per_row).max(1);
    let (base, extra) = (count / rows, count % rows);
    (0..rows)
        .map(|row| base + usize::from(row < extra))
        .collect()
}

/// Таблетки выбора из `all` и «по умолчанию» первой.
fn choices<T: Copy + PartialEq>(
    none: &str,
    current: Option<T>,
    all: &'static [T],
    title: fn(T) -> &'static str,
    message: impl Fn(Option<T>) -> App,
) -> Vec<Pill> {
    let mut pills = vec![(none.to_owned(), current.is_none(), message(None))];
    for value in all {
        pills.push((
            title(*value).to_owned(),
            current == Some(*value),
            message(Some(*value)),
        ));
    }
    pills
}

/// Сколько таблеток-заглушек в «Занятии», пока список грузится («Любое» и
/// пять занятий, как обычно приходит), и длина самой широкой («Просыпаюсь»).
const PLACEHOLDER_PILLS: usize = 6;
const PLACEHOLDER_CHARS: usize = 10;

/// Группа таблеток-заглушек той же высоты, что [`group`]: неактивные, без
/// подписей.
fn placeholder_group<'a>(title: &'a str, room: f32) -> Element<'a, App> {
    let rows = grid(PLACEHOLDER_PILLS, pill_width(PLACEHOLDER_CHARS), room);
    let cells = std::iter::repeat_with(|| {
        widgets::block(
            Length::Fill,
            widgets::CHOICE,
            theme::surface_3(),
            widgets::CHOICE_RADIUS,
        )
    });
    titled(title, rows, cells)
}

/// Курсор-«рука» над кнопкой.
fn mouse_pointer<'a>(content: impl Into<Element<'a, App>>) -> Element<'a, App> {
    iced::widget::mouse_area(content)
        .interaction(mouse::Interaction::Pointer)
        .into()
}

/// Волна не запустилась или прервалась. У волны по треку (`by_track`) рядом с
/// «Повторить» есть выход к обычной.
fn wave_problem<'a>(title: &'a str, text: String, by_track: bool) -> Element<'a, App> {
    let retry = widgets::action(
        Kind::Primary,
        Some(Icon::Retry),
        "Повторить",
        Some(Lib(Message::Wave(Msg::Retry))),
    );
    let buttons = if by_track {
        row![
            retry,
            widgets::action(
                Kind::Secondary,
                None,
                PLAIN_WAVE,
                Some(Lib(Message::Wave(Msg::Start))),
            ),
        ]
        .spacing(12)
        .into()
    } else {
        retry
    };
    state_block(
        widgets::badge(Icon::Wave, theme::text_secondary(), theme::surface_2()),
        title,
        text,
        buttons,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::WaveTrack;

    /// Занятия просят при запуске окна, а не при первом открытии меню:
    /// иначе первое меню появляется без раздела «Занятие» и вырастает.
    #[test]
    fn stations_are_requested_before_first_menu_open() {
        // Без сетевого клиента запрос не уходит, но попытка была при запуске.
        let library = super::super::tests::test_library();
        assert!(matches!(library.wave.stations, Stations::Failed));

        // С клиентом список уже едет, и открытие меню второй запрос не шлёт.
        let mut library = super::super::tests::test_library();
        library.http = Some(reqwest::Client::new());
        library.wave.stations = Stations::Idle;
        let _ = library.wave_load_stations();
        assert!(matches!(library.wave.stations, Stations::Loading));
        let _ = library.wave_update(Msg::Menu);
        assert!(library.wave.menu.value());
        assert!(matches!(library.wave.stations, Stations::Loading));
    }

    fn track(id: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: Some(format!("Трек {id}")),
            version: None,
            artists: Vec::new(),
            album_id: Some("7".to_owned()),
            album_title: None,
            duration: None,
            available: true,
            cover_uri: None,
            warning: api::Warning::None,
            loudness: None,
            lyrics: None,
        }
    }

    fn colored_meta(hue: Option<f64>, accent: Option<&str>) -> Meta {
        Meta {
            session: "s".to_owned(),
            batch_id: "b".to_owned(),
            from: None,
            liked: false,
            hue,
            colors: accent.map(|accent| WaveColors {
                accent: Some(accent.to_owned()),
                average: None,
            }),
        }
    }

    #[test]
    fn vibe_prefers_cover_even_for_wave_tracks() {
        let sources = vibe_sources(None, Some([0, 0, 255]));
        assert_eq!(sources.accent, None);
        assert_eq!(sources.hue, None);
        assert_eq!(sources.cover, Some([0, 0, 255]));
        // Подсказка из ответа уступает цвету самой обложки.
        let wave = colored_meta(Some(120.0), Some("#FF0000"));
        let sources = vibe_sources(Some(&wave), Some([0, 0, 255]));
        assert_eq!(sources.accent, Some("#FF0000"));
        assert_eq!(sources.hue, Some(120.0));
        let color = vibe::pick(sources).unwrap();
        assert!(color.b > color.r && color.b > color.g);
    }

    /// Играет «Мне нравится», не волна: с VibeColorizer цвет берётся из
    /// обложки, без плагина — акцент.
    #[test]
    fn vibe_colors_any_playing_source() {
        use super::super::super::covers::Big;
        use iced::widget::image;

        let uri = "avatars.yandex.net/get-music-content/1/cover/%%";
        let mut song = track("1");
        song.cover_uri = Some(uri.to_owned());
        let mut library = super::super::tests::test_library();
        library.queue = Some(Queue::new(ListKey::Liked, Arc::new(vec![song]), 0));
        assert!(!library.in_wave());
        let mut covers = Covers::new(None);
        let pixel = || image::Handle::from_rgba(1, 1, vec![0, 0, 255, 255]);
        let _ = covers.want_big(Some(uri), Some(&reqwest::Client::new()));
        covers.big_finished(
            uri.to_owned(),
            Some(Arc::new(Big {
                cover: pixel(),
                backdrop: pixel(),
                average: Some([127, 127, 127]),
                dominant: Some([0, 0, 255]),
            })),
        );

        // Без плагина обложка не нужна, цвет — акцент.
        library.plugins.vibe = false;
        assert_eq!(library.wave_cover(), None);
        assert_eq!(library.wave_target(&covers), theme::accent());

        library.plugins.vibe = true;
        assert_eq!(library.wave_cover(), Some(uri));
        let color = library.wave_target(&covers);
        assert_ne!(color, theme::accent());
        assert!(color.b > color.r && color.b > color.g, "{color:?}");
        let now = Instant::now();
        library.sync_wave_tint(&covers, now);
        assert_eq!(library.wave_color(now + TINT_FADE), color);
        library.plugins.vibe = false;
        library.sync_wave_tint(&covers, now + TINT_FADE);
        assert_eq!(library.wave_color(now + TINT_FADE * 2), theme::accent());
    }

    /// Пока обложка грузится, цвет прежний; потом один переход: к цвету
    /// обложки, а после неудачи — к цвету из метаданных.
    #[test]
    fn vibe_changes_color_once_when_cover_arrives() {
        use super::super::super::covers::Big;
        use iced::widget::image;

        let uri = "avatars.yandex.net/get-music-content/1/cover/%%";
        let pixel = || image::Handle::from_rgba(1, 1, vec![0, 0, 255, 255]);
        let loaded = Big {
            cover: pixel(),
            backdrop: pixel(),
            average: None,
            dominant: Some([0, 0, 255]),
        };
        for (answer, blue) in [(Some(Arc::new(loaded)), true), (None, false)] {
            let mut library = super::super::tests::test_library();
            let _ = library.wave_started(Ok(batch(&["1"])));
            let track = Track {
                cover_uri: Some(uri.to_owned()),
                ..track("1")
            };
            library.queue = Some(Queue::new(ListKey::Wave, Arc::new(vec![track]), 0));
            library.wave.items = vec![colored_meta(None, Some("#00FF00"))];
            library.plugins.vibe = true;
            let mut covers = Covers::new(None);
            let now = Instant::now();

            // Запроса ещё не было, потом он идёт: цвет не трогаем.
            library.sync_wave_tint(&covers, now);
            assert_eq!(library.wave_color(now + TINT_FADE), theme::accent());
            let _ = covers.want_big(Some(uri), Some(&reqwest::Client::new()));
            library.sync_wave_tint(&covers, now);
            assert_eq!(library.wave_color(now + TINT_FADE), theme::accent());

            covers.big_finished(uri.to_owned(), answer);
            library.sync_wave_tint(&covers, now);
            let color = library.wave_color(now + TINT_FADE);
            if blue {
                assert!(color.b > color.g && color.b > color.r, "{color:?}");
            } else {
                assert!(color.g > color.r && color.g > color.b, "{color:?}");
            }
        }
    }

    #[test]
    fn background_does_not_jump_after_pause_or_minimization() {
        let mut flow = Flow::default();
        let start = Instant::now();
        flow.advance(start, true, 0.0);
        flow.advance(start + Duration::from_millis(32), true, 1.0);
        let elapsed = flow.elapsed;
        assert!(flow.pulse > 0.0 && flow.pulse < 1.0);
        flow.advance(start + Duration::from_secs(1), false, 0.0);
        flow.advance(start + Duration::from_secs(20), true, 0.0);
        assert_eq!(flow.elapsed, elapsed);
        flow.advance(start + Duration::from_secs(60), true, 0.0);
        assert_eq!(flow.elapsed, elapsed + Duration::from_millis(64));
    }

    #[test]
    fn cover_shrinks_in_a_small_window() {
        assert_eq!(cover_side(iced::Size::new(1680.0, 900.0)), COVER);
        // Окно 1280×800 и наименьшее 960×600.
        let usual = cover_side(iced::Size::new(1040.0, 668.0));
        let least = cover_side(iced::Size::new(720.0, 468.0));
        assert!(least < usual && usual < COVER);
        assert!(cover_side(iced::Size::new(235.0, 668.0)) <= 235.0);
    }

    #[test]
    fn wave_track_changes_land_in_history() {
        let mut library = super::super::tests::test_library();
        let _ = library.wave_started(Ok(batch(&["1", "2", "3", "4"])));
        assert!(library.in_wave());
        // Первый трек зазвучал; «Следующий» — в историю уходит первый.
        library.player.sounded = true;
        let _ = library.update(Message::Next, None);
        let ids = |library: &Library| -> Vec<String> {
            library
                .history
                .tracks()
                .map(|track| track.id.clone())
                .collect()
        };
        assert_eq!(ids(&library), ["1"]);
        // Автопереход волны по концу трека.
        library.player.sounded = true;
        let session = library.player.session;
        let _ = library.audio_event(crate::player::Event::Ended { id: session });
        assert_eq!(ids(&library), ["1", "2"]);
        // Трек, что не успел зазвучать, пропускают: в историю он не идёт.
        let _ = library.update(Message::Next, None);
        assert_eq!(ids(&library), ["1", "2"]);
        // Треки волны перед текущим тоже попадают в «Недавно играли».
        let recent: Vec<String> = library
            .recent_tracks()
            .into_iter()
            .map(|track| track.id.clone())
            .collect();
        // Порядок источников: сначала сеанс (ближе к текущему), затем очередь.
        assert_eq!(recent, ["3", "1", "2"]);
    }

    #[test]
    fn menu_opens_below_source_and_fits_zoomed_window() {
        let (x, y, w, h) = menu_bounds(iced::Size::new(1280.0, 800.0), 752.0, 28.0);
        assert_eq!(x + w / 2.0, 752.0);
        assert!(y > 28.0 + HEAD_INSET + HEAD_HEIGHT);
        assert!(y + h < 800.0 - super::super::PLAYER_HEIGHT);
        let (x, y, w, h) = menu_bounds(iced::Size::new(480.0, 300.0), 350.0, 28.0);
        assert!(x >= 0.0 && x + w <= 480.0);
        assert!(y + h <= 300.0 && h >= 190.0);
    }

    // Уронит: занятия, которые в широком меню не встают одной строкой, и
    // неравные строки в узком.
    #[test]
    fn pills_fill_even_rows() {
        let room = WAVE_MENU_WIDTH - 2.0 * MENU_PAD;
        // «Любое» и пять занятий («Просыпаюсь»), характер («По умолчанию»).
        assert_eq!(grid(6, pill_width(10), room), [6]);
        assert_eq!(grid(4, pill_width(12), room), [4]);
        // Узкое окно: строки почти равные.
        assert_eq!(grid(6, pill_width(10), 428.0), [3, 3]);
        assert_eq!(grid(5, pill_width(9), 428.0), [3, 2]);
        assert_eq!(grid(4, pill_width(12), 428.0), [2, 2]);
        // Совсем тесно — по одной; пустая группа не падает.
        assert_eq!(grid(3, pill_width(12), 60.0), [1, 1, 1]);
        assert_eq!(grid(0, pill_width(0), 60.0), [0]);
    }

    // Уронит: подпись, которой не хватает отведённой ширины (стояла бы с «…»).
    #[test]
    fn pill_captions_fit_their_cells() {
        use iced::advanced::graphics::text::font_system;
        use iced::advanced::text::{self, Paragraph as _};
        type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

        for font in theme::FONTS {
            font_system()
                .write()
                .unwrap()
                .load_font(std::borrow::Cow::Borrowed(font));
        }
        let (size, line, font) = Style::SecondaryMedium.metrics();
        let measure = |caption: &str| {
            Paragraph::with_text(text::Text {
                content: caption,
                bounds: iced::Size::new(f32::INFINITY, line),
                size: iced::Pixels(size),
                line_height: text::LineHeight::Absolute(iced::Pixels(line)),
                font,
                align_x: text::Alignment::Left,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::default(),
                wrapping: text::Wrapping::None,
            })
            .min_width()
        };
        fn titles<T: Copy>(
            none: &'static str,
            all: &[T],
            title: fn(T) -> &'static str,
        ) -> Vec<&'static str> {
            let titles = all.iter().map(|value| title(*value));
            std::iter::once(none).chain(titles).collect()
        }
        let activities = vec![
            "Любое",
            "Просыпаюсь",
            "В дороге",
            "Работаю",
            "Тренируюсь",
            "Засыпаю",
        ];
        for group in [
            activities,
            titles("По умолчанию", Diversity::ALL, Diversity::title),
            titles("Любое", Mood::ALL, Mood::title),
            titles("Любой", Language::ALL, Language::title),
        ] {
            let chars = group.iter().map(|caption| caption.chars().count()).max();
            let room = pill_width(chars.unwrap()) - 2.0 * f32::from(widgets::CHOICE_CELL_PAD);
            for caption in group {
                let width = measure(caption);
                assert!(width <= room, "{caption}: {width} > {room}");
            }
        }
    }

    #[test]
    fn pick_changes_one_setting_and_reset_clears() {
        let base = WaveSettings::default();
        let calm = picked(&base, Pick::Mood(Some(Mood::Calm)));
        assert_eq!(calm.mood, Some(Mood::Calm));
        let both = picked(&calm, Pick::Language(Some(Language::Russian)));
        assert_eq!(both.mood, Some(Mood::Calm));
        assert_eq!(both.language, Some(Language::Russian));
        // Тот же выбор ничего не меняет (волна не перезапускается).
        assert_eq!(picked(&both, Pick::Mood(Some(Mood::Calm))), both);
        // «Любое» снимает только свою настройку.
        assert_eq!(
            picked(&both, Pick::Mood(None)).language,
            Some(Language::Russian)
        );
        assert_eq!(picked(&both, Pick::Mood(None)).mood, None);
        assert!(picked(&both, Pick::Reset).is_default());
        let activity = Activity {
            tag: "workout".to_owned(),
            name: "Тренировка".to_owned(),
        };
        let with = picked(&both, Pick::Activity(Some(activity.clone())));
        assert_eq!(with.activity, Some(activity));
    }

    fn batch(ids: &[&str]) -> WaveBatch {
        WaveBatch {
            session: "s1".to_owned(),
            batch_id: "b1".to_owned(),
            from: Some("from-x".to_owned()),
            tracks: ids
                .iter()
                .map(|id| WaveTrack {
                    track: track(id),
                    liked: false,
                    hue: None,
                    colors: None,
                    batch_id: "b1".to_owned(),
                })
                .collect(),
        }
    }

    fn meta() -> Meta {
        Meta {
            session: "s1".to_owned(),
            batch_id: "b1".to_owned(),
            from: None,
            liked: false,
            hue: None,
            colors: None,
        }
    }

    #[test]
    fn screen_follows_what_is_playing() {
        // Ничего не играет — стартовый вид.
        assert_eq!(screen_for(false, true, false), Screen::Start);
        // Волна — её экран, как бы ни было с остальным.
        assert_eq!(screen_for(true, true, true), Screen::Wave);
        assert_eq!(screen_for(true, false, true), Screen::Wave);
        // Чужая очередь — тот же экран с таблеткой.
        assert_eq!(screen_for(false, true, true), Screen::Foreign);
        // Волна запускается или не вышла: «Загружаем…» и ошибка, а не трек.
        assert_eq!(screen_for(false, false, true), Screen::Start);
    }

    #[test]
    fn source_label_names_the_list() {
        assert_eq!(source_text(&ListKey::Liked, None), "Мне нравится");
        assert_eq!(
            source_text(&ListKey::LikedFound("a".to_owned()), None),
            "Мне нравится"
        );
        assert_eq!(source_text(&ListKey::Detached, None), "Мне нравится");
        assert_eq!(source_text(&ListKey::History, None), "История");
        assert_eq!(
            source_text(&ListKey::Album(1), Some("Камнем по голове")),
            "Альбом «Камнем по голове»"
        );
        assert_eq!(source_text(&ListKey::Album(1), None), "Альбом");
        assert_eq!(
            source_text(&ListKey::Playlist(2), Some("Утро")),
            "Плейлист «Утро»"
        );
        assert_eq!(
            source_text(&ListKey::ArtistPopular(3), Some("Король и Шут")),
            "Исполнитель Король и Шут"
        );
        assert_eq!(source_text(&ListKey::ArtistTracks(3), None), "Исполнитель");
        assert_eq!(source_text(&ListKey::SearchTracks(4), None), "Поиск");
    }

    #[test]
    fn duplicates_are_dropped_within_the_session() {
        let mut seen = Seen::default();
        let first = take_fresh(&mut seen, &batch(&["1", "2", "2", "3"]));
        let ids: Vec<&str> = first.iter().map(|(track, _)| track.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "3"]);
        let second = take_fresh(&mut seen, &batch(&["3", "4", "1"]));
        let ids: Vec<&str> = second.iter().map(|(track, _)| track.id.as_str()).collect();
        assert_eq!(ids, ["4"]);
        assert!(take_fresh(&mut seen, &batch(&["1", "4"])).is_empty());
    }

    #[test]
    fn seen_remembers_only_the_last_ids() {
        let mut seen = Seen::default();
        for id in 0..SEEN_LIMIT + 10 {
            assert!(seen.insert(&id.to_string()));
        }
        assert_eq!(seen.set.len(), SEEN_LIMIT);
        // Самые старые забыты и снова считаются новыми, свежие — нет.
        assert!(seen.insert("0"));
        assert!(!seen.insert(&(SEEN_LIMIT + 9).to_string()));
    }

    #[test]
    fn top_up_starts_when_two_or_fewer_tracks_are_ahead() {
        // Очередь из 10 треков: впереди 9 - current.
        assert!(!needs_more(0, 10));
        assert!(!needs_more(6, 10));
        assert!(needs_more(7, 10));
        assert!(needs_more(9, 10));
        assert!(needs_more(0, 0));
        assert!(needs_more(0, 3));
        assert!(!needs_more(0, 4));
    }

    #[test]
    fn skip_needs_trackstarted_and_comes_once() {
        let mut tracker = Tracker::default();
        let played = Duration::from_secs(12);
        // Звук не пошёл (автопропуск ИИ): события нет.
        assert_eq!(tracker.leave(Leave::Skip, played), None);
        let started = tracker.started(&meta(), "1:7".to_owned()).unwrap();
        assert_eq!(
            started.event,
            WaveEvent::TrackStarted {
                track_id: "1:7".to_owned()
            }
        );
        let skip = tracker.leave(Leave::Skip, played).unwrap();
        assert_eq!(
            skip.event,
            WaveEvent::Skipped {
                track_id: "1:7".to_owned(),
                played
            }
        );
        assert_eq!(skip.batch_id, "b1");
        // Второе закрытие того же трека не уходит.
        assert_eq!(tracker.leave(Leave::Finish, played), None);
    }

    #[test]
    fn repeat_of_a_track_is_a_new_started_finished_pair() {
        let mut tracker = Tracker::default();
        let mut events = Vec::new();
        for _ in 0..2 {
            events.extend(tracker.started(&meta(), "1:7".to_owned()));
            events.extend(tracker.leave(Leave::Finish, Duration::from_secs(100)));
        }
        let kinds: Vec<&str> = events
            .iter()
            .map(|pending| match pending.event {
                WaveEvent::TrackStarted { .. } => "started",
                WaveEvent::TrackFinished { .. } => "finished",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["started", "finished", "started", "finished"]);
    }

    #[test]
    fn started_is_not_announced_twice() {
        let mut tracker = Tracker::default();
        assert!(tracker.started(&meta(), "1".to_owned()).is_some());
        assert!(tracker.started(&meta(), "1".to_owned()).is_none());
    }

    #[test]
    fn feedback_goes_one_at_a_time_in_order() {
        let mut feedback = Feedback::default();
        let event = |n: u32| Pending {
            session: "s".to_owned(),
            batch_id: "b".to_owned(),
            from: None,
            event: WaveEvent::TrackStarted {
                track_id: n.to_string(),
            },
        };
        for n in 0..3 {
            feedback.push(event(n));
        }
        assert_eq!(feedback.next(), Some(event(0)));
        // Пока ответа нет, следующее не уходит.
        assert_eq!(feedback.next(), None);
        feedback.done();
        assert_eq!(feedback.next(), Some(event(1)));
        feedback.done();
        assert_eq!(feedback.next(), Some(event(2)));
        feedback.done();
        assert_eq!(feedback.next(), None);
    }

    #[test]
    fn feedback_queue_is_bounded() {
        let mut feedback = Feedback::default();
        for n in 0..FEEDBACK_LIMIT + 5 {
            feedback.push(Pending {
                session: "s".to_owned(),
                batch_id: n.to_string(),
                from: None,
                event: WaveEvent::RadioStarted,
            });
        }
        assert_eq!(feedback.queue.len(), FEEDBACK_LIMIT);
        assert_eq!(feedback.next().map(|p| p.batch_id), Some("5".to_owned()));
    }

    #[test]
    fn tint_fades_in_300_ms_from_the_visible_color() {
        let (red, blue) = (
            Color::from_rgb(1.0, 0.0, 0.0),
            Color::from_rgb(0.0, 0.0, 1.0),
        );
        let start = Instant::now();
        let mut tint = Tint {
            from: red,
            to: red,
            since: start,
        };
        assert!(!tint.animating(start));
        tint.retarget(blue, start);
        assert!(tint.animating(start));
        assert_eq!(tint.at(start), red);
        let half = start + Duration::from_millis(150);
        let middle = tint.at(half);
        assert!(middle.r > 0.0 && middle.r < 1.0 && middle.b > 0.0 && middle.b < 1.0);
        let end = start + TINT_FADE;
        assert_eq!(tint.at(end), blue);
        assert!(!tint.animating(end));
        // Новая цель посреди перехода стартует от цвета, который виден.
        tint.retarget(red, half);
        assert_eq!(tint.at(half), middle);
        // Та же цель ничего не перезапускает.
        let since = tint.since;
        tint.retarget(red, end);
        assert_eq!(tint.since, since);
    }

    #[test]
    fn wave_repeat_is_only_off_or_one() {
        let mut state = false;
        let mut seen = Vec::new();
        for _ in 0..4 {
            state = toggled_repeat(state);
            seen.push(state);
        }
        assert_eq!(seen, [true, false, true, false]);
    }

    #[test]
    fn meta_follows_the_batch_of_each_track() {
        let mut seen = Seen::default();
        let mut wave = batch(&["1", "2"]);
        if let Some(second) = wave.tracks.get_mut(1) {
            second.batch_id = "b2".to_owned();
            second.liked = true;
        }
        let fresh = take_fresh(&mut seen, &wave);
        let batches: Vec<&str> = fresh
            .iter()
            .map(|(_, meta)| meta.batch_id.as_str())
            .collect();
        assert_eq!(batches, ["b1", "b2"]);
        assert!(fresh.get(1).is_some_and(|(_, meta)| meta.liked));
        assert!(fresh.iter().all(|(_, meta)| meta.session == "s1"));
    }

    #[test]
    fn wave_by_track_has_its_own_seeds_and_caption() {
        let seed = TrackSeed {
            id: "42".to_owned(),
            title: "Название".to_owned(),
        };
        let settings = WaveSettings::default();
        assert_eq!(session_seeds(Some(&seed), &settings), vec!["track:42"]);
        assert_eq!(session_seeds(None, &settings), settings.seeds());
        assert_eq!(
            wave_caption(Some(&seed), &settings),
            "Моя волна по треку «Название»"
        );
        assert_eq!(wave_caption(None, &settings), "Моя волна");
        // Непохожий на число номер — запрос по настройкам, а не мусор в seeds.
        let broken = TrackSeed {
            id: "abc".to_owned(),
            title: "x".to_owned(),
        };
        assert_eq!(session_seeds(Some(&broken), &settings), settings.seeds());
    }

    #[test]
    fn the_track_seed_lives_until_a_plain_start_or_a_pick() {
        let mut library = super::super::tests::test_library();
        let track = super::super::tests::plain_track("42");
        let _ = library.wave_start_track(&track);
        assert_eq!(library.wave_label(), "Моя волна по треку «Трек 42»");
        // «Повторить» после сбоя продолжает ту же волну.
        let _ = library.wave_update(Msg::Retry);
        assert!(library.wave.seed.is_some());
        // Выбор в меню настроек — обычная волна, даже если выбор тот же.
        let _ = library.wave_update(Msg::Pick(Pick::Reset));
        assert!(library.wave.seed.is_none());
        assert_eq!(library.wave_label(), "Моя волна");
        let _ = library.wave_start_track(&track);
        assert!(library.wave.seed.is_some());
        // Крестик у подписи и кнопка «Моя волна» — обычная волна, даже если
        // волна по треку ещё запускается: её ответ уже не ждут.
        library.http = Some(reqwest::Client::new());
        let _ = library.wave_start_track(&track);
        assert!(matches!(library.wave.phase, Phase::Starting));
        let serial = library.wave.serial;
        let _ = library.wave_update(Msg::Start);
        assert!(library.wave.seed.is_none());
        assert!(matches!(library.wave.phase, Phase::Starting));
        assert_ne!(library.wave.serial, serial);
        // Трек не из каталога: волны нет, seed не появляется.
        let upload = super::super::tests::plain_track("0f6c8a5e-1b2c-4d3e-9f00-123456789abc");
        let (_, effect) = library.wave_start_track(&upload);
        assert!(matches!(effect, Some(Effect::Toast(_))));
        assert!(library.wave.seed.is_none());
    }
}
