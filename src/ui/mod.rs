//! Окно приложения на iced: вход, «Нужна подписка», главное окно с боковым
//! меню, списком «Мне нравится» и панелью плеера, окно «О программе».
//!
//! Главное окно и плеер в нём создаются только с пропуском
//! [`PlaybackPermit`], то есть после явного подтверждения Плюса.

mod anim;
mod corners;
pub(crate) mod covers;
mod dark;
pub mod deck;
mod dock;
mod drag_pulse;
mod ellipsis;
mod filter;
mod fit;
#[cfg(debug_assertions)]
mod fps;
mod gate;
mod gpu;
mod heartbeat;
mod heatmap;
mod history;
mod history_store;
mod icons;
mod library;
mod lyrics_view;
mod marquee;
mod mini;
mod netmode;
mod nonet;
mod palette;
mod pause;
mod pointer;
mod queue;
pub(crate) mod queue_store;
mod rail;
mod scroll;
mod settings;
mod theme;
mod timeline;
mod tip;
mod trim;
mod updates;
mod visualizer;
mod wheel;
mod widgets;
mod win_dpi;

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use iced::animation::Animation;
#[cfg(not(target_os = "macos"))]
use iced::widget::row;
use iced::widget::{column, container, stack};
use iced::window;
use iced::{Element, Length, Size, Subscription, Task, keyboard};

use crate::APP_NAME;
use crate::api::{self, AccountStatus, ApiError, AudioQuality, PassRecord, Permit};
use crate::auth::{self, AuthError, DeviceCode, OAuthApp};
use crate::autostart;
use crate::discord;
use crate::instance;
use crate::media_controls;
use crate::net::{self, NetError};
use crate::player::eq::EqState;
use crate::plugins::PluginSettings;
use crate::storage::config::{self, Config, SyncConfig};
use crate::storage::token::{StoredToken, TokenStore};
use crate::storage::{self, AppDirs, StorageError};
use crate::sync::service::{Service, ServiceConfig};
use crate::sync::store::{SecretStore, default_device_name};
use crate::texts::sentence;
use crate::tray;
use crate::update;

/// Как запущена программа (флаги командной строки).
#[derive(Debug, Clone, Copy, Default)]
pub struct Launch {
    /// `--tray`: окно не открывается, пока его не попросят (значок в трее).
    pub tray: bool,
}

/// Параметры запуска: `App::boot` — обычная функция без аргументов.
static LAUNCH: OnceLock<Launch> = OnceLock::new();

fn launch() -> Launch {
    LAUNCH.get().copied().unwrap_or_default()
}

/// Запускает окно. Блокирует поток до закрытия окна.
pub fn run(launch: Launch) -> iced::Result {
    let _ = LAUNCH.set(launch);
    // Какую видеокарту будить — до запуска iced: см. `gpu`.
    gpu::prefer_low_power();
    // Окон два (главное и мини-плеер), поэтому `daemon`: он не закрывается
    // сам, выход — явный (`iced::exit`) при закрытии главного окна.
    let mut app = iced::daemon(App::boot, App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .scale_factor(App::scale_factor)
        .subscription(App::subscription)
        .default_font(theme::REGULAR);
    for font in theme::FONTS {
        app = app.font(font);
    }
    app.run()
}

fn window_settings() -> window::Settings {
    let settings = window::Settings {
        size: Size::new(1280.0, 800.0),
        min_size: Some(fit::MIN_SIZE),
        // Свой заголовок окна: системная рамка не нужна. В macOS наоборот:
        // системная рамка нужна ради кнопок «светофора» (см. `main_platform_specific`).
        decorations: cfg!(target_os = "macos"),
        // Углы в Linux скругляем сами: за ними должно быть видно рабочий стол.
        transparent: corners::ENABLED,
        // Закрытие обрабатываем сами: несохранённый токен надо отозвать.
        exit_on_close_request: false,
        icon: app_icon(),
        platform_specific: main_platform_specific(),
        ..window::Settings::default()
    };
    #[cfg(debug_assertions)]
    let settings = test_window(settings);
    settings
}

/// Отладочный хук `PLASTINKA_TEST_WINDOW=x,y,ширина,высота` (логические
/// единицы, только с тестовыми хуками): главное окно сразу открывается в этом
/// месте и этого размера. Для замеров и снимков окна: окно за краем экрана не
/// мелькает и не мешает пользователю.
#[cfg(debug_assertions)]
fn test_window(mut settings: window::Settings) -> window::Settings {
    if !storage::test_hooks_active() {
        return settings;
    }
    let Ok(value) = std::env::var("PLASTINKA_TEST_WINDOW") else {
        return settings;
    };
    let numbers: Vec<f32> = value
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect();
    if let [x, y, width, height] = numbers.as_slice() {
        settings.position = window::Position::Specific(iced::Point::new(*x, *y));
        settings.size = Size::new(*width, *height);
    }
    settings
}

/// Платформенные параметры главного окна. В macOS заголовок системный, но
/// прозрачный и без текста, а содержимое лежит под ним: окно выглядит
/// «без рамки», а слева сверху остаются настоящие кнопки macOS (закрыть,
/// свернуть, полноэкранный режим). Сдвинуть их winit не умеет.
#[cfg(target_os = "macos")]
fn main_platform_specific() -> window::settings::PlatformSpecific {
    window::settings::PlatformSpecific {
        title_hidden: true,
        titlebar_transparent: true,
        fullsize_content_view: true,
    }
}

#[cfg(not(target_os = "macos"))]
fn main_platform_specific() -> window::settings::PlatformSpecific {
    platform_specific()
}

/// Иконка окна (заголовок, панель задач, Alt+Tab). Без неё — системная.
pub(crate) fn app_icon() -> Option<window::Icon> {
    const PNG: &[u8] = include_bytes!("../../assets/app/plastinka.png");
    let image = image::load_from_memory_with_format(PNG, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (width, height) = image.dimensions();
    window::icon::from_rgba(image.into_raw(), width, height).ok()
}

/// Платформенные параметры окна, общие для главного окна и мини-плеера.
pub(crate) fn platform_specific() -> window::settings::PlatformSpecific {
    window::settings::PlatformSpecific {
        // Тень у окна без системной рамки.
        #[cfg(windows)]
        undecorated_shadow: true,
        // Совпадает с именем plastinka.desktop: по нему Wayland и X11 берут
        // иконку и группируют окна на панели.
        #[cfg(target_os = "linux")]
        application_id: APP_ID.to_owned(),
        ..window::settings::PlatformSpecific::default()
    }
}

/// Идентификатор приложения в Linux — имя .desktop-файла без расширения.
#[cfg(target_os = "linux")]
const APP_ID: &str = "plastinka";

/// Как часто проверять обновления, пока включена автопроверка.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Через сколько повторять запрос, если нет сети.
const OFFLINE_RETRY: Duration = Duration::from_secs(10);
/// Сколько показывать «Скопировано» и всплывающее сообщение.
const COPIED_FOR: Duration = Duration::from_secs(2);
const TOAST_FOR: Duration = Duration::from_secs(6);
/// Как часто писать изменённую громкость.
const VOLUME_SAVE_AFTER: Duration = Duration::from_secs(1);
/// Сколько ждать отзыва несохранённого токена при закрытии окна.
const REVOKE_ON_CLOSE: Duration = Duration::from_secs(3);
/// Сколько при выходе ждём выгрузки статистики в DataSync.
const SYNC_ON_CLOSE: Duration = Duration::from_secs(3);
/// Ширина окна, ниже которой в плеере остаются только главные кнопки.
pub const COMPACT_WIDTH: f32 = 1100.0;

/// Ошибка для показа в окне. Тексты — из ошибок модулей, на русском.
#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: FailureKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// Нет сети, сервер не ответил, соединение оборвалось.
    Offline,
    /// Хранилище паролей недоступно или заблокировано.
    Keyring,
    /// Токен не действует.
    Unauthorized,
    /// Код устройства истёк.
    CodeExpired,
    Other,
}

impl Failure {
    fn new(kind: FailureKind, text: impl ToString) -> Self {
        Self {
            kind,
            text: text.to_string(),
        }
    }
}

impl From<NetError> for Failure {
    fn from(err: NetError) -> Self {
        let kind = match err {
            NetError::Offline | NetError::Timeout | NetError::Interrupted => FailureKind::Offline,
            NetError::Tls(_) | NetError::Other(_) => FailureKind::Other,
        };
        Self::new(kind, err)
    }
}

impl From<StorageError> for Failure {
    fn from(err: StorageError) -> Self {
        let kind = match err {
            StorageError::SecretStoreUnavailable(_)
            | StorageError::SecretStoreLocked
            | StorageError::SecretStore(_)
            | StorageError::SecretStoreDuplicates => FailureKind::Keyring,
            _ => FailureKind::Other,
        };
        Self::new(kind, err)
    }
}

impl From<AuthError> for Failure {
    fn from(err: AuthError) -> Self {
        match err {
            AuthError::Net(err) => err.into(),
            AuthError::CodeExpired => Self::new(FailureKind::CodeExpired, err),
            err => Self::new(FailureKind::Other, err),
        }
    }
}

impl From<ApiError> for Failure {
    fn from(err: ApiError) -> Self {
        match err {
            ApiError::Net(err) => err.into(),
            ApiError::Unauthorized => Self::new(FailureKind::Unauthorized, err),
            err => Self::new(FailureKind::Other, err),
        }
    }
}

/// Всё, что нужно для входа: приложение OAuth, `device_id` и открытое
/// хранилище паролей, проверенное пробным чтением.
pub struct LoginSetup {
    app: OAuthApp,
    store: TokenStore,
}

/// Что повторить по кнопке «Повторить».
#[derive(Clone)]
pub enum Retry {
    Start,
    Login,
    Save(Arc<StoredToken>, Option<AccountStatus>),
    Check(Arc<StoredToken>),
}

/// Карточка ошибки на весь экран.
pub struct Problem {
    pub kind: FailureKind,
    pub title: String,
    pub text: String,
    pub retry: Retry,
    /// Когда повторить самому (только без сети).
    pub retry_at: Option<Instant>,
    /// Показаны ли подсказки «Как включить».
    pub show_help: bool,
}

enum Screen {
    Starting,
    Problem(Problem),
    Login(gate::Login),
    Checking,
    Paywall(gate::Paywall),
    Main(Box<library::Library>),
}

/// То, что окно хранит в `config.toml`: вид меню и внешний вид.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    pub sidebar_collapsed: bool,
    pub accent: theme::Accent,
    /// Цветовое семейство и режим тона (тёмная, светлая, как в системе).
    pub theme: theme::Family,
    pub theme_mode: theme::ThemeMode,
    /// Масштаб окна, проценты.
    pub scale: u32,
    pub visualizer: bool,
    /// Перемотка по верхнему краю плеера, а не под кнопками.
    pub timeline_top: bool,
    /// Проверять обновления автоматически (по умолчанию нет).
    pub auto_update: bool,
    /// Крестик прячет окно в трей (если трей есть).
    pub close_to_tray: bool,
    /// Значок в трее, в macOS — в строке меню. Без него окно не прячется.
    pub tray_icon: bool,
    /// Прослушивания с других устройств в «Истории» (общая база DataSync).
    pub history_sync: bool,
    /// Качество звука и нормализация громкости (раздел «Звук»).
    pub quality: AudioQuality,
    pub normalize: bool,
    /// Офлайн (раздел «Офлайн», таблица `[offline]`).
    pub offline: crate::offline::Prefs,
    /// Искать текст песни в LRCLib, если у Яндекса его нет или он без меток
    /// времени.
    pub lyrics_lrclib: bool,
    /// Genius — последний источник обычного текста (по умолчанию выключен).
    pub lyrics_genius: bool,
    /// Токен Genius задан: без него переключатель неактивен. В `config.toml`
    /// не пишется.
    pub genius_ready: bool,
    /// Discord Rich Presence (блок «Discord»).
    pub discord: discord::Settings,
    /// Application ID Discord задан: без него блок «Discord» неактивен.
    /// В `config.toml` не пишется.
    pub discord_ready: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            sidebar_collapsed: false,
            accent: theme::Accent::default(),
            theme: theme::Family::default(),
            theme_mode: theme::ThemeMode::default(),
            scale: config::SCALE_DEFAULT,
            visualizer: true,
            timeline_top: false,
            auto_update: false,
            close_to_tray: true,
            tray_icon: true,
            history_sync: true,
            quality: AudioQuality::default(),
            normalize: false,
            offline: crate::offline::Prefs::default(),
            lyrics_lrclib: true,
            lyrics_genius: false,
            genius_ready: false,
            discord: discord::Settings::default(),
            discord_ready: false,
        }
    }
}

impl Prefs {
    fn from_config(config: &Config) -> Self {
        Self {
            sidebar_collapsed: config.sidebar_collapsed,
            accent: config
                .accent
                .as_deref()
                .and_then(theme::Accent::from_key)
                .unwrap_or_default(),
            theme: config
                .theme
                .as_deref()
                .and_then(theme::Family::from_key)
                .unwrap_or_default(),
            theme_mode: config
                .theme_mode
                .as_deref()
                .and_then(theme::ThemeMode::from_key)
                .unwrap_or_default(),
            scale: config.scale_percent(),
            visualizer: config.visualizer.unwrap_or(true),
            timeline_top: config.player_timeline_top.unwrap_or(false),
            auto_update: config.auto_update.unwrap_or(false),
            close_to_tray: config.close_to_tray.unwrap_or(true),
            tray_icon: config.tray_icon.unwrap_or(true),
            history_sync: config.history_sync.unwrap_or(true),
            quality: config
                .audio_quality
                .as_deref()
                .and_then(AudioQuality::from_key)
                .unwrap_or_default(),
            normalize: config.normalize.unwrap_or(false),
            offline: crate::offline::Prefs::from_config(&config.offline),
            lyrics_lrclib: config.lyrics_lrclib.unwrap_or(true),
            lyrics_genius: config.lyrics_genius.unwrap_or(false),
            genius_ready: !crate::lyrics::genius::token(config.genius_token.as_deref()).is_empty(),
            discord: discord::Settings {
                enabled: config.discord_enabled.unwrap_or(true),
                status: config
                    .discord_status
                    .as_deref()
                    .and_then(discord::StatusKind::from_key)
                    .unwrap_or_default(),
                on_pause: config.discord_on_pause.unwrap_or(false),
                button: config.discord_button.unwrap_or(true),
                lang: config
                    .discord_lang
                    .as_deref()
                    .and_then(discord::Lang::from_key)
                    .unwrap_or_default(),
                app: config
                    .discord_app_name
                    .as_deref()
                    .and_then(discord::AppName::from_key)
                    .unwrap_or_default(),
            },
            discord_ready: !discord::app_id(
                config.discord_app_id.as_deref(),
                discord::AppName::default(),
            )
            .is_empty(),
        }
    }

    fn write(self, config: &mut Config) {
        config.sidebar_collapsed = self.sidebar_collapsed;
        config.accent = Some(self.accent.key().into_owned());
        config.theme = Some(self.theme.key().to_owned());
        config.theme_mode = Some(self.theme_mode.key().to_owned());
        config.scale = Some(i64::from(self.scale));
        config.visualizer = Some(self.visualizer);
        config.player_timeline_top = Some(self.timeline_top);
        config.auto_update = Some(self.auto_update);
        config.close_to_tray = Some(self.close_to_tray);
        config.tray_icon = Some(self.tray_icon);
        config.history_sync = Some(self.history_sync);
        config.audio_quality = Some(self.quality.key().to_owned());
        config.normalize = Some(self.normalize);
        self.offline.write(&mut config.offline);
        config.lyrics_lrclib = Some(self.lyrics_lrclib);
        config.lyrics_genius = Some(self.lyrics_genius);
        config.discord_enabled = Some(self.discord.enabled);
        config.discord_status = Some(self.discord.status.key().to_owned());
        config.discord_on_pause = Some(self.discord.on_pause);
        config.discord_button = Some(self.discord.button);
        config.discord_lang = Some(self.discord.lang.key().to_owned());
        config.discord_app_name = Some(self.discord.app.key().to_owned());
    }
}

/// Ctrl + = / Ctrl + − / Ctrl + 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    Reset,
}

/// Диалог поверх окна.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    Licenses,
    ConfirmLogout,
    /// Подтверждение «Сбросить всё» в настройках.
    ConfirmResetSettings,
    /// Согласие: Slopless ставит «Не нравится» ИИ-трекам (запись в аккаунт).
    SloplessConsent,
    /// Сбросить время прослушивания (серия остаётся).
    ConfirmListenReset,
    /// Заменить статистику данными из выбранной копии.
    ConfirmListenRestore,
    /// «Удалить всё» из скачанного.
    ConfirmOfflineClear,
    /// «Что нового в X.Y.Z»: один раз после обновления.
    WhatsNew,
}

#[derive(Clone)]
pub enum Message {
    WindowOpened(Option<window::Id>),
    /// Размер любого окна (главного или мини-плеера).
    AnyResized(window::Id, Size),
    /// Масштаб экрана ОС (DPI) главного окна: узнали или изменился.
    Dpi(f32),
    DpiChanged(window::Id, f32),
    /// Просьба закрыть любое окно (крестик, Alt + F4).
    CloseRequested(window::Id),
    /// Мини-плеер: открыть из нижнего плеера; закрепить поверх окон;
    /// вернуть главное окно; закрыть; тянуть за фон; окно сдвинули.
    MiniOpen,
    MiniPin,
    MiniExpand,
    MiniClose,
    MiniDrag,
    MiniMoved(window::Id, iced::Point),
    /// Системный дескриптор окна (только Windows) для таймера перетаскивания.
    NativeHandle(Option<isize>),
    /// То же у мини-плеера.
    MiniHandle(Option<isize>),
    /// Команда системного плеера (медиаклавиши, оверлей, MPRIS).
    Media(media_controls::Command),
    /// Значок в трее заводится на первом сообщении, уже в цикле окна.
    /// Номер попытки создать значок (с нуля).
    TrayInit(u8),
    /// Щелчок по значку или пункт его меню.
    Tray(tray::Action),
    /// Второй запуск программы просит показать окно.
    ShowRequested,
    /// Полный выход (в отличие от `CloseWindow`, которое может спрятать окно).
    Exit,
    /// Автозапуск: что сказала система, переключатель, итог записи.
    AutostartLoaded(Result<bool, String>),
    ToggleAutostart,
    AutostartSet(bool, Result<(), String>),
    /// Переключатель «Сворачивать в трей при закрытии».
    ToggleCloseToTray,
    /// Значок в трее (в macOS — в строке меню).
    SetTrayIcon(bool),
    /// Окно погасло, пора прятать программу. `true` — окно было обычным, а не на
    /// весь экран.
    DockHide(bool),
    /// Спрятанную программу вернули: пора показать и окно.
    DockBack(bool),
    WindowResized(Size),
    /// Свёрнуто ли окно (`None` — платформа не ответила, считаем «нет»).
    Minimized(Option<bool>),
    /// Окно не на виду уже [`trim::TRIM_AFTER`]: пора отдать системе память.
    TrimMemory,
    /// Главный экран на виду уже [`trim::STARTUP_AFTER`]: пора отдать память,
    /// нужную только для запуска.
    TrimStartup,
    /// Развёрнуто ли окно и режим окна: для полос по краям (см.
    /// `resize_edges`) и скругления углов в Linux.
    Maximized(bool),
    WindowMode(window::Mode),
    DragWindow,
    #[cfg(not(target_os = "macos"))]
    ToggleMaximize,
    #[cfg(not(target_os = "macos"))]
    Minimize,
    /// Кнопка закрытия в заголовке: прячет окно в трей или закрывает программу.
    CloseWindow,
    #[cfg(not(target_os = "macos"))]
    ResizeWindow(window::Direction),
    Tick(Instant),
    Frame(Instant),
    /// Окно получило (`true`) или потеряло фокус.
    Focus(window::Id, bool),
    Key(keyboard::Event),
    /// Esc, в том числе когда клавишу уже забрало поле ввода.
    Escape,
    Noop,
    OpenUrl(String),

    TokenLoaded(Result<Option<Arc<StoredToken>>, Failure>),
    Retry,
    ToggleHelp,

    CodeReceived(Result<(Arc<LoginSetup>, Arc<DeviceCode>), Failure>),
    NewCode,
    CopyCode,
    TokenReceived(Result<Arc<StoredToken>, Failure>),
    LoginChecked(Arc<StoredToken>, Result<AccountStatus, Failure>),
    TokenSaved(Arc<StoredToken>, Option<AccountStatus>, Result<(), Failure>),

    StatusChecked(Arc<StoredToken>, Result<AccountStatus, Failure>),
    /// Сети нет: что есть на диске для запуска без неё (после сетевой ошибки).
    OfflineStart(Arc<StoredToken>, Failure, nonet::StartData),
    /// Сервер долго молчит, а запись о проверке годна.
    CheckSlow(Arc<StoredToken>, nonet::StartData),
    /// Ответ проверки сети из главного окна.
    Probed(Arc<StoredToken>, Result<AccountStatus, Failure>),
    /// Пора снова проверить, вернулась ли сеть.
    NetTick,
    Recheck,
    Logout,
    LoggedOut(Arc<StoredToken>, Result<(), Failure>),
    /// Переключатель «История с других устройств».
    ToggleHistorySync,

    ConfigLoaded(
        Box<Prefs>,
        PluginSettings,
        Option<String>,
        Option<String>,
        api::WaveSettings,
        mini::MiniPrefs,
        EqState,
        SyncConfig,
        Option<PathBuf>,
        WhatsNewStart,
        library::VolumePrefs,
    ),
    ToggleSidebar,
    SetAccent(theme::Accent),
    /// Цветовое семейство и режим тона из «Настройки → Оформление».
    SetTheme(theme::Family),
    SetThemeMode(theme::ThemeMode),
    /// Тон системной темы: при запуске и когда пользователь его меняет.
    SystemTone(iced::theme::Mode),
    /// Палитра своего акцента.
    Palette(palette::Msg),
    /// Экран настроек: раздел, поиск, сброс.
    Settings(settings::Msg),
    /// Кнопка эквалайзера в плеере: «Настройки → Эквалайзер».
    OpenEqualizer,
    /// «Все изменения» в окне «Что нового»: «Настройки → Что нового».
    OpenWhatsNew,
    Zoom(Zoom),
    ToggleVisualizer,
    /// Перемотка по верхнему краю плеера.
    SetTimelineTop(bool),
    /// Автопроверка обновлений: переключатель, таймер и запуск.
    ToggleAutoUpdate,
    UpdateAuto,
    /// Кнопка «Проверить обновления».
    UpdateCheck,
    /// Итог проверки; `true` — по кнопке.
    UpdateChecked(bool, Result<update::Check, String>),
    /// Кнопка «Обновить»: скачать, сверить и заменить файл.
    UpdateInstall,
    UpdateInstalled(Result<update::Installed, String>),
    /// Кнопка «Перезапустить» после обновления.
    UpdateRestart,
    /// Качество звука и нормализация громкости (панель «Настройки звука»).
    SetAudioQuality(AudioQuality),
    SetNormalize(bool),
    /// Настройки офлайна.
    SetOffline(crate::offline::Prefs),
    /// Подтверждено «Удалить всё» из скачанного.
    ClearOffline,
    SetLyricsLrclib(bool),
    SetLyricsGenius(bool),
    /// Настройки Discord Rich Presence.
    SetDiscord(discord::Settings),
    /// «Слушать вместе»: включить или выключить, имя устройства, задержка.
    SetSyncEnabled(bool),
    SetSyncName(String),
    SetSyncDelay(i64),
    /// Открыть раздел настроек «Слушать вместе».
    OpenSyncSettings,
    /// Новые настройки плагинов.
    SetPlugins(PluginSettings),
    /// Пользователь разрешил Slopless ставить «Не нравится».
    AllowDislike,
    PrefsSaved(Result<(), Failure>),
    /// Пора записать изменённую громкость (см. [`VOLUME_SAVE_AFTER`]).
    SaveVolume,

    OpenDialog(Dialog),
    CloseDialog,
    CoverLoaded(covers::Key, Option<Vec<u8>>),
    BigCoverLoaded(String, Option<Arc<covers::Big>>),
    Library(library::Message),
}

pub struct App {
    window: Option<window::Id>,
    size: Size,
    /// Окно свёрнуто: перерисовки стоят (см. `pause`).
    minimized: bool,
    /// Главное окно спрятано в трей (его нет на экране). Для перерисовок это
    /// то же, что свёрнутое окно.
    hidden: bool,
    /// Спрятана вся программа, а не одно окно (macOS, см. [`dock`]).
    docked: dock::Stage,
    /// Неиспользуемая память уже отдана системе (см. `trim`); снова — только
    /// после того, как окно побывает на виду.
    trimmed: bool,
    /// Память, нужная только для запуска, уже отдана (один раз за запуск).
    startup_trimmed: bool,
    /// Какое окно приложения (главное или мини-плеер) сейчас в фокусе. Сначала
    /// ни одно: фокус сообщает winit (`Focused`). Без фокуса декоративные
    /// анимации не рисуются (см. `frames_wanted`).
    focus: Option<window::Id>,
    /// Значок в трее; `None` — трея нет или он не создался.
    tray: Option<tray::Tray>,
    /// Масштаб экрана ОС (DPI) главного окна.
    dpi: f32,
    /// Окно развёрнуто или на весь экран: углы прямые (см. `corners`), за
    /// края его не тянут.
    maximized: bool,
    fullscreen: bool,
    http: Result<reqwest::Client, String>,
    covers: covers::Covers,
    screen: Screen,
    /// Хранилище и приложение для входа: нужны, пока идёт вход.
    login_setup: Option<Arc<LoginSetup>>,
    /// Токен получен, но ещё не сохранён. При закрытии окна его отзываем,
    /// иначе он останется действующим, а пользователь его нигде не увидит.
    unsaved: Option<Arc<StoredToken>>,
    /// Последняя успешная проверка Плюса: по ней работаем без сети.
    pass: Option<PassRecord>,
    /// Проверка сети идёт.
    probing: bool,
    /// Следующая проверка в режиме «без сети»; вне режима таймера нет.
    net_timer: Option<iced::task::Handle>,
    dialog: Option<Dialog>,
    /// Окно «Что нового» ждёт главного экрана (программу обновили).
    whats_new_pending: bool,
    /// Диалог на экране: после закрытия он ещё тает.
    dialog_shown: Option<Dialog>,
    dialog_anim: Animation<bool>,
    toast_anim: Animation<bool>,
    /// Появление текущего экрана или раздела.
    page: Animation<bool>,
    /// Меню свёрнуто (плавно).
    sidebar: Animation<bool>,
    /// Полоса заголовка над страницей: выдвинута, пока в ней есть таймер.
    strip: Animation<bool>,
    /// Вид меню и внешний вид. Запоминаются в `config.toml`.
    prefs: Prefs,
    /// Громкость и «без звука»: переживают выход из аккаунта и из программы.
    volume: library::VolumePrefs,
    /// Громкость изменилась и ещё не записана.
    volume_unsaved: bool,
    /// Палитра своего акцента в настройках.
    palette: palette::State,
    /// Раздел и запрос на экране настроек (в `config.toml` не пишется).
    settings: settings::State,
    /// Discord Rich Presence: фоновая задача, пока открыто главное окно.
    discord: Option<discord::Rpc>,
    /// Application ID, с которым запущена задача Discord.
    discord_app_id: String,
    /// `discord_app_id` из `config.toml` (своё приложение вместо встроенных).
    discord_override: Option<String>,
    /// `genius_token` из `config.toml` (свой токен вместо встроенного).
    genius_override: Option<String>,
    /// «Слушать вместе»: служба связи, пока включена и открыто главное окно.
    sync: Option<Service>,
    /// Настройки `[sync]`: хранит окно, пишет в `config.toml`.
    sync_cfg: SyncConfig,
    /// `config.toml` уже прочитан: `sync_cfg` настоящий, идентификатор устройства
    /// можно брать (иначе он перезапишет сохранённый).
    sync_cfg_ready: bool,
    /// Папка скачанных треков (`download_dir` в `config.toml`); по умолчанию нет.
    download_dir: Option<PathBuf>,
    /// Имя компьютера для имени устройства по умолчанию.
    sync_default_name: String,
    /// Служба не запустилась (хранилище паролей и т. п.): повторно не пробуем,
    /// пока настройку не переключат.
    sync_failed: bool,
    /// Системный плеер: медиаклавиши и оверлей; только в главном окне.
    media: Option<media_controls::Controls>,
    /// Системный плеер не удалось создать или он отказал: больше не пробуем.
    media_failed: bool,
    /// Системный дескриптор окна (Windows); без него SMTC не создать.
    hwnd: Option<isize>,
    /// Окно мини-плеера, пока оно открыто (только из главного экрана).
    mini: Option<window::Id>,
    /// Закреплено поверх других окон (по умолчанию да).
    mini_pinned: bool,
    /// Сколько раз подряд мини-плееру возвращали его размер.
    mini_resizes: u8,
    /// Положение и раскладка мини-плеера (`[mini_player]` в `config.toml`).
    mini_prefs: mini::MiniPrefs,
    /// Окно закрывается: статус Discord уже убран.
    closing: bool,
    /// Плагины: что включено. Тоже в `config.toml`, таблица `[plugins]`.
    plugins: PluginSettings,
    /// Эквалайзер: параметры, выбранный пресет, свои пресеты (`[equalizer]`).
    eq: EqState,
    /// Выбор в меню «Моей волны» (`[wave_settings]`, в аккаунт не пишется).
    wave_settings: api::WaveSettings,
    /// Тема iced с текущими цветами и акцентом.
    theme: iced::Theme,
    /// Тон системной темы (в `config.toml` не пишется).
    system_tone: theme::Tone,
    /// Настройки сейчас пишутся; `save_again` — за это время они изменились.
    saving: bool,
    save_again: bool,
    started: Instant,
    now: Instant,
    toast: Option<(String, Instant)>,
    /// Версия, о которой уже сообщили всплывающим сообщением в этом запуске.
    update_toasted: Option<String>,
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        wheel::detect();
        let cache_dir = AppDirs::discover()
            .ok()
            .map(|dirs| dirs.cache_dir().to_path_buf());
        let now = Instant::now();
        // В macOS `--tray` (с ним запускает и автозапуск) не прячет окно: щелчок
        // по доку не открыл бы окно, которого ещё нет.
        // С `--tray` окно не открывается совсем: его покажет значок в трее
        // (или сразу, если трей не создался, см. `Message::TrayInit`).
        let start_hidden = launch().tray && !dock::RETURNS_WINDOW;
        let (main_window, open_main) = if start_hidden {
            (None, Task::none())
        } else {
            let (id, open) = window::open(fit::prepare(window_settings(), 1.0));
            (Some(id), open.map(|id| Message::WindowOpened(Some(id))))
        };
        let app = Self {
            window: main_window,
            size: window_settings().size,
            minimized: false,
            hidden: start_hidden,
            docked: dock::Stage::Out,
            trimmed: false,
            startup_trimmed: false,
            focus: None,
            tray: None,
            dpi: 1.0,
            maximized: false,
            fullscreen: false,
            http: net::http_client().map_err(|err| err.to_string()),
            covers: covers::Covers::new(cache_dir),
            screen: Screen::Starting,
            login_setup: None,
            unsaved: None,
            pass: None,
            probing: false,
            net_timer: None,
            dialog: None,
            whats_new_pending: false,
            dialog_shown: None,
            dialog_anim: anim::settled(false, anim::PANEL),
            toast_anim: anim::settled(false, anim::PANEL),
            page: anim::entering(anim::PAGE, now),
            sidebar: anim::settled(false, anim::PANEL),
            strip: anim::settled(false, anim::PANEL),
            prefs: Prefs::default(),
            volume: library::VolumePrefs::default(),
            volume_unsaved: false,
            discord: None,
            discord_app_id: String::new(),
            discord_override: None,
            genius_override: None,
            sync: None,
            sync_cfg: SyncConfig::default(),
            sync_cfg_ready: false,
            download_dir: None,
            sync_default_name: default_device_name(),
            sync_failed: false,
            media: None,
            media_failed: false,
            hwnd: None,
            mini: None,
            mini_pinned: true,
            mini_resizes: 0,
            mini_prefs: mini::MiniPrefs::default(),
            closing: false,
            plugins: PluginSettings::default(),
            eq: EqState::default(),
            wave_settings: api::WaveSettings::default(),
            theme: theme::theme(),
            system_tone: theme::Tone::default(),
            palette: palette::State::default(),
            settings: settings::State::default(),
            saving: false,
            save_again: false,
            started: now,
            now,
            toast: None,
            update_toasted: None,
        };
        let task = Task::batch([
            // Остаток прошлого обновления (`Plastinka.exe.old`) убираем тихо.
            Task::perform(
                storage::blocking(|| {
                    update::cleanup();
                    Ok(())
                }),
                |_| Message::Noop,
            ),
            open_main,
            Task::perform(load_autostart(), Message::AutostartLoaded),
            Task::perform(load_token(), Message::TokenLoaded),
            iced::system::theme().map(Message::SystemTone),
            // Не прочитались настройки — всё по умолчанию.
            Task::perform(load_config(), |config| {
                let config = config.unwrap_or_default();
                Message::ConfigLoaded(
                    Box::new(Prefs::from_config(&config)),
                    plugin_settings(&config),
                    config.discord_app_id.clone(),
                    config.genius_token.clone(),
                    api::WaveSettings::from_config(&config.wave_settings),
                    mini::MiniPrefs::from_config(&config.mini_player),
                    config.equalizer(),
                    config.sync.clone(),
                    config.download_dir.clone().map(PathBuf::from),
                    WhatsNewStart::from_config(&config),
                    library::VolumePrefs::from_config(&config),
                )
            }),
        ]);
        (app, task)
    }

    fn http(&self) -> Result<reqwest::Client, Failure> {
        self.http
            .clone()
            .map_err(|text| Failure::new(FailureKind::Other, text))
    }

    /// Доля оборота спиннера: один оборот в секунду.
    fn turn(&self) -> f32 {
        let elapsed = self.now.saturating_duration_since(self.started);
        (elapsed.as_millis() % 1000) as f32 / 1000.0
    }

    fn title(&self, window: window::Id) -> String {
        if self.mini == Some(window) {
            format!("{APP_NAME} — мини-плеер")
        } else {
            APP_NAME.to_owned()
        }
    }

    fn theme(&self, _window: window::Id) -> iced::Theme {
        self.theme.clone()
    }

    fn scale_factor(&self, window: window::Id) -> f32 {
        // Мини-плеер нарисован под свой размер: масштаб главного окна к нему
        // не применяется.
        if self.mini == Some(window) {
            return 1.0;
        }
        // Проценты — от 75 до 200: потерь при переводе нет.
        self.prefs.scale as f32 / 100.0
    }

    fn set_dpi(&mut self, dpi: f32) -> Task<Message> {
        if dpi.is_finite() && dpi > 0.0 {
            self.dpi = dpi;
            if let Screen::Main(library) = &mut self.screen {
                library.set_dpi(dpi);
            }
        }
        Task::none()
    }

    fn compact(&self) -> bool {
        self.size.width < COMPACT_WIDTH
    }

    /// Обработка сообщения. Сменился экран или раздел — он появляется плавно.
    fn update(&mut self, message: Message) -> Task<Message> {
        self.now = Instant::now();
        #[cfg(debug_assertions)]
        fps::message();
        let before = self.page_key();
        // Кадры и секундные тики статус не меняют.
        let discord_relevant = !matches!(
            message,
            Message::Frame(_)
                | Message::Tick(_)
                | Message::Focus(..)
                | Message::MiniMoved(..)
                | Message::TrimMemory
                | Message::TrimStartup
        );
        let task = self.handle(message);
        let task = Task::batch([task, self.sync_mini()]);
        let task = if discord_relevant {
            self.sync_discord();
            self.sync_media();
            self.sync_tray();
            self.sync_volume();
            Task::batch([task, self.sync_together()])
        } else {
            task
        };
        drag_pulse::set_wanted(self.wants_frames());
        // Сетка карточек строится по ширине раздела справа от меню.
        let sidebar = if self.prefs.sidebar_collapsed {
            library::SIDEBAR_COLLAPSED
        } else {
            library::SIDEBAR
        };
        if let Screen::Main(library) = &mut self.screen {
            library.set_layout(self.size.width, sidebar);
        }
        if self.page_key() != before {
            self.page = anim::entering(anim::PAGE, self.now);
        }
        // Ушедшие диалог и сообщение убираем, когда они растаяли.
        if self.dialog.is_none() && !self.dialog_anim.is_animating(self.now) {
            self.dialog_shown = None;
        }
        if self.toast.is_some()
            && !self.toast_anim.value()
            && !self.toast_anim.is_animating(self.now)
        {
            self.toast = None;
        }
        task
    }

    /// Замечает новую громкость, откуда бы она ни пришла (ползунок, колесо,
    /// кнопка, системный плеер). Пишет её таймер, см. [`VOLUME_SAVE_AFTER`].
    fn sync_volume(&mut self) {
        let Screen::Main(library) = &self.screen else {
            return;
        };
        let volume = library.volume_prefs();
        if volume != self.volume {
            self.volume = volume;
            self.volume_unsaved = true;
        }
    }

    /// Отдаёт задаче Discord RPC, что сейчас играет. Задача сама решает, что
    /// и когда отправлять; окну ответы не приходят.
    fn sync_discord(&mut self) {
        if self.closing {
            return;
        }
        let Screen::Main(library) = &self.screen else {
            // Вышли из аккаунта или окно не главное: статус очищается.
            self.discord = None;
            return;
        };
        // Сменили имя в статусе — подключаемся к другому приложению; старое
        // при этом убирает свой статус.
        let app_id = discord::app_id(self.discord_override.as_deref(), self.prefs.discord.app);
        if app_id != self.discord_app_id {
            self.discord = None;
        }
        if self.discord.is_none() {
            self.discord = discord::Rpc::start(&app_id);
            self.discord_app_id = app_id;
        }
        if let Some(rpc) = &self.discord {
            rpc.set(library.discord_state(self.prefs.discord));
        }
    }

    /// «Слушать вместе»: служба создаётся в главном окне после подтверждения
    /// Плюса (пропуск берётся у библиотеки), если функция включена, и
    /// убирается при выключении, выходе из аккаунта и закрытии окна (при
    /// удалении она прощается с собеседником). Здесь же команды библиотеки
    /// уходят службе.
    fn sync_together(&mut self) -> Task<Message> {
        if self.closing {
            self.sync = None;
            return Task::none();
        }
        let Screen::Main(library) = &mut self.screen else {
            self.sync = None;
            return Task::none();
        };
        library.together_config(&self.sync_cfg, &self.sync_default_name);
        if !self.sync_cfg.enabled() {
            self.sync_failed = false;
            if self.sync.take().is_some() {
                library.together_started(None);
            }
            return Task::none();
        }
        let mut created_id = false;
        let mut problem = None;
        if self.sync.is_none()
            && !self.sync_failed
            && !library.is_net_off()
            && let Some(permit) = library.media_permit()
        {
            let (id, created) = self.sync_cfg.ensure_device_id();
            let name = self
                .sync_cfg
                .device_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| self.sync_default_name.clone());
            #[cfg_attr(not(debug_assertions), allow(unused_mut))]
            let mut config = ServiceConfig::new(id, name, self.sync_cfg.paired.clone());
            // Тестовые хуки: только 127.0.0.1 и без mDNS, чтобы не вызывать окно
            // брандмауэра.
            #[cfg(debug_assertions)]
            if storage::test_hooks_active() {
                config.bind = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
                config.mdns = false;
            }
            let started = SecretStore::open()
                .map_err(|err| err.to_string())
                .and_then(|store| {
                    Service::new(&permit, config, store).map_err(|err| err.to_string())
                });
            match started {
                Ok(service) => {
                    library.together_started(Some(service.device_id().to_owned()));
                    self.sync = Some(service);
                    created_id = created;
                }
                Err(text) => {
                    self.sync_failed = true;
                    problem = Some(format!("Слушать вместе не запустилось: {text}"));
                }
            }
        }
        if let Some(service) = &self.sync {
            for command in library.together_take() {
                service.send(command);
            }
        }
        if let Some(text) = problem {
            self.show_toast(text);
        }
        if created_id {
            self.save_prefs()
        } else {
            Task::none()
        }
    }

    /// Системный плеер: создаётся в главном окне после подтверждения Плюса
    /// (пропуск берётся у библиотеки), убирается при выходе из аккаунта.
    /// Любая ошибка — окно работает без него, причина в stderr (без токена).
    fn sync_media(&mut self) {
        if self.closing {
            return;
        }
        let Screen::Main(library) = &self.screen else {
            self.media = None;
            self.media_failed = false;
            return;
        };
        if self.media.is_none() && !self.media_failed {
            // На Windows ждём окно: без HWND SMTC не создать.
            if self.window.is_none() || (cfg!(windows) && self.hwnd.is_none()) {
                return;
            }
            let started = if let Some(permit) = library.media_permit() {
                media_controls::Controls::start(&permit, self.hwnd)
            } else if let Some(permit) = library.offline_permit() {
                media_controls::Controls::start(permit, self.hwnd)
            } else {
                return;
            };
            match started {
                Ok(controls) => self.media = Some(controls),
                Err(err) => {
                    self.media_failed = true;
                    let _ = writeln!(
                        std::io::stderr(),
                        "Предупреждение: системный плеер недоступен: {err}"
                    );
                }
            }
        }
        if let Some(controls) = &mut self.media
            && let Err(err) = controls.sync(&library.media_state())
        {
            self.media = None;
            self.media_failed = true;
            let _ = writeln!(
                std::io::stderr(),
                "Предупреждение: системный плеер отключён: {err}"
            );
        }
    }

    /// Какой экран на виду: для перехода между экранами.
    fn page_key(&self) -> (u8, Option<(library::Section, u64)>) {
        match &self.screen {
            Screen::Starting => (0, None),
            Screen::Problem(_) => (1, None),
            Screen::Login(_) => (2, None),
            Screen::Checking => (3, None),
            Screen::Paywall(_) => (4, None),
            Screen::Main(library) => (5, Some(library.view_key())),
        }
    }

    /// Идёт ли сейчас переход, которому нужны кадры.
    fn transitioning(&self) -> bool {
        let now = self.now;
        self.page.is_animating(now)
            || self.sidebar.is_animating(now)
            || self.toast_anim.is_animating(now)
            || self.dialog_anim.is_animating(now)
            || self.covers.animating(now)
            || self.strip.is_animating(now)
            || match &self.screen {
                Screen::Main(library) => library.transitioning(now),
                _ => false,
            }
    }

    /// Доли переходов для видов в этом кадре.
    fn moment(&self) -> Moment {
        let collapsed = anim::progress(&self.sidebar, self.now);
        Moment {
            now: self.now,
            page: anim::progress(&self.page, self.now),
            sidebar: library::SIDEBAR + (library::SIDEBAR_COLLAPSED - library::SIDEBAR) * collapsed,
            top: page_top(anim::progress(&self.strip, self.now)),
        }
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.dialog_shown = Some(dialog);
        self.dialog_anim.go_mut(true, Instant::now());
    }

    fn close_dialog(&mut self) {
        // Копия статистики, которую не подтвердили, выбрасывается.
        if self.dialog == Some(Dialog::ConfirmListenRestore)
            && let Screen::Main(library) = &mut self.screen
        {
            library.listen_discard_restore();
        }
        if self.dialog.take().is_some() {
            self.dialog_anim.go_mut(false, Instant::now());
        }
    }

    /// Версию запомнили при запуске: окно покажется на главном экране, если
    /// программу обновили; при первом запуске версия просто запоминается.
    fn whats_new_start(&mut self, start: WhatsNewStart) -> Task<Message> {
        match start {
            WhatsNewStart::Seen => Task::none(),
            WhatsNewStart::Fresh | WhatsNewStart::Updated => {
                self.whats_new_pending = start == WhatsNewStart::Updated;
                self.show_whats_new();
                Task::perform(mark_whats_new_seen(), |_| Message::Noop)
            }
        }
    }

    /// Показывает отложенное «Что нового», когда открыт главный экран и
    /// поверх нет другого диалога.
    fn show_whats_new(&mut self) {
        if self.whats_new_pending
            && self.dialog.is_none()
            && matches!(self.screen, Screen::Main(_))
            && crate::changelog::current().is_some()
        {
            self.whats_new_pending = false;
            self.open_dialog(Dialog::WhatsNew);
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id) => {
                self.window = id;
                return id.map_or_else(Task::none, |id| {
                    // Спрятанное до открытия окно не показываем.
                    let reveal = if self.hidden {
                        Task::none()
                    } else {
                        fit::show(id, self.scale_factor(id))
                    };
                    Task::batch([
                        reveal,
                        window::size(id).map(Message::WindowResized),
                        window::run(id, native_handle).map(Message::NativeHandle),
                        window::scale_factor(id).map(Message::Dpi),
                    ])
                });
            }
            Message::Dpi(dpi) => return self.set_dpi(dpi),
            Message::DpiChanged(id, dpi) => {
                if self.window == Some(id) {
                    return self.set_dpi(dpi);
                }
            }
            Message::AnyResized(id, size) => {
                // Размер мини-плеера главному окну не нужен.
                if self.window == Some(id) {
                    return self.handle(Message::WindowResized(size));
                }
                // Мини-плеер всегда своего размера, что бы с ним ни сделала система.
                if self.mini == Some(id)
                    && mini::needs_resize(size, self.mini_prefs.size(), &mut self.mini_resizes)
                {
                    return window::resize(id, self.mini_prefs.size());
                }
            }
            Message::CloseRequested(id) => {
                return if self.mini == Some(id) {
                    self.close_mini(false)
                } else {
                    self.request_close()
                };
            }
            Message::MiniOpen => return self.open_mini(),
            Message::MiniPin => {
                self.mini_pinned = !self.mini_pinned;
                if let Some(id) = self.mini {
                    return window::set_level(id, mini::level(self.mini_pinned));
                }
            }
            Message::MiniExpand => return self.close_mini(true),
            Message::MiniClose => return self.close_mini(false),
            Message::MiniDrag => {
                if let Some(id) = self.mini {
                    return window::drag(id);
                }
            }
            Message::MiniMoved(id, point) => {
                if self.mini == Some(id) {
                    self.mini_prefs.moved(point);
                }
            }
            Message::NativeHandle(hwnd) => {
                if let Some(hwnd) = hwnd {
                    drag_pulse::set_window(hwnd);
                    win_dpi::install(hwnd);
                }
                self.hwnd = hwnd;
            }
            Message::MiniHandle(hwnd) => {
                if let Some(hwnd) = hwnd {
                    win_dpi::install(hwnd);
                    // Запомненное место могло быть на мониторе, которого уже нет.
                    win_dpi::pull_to_screen(hwnd);
                }
            }
            Message::Media(command) => {
                let http = self.http.as_ref().ok();
                if let Screen::Main(library) = &mut self.screen {
                    let (task, _) = library.update(library::Message::Media(command), http);
                    return task.map(Message::Library);
                }
            }
            Message::WindowResized(size) => {
                let moved = self.size != size;
                self.size = size;
                if let Screen::Main(library) = &mut self.screen {
                    // Панель стоит над значком, а он сдвинулся.
                    if moved {
                        library.close_sound_panel();
                    }
                    library.resized(size.height);
                }
                // Сворачивание и разворачивание всегда приходят как Resized:
                // узнаём, свёрнуто ли окно (у окна без рамки размер свёрнутого
                // не нулевой, iced сам рисовать не перестанет).
                let minimized =
                    self.with_window(|id| window::is_minimized(id).map(Message::Minimized));
                // У развёрнутого окна нет ни полос для изменения размера, ни
                // скруглённых углов. В macOS то и другое делает система.
                if cfg!(target_os = "macos") {
                    return minimized;
                }
                return Task::batch([
                    minimized,
                    self.with_window(|id| window::is_maximized(id).map(Message::Maximized)),
                    self.with_window(|id| window::mode(id).map(Message::WindowMode)),
                ]);
            }
            Message::SaveVolume => {
                // Пока сообщение шло, громкость могли уже записать.
                if self.volume_unsaved {
                    return self.save_prefs();
                }
            }
            Message::Minimized(state) => {
                self.minimized = state.unwrap_or(false);
                self.apply_paused();
            }
            Message::TrimMemory => {
                // Пока сообщение шло, окно могли показать.
                if self.trim_due() {
                    trim::release();
                    self.trimmed = true;
                }
            }
            Message::TrimStartup => {
                // Пока сообщение шло, окно могли спрятать.
                if self.startup_trim_due() {
                    trim::release();
                    self.startup_trimmed = true;
                }
            }
            Message::Maximized(maximized) => self.maximized = maximized,
            Message::WindowMode(mode) => self.fullscreen = mode == window::Mode::Fullscreen,
            Message::DragWindow => {
                drag_pulse::start();
                return self.with_window(window::drag);
            }
            #[cfg(not(target_os = "macos"))]
            Message::ToggleMaximize => return self.with_window(window::toggle_maximize),
            #[cfg(not(target_os = "macos"))]
            Message::Minimize => return self.with_window(|id| window::minimize(id, true)),
            Message::CloseWindow => return self.request_close(),
            Message::Exit => return self.close(),
            // Значок выключен в настройках (или его успели выключить между
            // попытками): спрятанному окну вернуться неоткуда, показываем.
            Message::TrayInit(_) if !self.prefs.tray_icon => {
                if self.hidden {
                    return self.show_window();
                }
            }
            Message::TrayInit(_) if self.tray.is_some() => {}
            Message::TrayInit(attempt) => match tray::Tray::create() {
                Ok(tray) => {
                    self.tray = Some(tray);
                    self.settings.tray = true;
                }
                // Служба значков может подняться позже: пока окно спрятано,
                // оно остаётся спрятанным до последней неудачной попытки.
                Err(err) if err.retry && attempt + 1 < tray::ATTEMPTS => {
                    return Task::perform(tokio::time::sleep(tray::RETRY_EVERY), move |()| {
                        Message::TrayInit(attempt + 1)
                    });
                }
                Err(err) => {
                    // Без трея работаем как раньше: крестик закрывает программу.
                    let _ = writeln!(
                        std::io::stderr(),
                        "Предупреждение: значок в трее недоступен: {}",
                        err.text
                    );
                    if self.hidden {
                        return self.show_window();
                    }
                }
            },
            Message::Tray(action) => return self.tray_action(action),
            Message::ShowRequested => return self.show_window(),
            Message::AutostartLoaded(result) => {
                self.settings.autostart = result.unwrap_or(false);
            }
            Message::ToggleAutostart => {
                let enable = !self.settings.autostart;
                // При проверке (хуки или профиль проверок) в систему ничего не пишем.
                if storage::test_run() {
                    self.settings.autostart = enable;
                } else {
                    return Task::perform(set_autostart(enable), move |result| {
                        Message::AutostartSet(enable, result)
                    });
                }
            }
            Message::AutostartSet(enable, result) => match result {
                Ok(()) => self.settings.autostart = enable,
                Err(text) => self.show_toast(text),
            },
            Message::ToggleHistorySync => {
                let prefs = Prefs {
                    history_sync: !self.prefs.history_sync,
                    ..self.prefs
                };
                let save = self.change_prefs(prefs);
                let sync = self.history_sync_switched();
                return Task::batch([save, sync]);
            }
            Message::SetTrayIcon(tray_icon) => {
                return self.change_prefs(Prefs {
                    tray_icon,
                    ..self.prefs
                });
            }
            Message::ToggleCloseToTray => {
                let prefs = Prefs {
                    close_to_tray: !self.prefs.close_to_tray,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            #[cfg(not(target_os = "macos"))]
            Message::ResizeWindow(direction) => {
                drag_pulse::start();
                return self.with_window(|id| window::drag_resize(id, direction));
            }
            Message::Tick(now) => {
                self.now = now;
                return self.tick(now);
            }
            Message::Focus(id, focused) => {
                if focused {
                    self.focus = Some(id);
                    if self.window == Some(id) {
                        self.back_from_dock();
                    }
                } else if self.focus == Some(id) {
                    self.focus = None;
                }
                self.sync_focus();
            }
            Message::DockHide(windowed) => {
                if self.docked == dock::Stage::Closing {
                    self.docked = dock::Stage::Hidden;
                    return Task::future(async move {
                        dock::stay_hidden().await;
                        Message::DockBack(windowed)
                    });
                }
            }
            Message::DockBack(windowed) => {
                if self.docked == dock::Stage::Hidden {
                    if windowed {
                        self.docked = dock::Stage::Out;
                        return self.show_window();
                    }
                    self.back_from_dock();
                }
            }
            Message::Frame(now) => {
                self.now = now;
                let focused = self.focused();
                if let Screen::Main(library) = &mut self.screen {
                    return library
                        .frame(now, self.prefs.visualizer && focused)
                        .map(Message::Library);
                }
            }
            Message::Key(event) => return self.key(event),
            Message::Escape => return self.escape(),
            Message::Noop => {}
            Message::OpenUrl(url) => {
                if let Err(err) = open::that_detached(&url) {
                    self.show_toast(format!("Не удалось открыть браузер: {err}. Адрес: {url}"));
                }
            }

            Message::TokenLoaded(result) => return self.token_loaded(result),
            Message::Retry => return self.retry(),
            Message::ToggleHelp => {
                if let Screen::Problem(problem) = &mut self.screen {
                    problem.show_help = !problem.show_help;
                }
            }

            Message::CodeReceived(result) => return self.code_received(result),
            Message::NewCode => return self.start_login(None),
            Message::CopyCode => {
                if let Screen::Login(login) = &mut self.screen
                    && let Some(code) = login.code()
                {
                    let code = code.user_code.clone();
                    login.copied_until = Some(Instant::now() + COPIED_FOR);
                    return iced::clipboard::write(code);
                }
            }
            Message::TokenReceived(result) => return self.token_received(result),
            Message::LoginChecked(token, result) => return self.login_checked(token, result),
            Message::TokenSaved(token, status, result) => {
                return self.token_saved(token, status, result);
            }

            Message::StatusChecked(token, result) => return self.status_checked(token, result),
            Message::OfflineStart(token, failure, data) => {
                return self.offline_start(token, &failure, data);
            }
            Message::CheckSlow(token, data) => return self.check_slow(token, data),
            Message::Probed(token, result) => return self.probed(&token, result),
            Message::NetTick => return self.net_tick(),
            Message::Recheck => {
                if let Screen::Paywall(paywall) = &mut self.screen
                    && !paywall.checking
                {
                    paywall.checking = true;
                    paywall.error = None;
                    let token = paywall.token.clone();
                    return self.check_status(token);
                }
            }
            Message::Logout => return self.logout(),
            Message::LoggedOut(token, result) => match result {
                // Отзываем только после удаления с компьютера, как в CLI.
                Ok(()) => {
                    // Кэш чужих прослушиваний принадлежит аккаунту: удаляем.
                    let forget = Task::perform(library::forget_history_cache(), |()| Message::Noop);
                    // Последняя очередь тоже принадлежит аккаунту.
                    let queue = Task::perform(
                        queue_store::remove_in_background(queue_store::system_path()),
                        |()| Message::Noop,
                    );
                    return Task::batch([
                        self.start_login(None),
                        self.revoke_in_background(token),
                        forget,
                        queue,
                    ]);
                }
                Err(failure) => self.show_toast(format!("Выйти не удалось: {}", failure.text)),
            },

            Message::ConfigLoaded(
                prefs,
                plugins,
                discord_override,
                genius_override,
                wave_settings,
                mini_prefs,
                eq,
                sync,
                download_dir,
                whats_new,
                volume,
            ) => {
                // Из файла: записывать обратно нечего.
                self.volume = volume;
                if let Screen::Main(library) = &mut self.screen {
                    library.set_volume(volume);
                }
                let whats_new = self.whats_new_start(whats_new);
                self.discord_override = discord_override;
                self.genius_override = genius_override;
                self.sync_cfg = sync;
                self.sync_cfg_ready = true;
                // С тестовыми хуками папка только из хука: настоящую не трогаем.
                self.download_dir = if storage::test_hooks_active() {
                    std::env::var_os("PLASTINKA_TEST_DOWNLOAD_DIR")
                        .filter(|dir| !dir.is_empty())
                        .map(PathBuf::from)
                } else {
                    download_dir
                };
                if let Screen::Main(library) = &mut self.screen {
                    library.set_download_dir(self.download_dir.clone());
                }
                self.apply_eq(eq);
                // Открытый мини-плеер уже стоит где стоит: берём только раскладку
                // и положение на следующее открытие.
                if self.mini.is_none() {
                    self.mini_prefs = mini_prefs;
                }
                if let Screen::Main(library) = &mut self.screen {
                    library.set_wave_settings(wave_settings.clone());
                }
                self.wave_settings = wave_settings;
                let rescaled = prefs.scale != self.prefs.scale;
                // Вид меню при запуске — без анимации.
                self.sidebar = anim::settled(prefs.sidebar_collapsed, anim::PANEL);
                self.apply_prefs(*prefs);
                // Окно могло открыться раньше, чем прочитался конфиг.
                let offline = match &mut self.screen {
                    Screen::Main(library) => library
                        .set_offline_prefs(prefs.offline)
                        .map(Message::Library),
                    _ => Task::none(),
                };
                let plugins = self.apply_plugins(plugins);
                // Полоса сверху при запуске тоже встаёт сразу.
                self.strip = anim::settled(self.plugins.title_shown(), anim::PANEL);
                // Значок создаётся только теперь: он может быть выключен.
                let tray = Task::done(Message::TrayInit(0));
                let history = self.bind_history_sync();
                let check = self.auto_update_check();
                if rescaled {
                    return Task::batch([
                        plugins,
                        tray,
                        history,
                        check,
                        whats_new,
                        offline,
                        self.refresh_size(),
                    ]);
                }
                return Task::batch([plugins, tray, history, check, whats_new, offline]);
            }
            Message::SetSyncEnabled(on) => {
                self.sync_cfg.enabled = Some(on);
                self.sync_failed = false;
                return self.save_prefs();
            }
            Message::SetSyncName(name) => {
                self.sync_cfg.device_name = (!name.trim().is_empty()).then_some(name);
                return self.save_prefs();
            }
            Message::SetSyncDelay(ms) => {
                self.sync_cfg.delay_ms =
                    Some(ms.clamp(-config::SYNC_DELAY_LIMIT, config::SYNC_DELAY_LIMIT));
                return self.save_prefs();
            }
            Message::OpenSyncSettings => {
                if let Screen::Main(library) = &mut self.screen {
                    library.close_together_panel();
                }
                let open = self
                    .settings
                    .update(settings::Msg::Open(settings::Category::Together));
                let nav = Task::done(Message::Library(library::Message::Nav(
                    library::Section::Settings,
                )));
                return nav.chain(open);
            }
            Message::SetPlugins(plugins) => {
                // «Не нравится» — запись в аккаунт: сначала согласие.
                if plugins.dislike && !self.plugins.dislike {
                    self.open_dialog(Dialog::SloplessConsent);
                    return Task::none();
                }
                let task = self.apply_plugins(plugins);
                return Task::batch([task, self.save_prefs()]);
            }
            Message::AllowDislike => {
                self.close_dialog();
                let plugins = PluginSettings {
                    dislike: true,
                    ..self.plugins.clone()
                };
                let task = self.apply_plugins(plugins);
                return Task::batch([task, self.save_prefs()]);
            }
            Message::ToggleSidebar => {
                let prefs = Prefs {
                    sidebar_collapsed: !self.prefs.sidebar_collapsed,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetAccent(accent) => {
                let prefs = Prefs {
                    accent,
                    ..self.prefs
                };
                self.palette.sync(accent);
                return self.change_prefs(prefs);
            }
            Message::SetTheme(family) => {
                let prefs = Prefs {
                    theme: family,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetThemeMode(mode) => {
                let prefs = Prefs {
                    theme_mode: mode,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SystemTone(mode) => {
                self.system_tone = theme::Tone::from_system(mode);
                self.sync_scheme();
            }
            Message::Palette(message) => return self.palette_message(message),
            Message::Settings(message) => return self.settings_message(message),
            Message::OpenWhatsNew => {
                self.close_dialog();
                let open = self
                    .settings
                    .update(settings::Msg::Open(settings::Category::WhatsNew));
                let nav = Task::done(Message::Library(library::Message::Nav(
                    library::Section::Settings,
                )));
                return nav.chain(open);
            }
            Message::OpenEqualizer => {
                // Сначала раздел окна, потом страница и прокрутка в начало.
                let open = self
                    .settings
                    .update(settings::Msg::Open(settings::Category::Equalizer));
                let nav = Task::done(Message::Library(library::Message::Nav(
                    library::Section::Settings,
                )));
                return nav.chain(open);
            }
            Message::Zoom(zoom) => {
                let scale = match zoom {
                    Zoom::In => self.prefs.scale.saturating_add(config::SCALE_STEP),
                    Zoom::Out => self.prefs.scale.saturating_sub(config::SCALE_STEP),
                    Zoom::Reset => config::SCALE_DEFAULT,
                }
                .clamp(config::SCALE_MIN, config::SCALE_MAX);
                if scale == self.prefs.scale {
                    return Task::none();
                }
                let prefs = Prefs {
                    scale,
                    ..self.prefs
                };
                return Task::batch([self.change_prefs(prefs), self.refresh_size()]);
            }
            Message::SetAudioQuality(quality) => {
                let prefs = Prefs {
                    quality,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetDiscord(settings) => {
                let prefs = Prefs {
                    discord: settings,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetLyricsLrclib(lyrics_lrclib) => {
                let prefs = Prefs {
                    lyrics_lrclib,
                    ..self.prefs
                };
                let save = self.change_prefs(prefs);
                // Открытая панель текста перезапрашивает его сразу.
                let sync = match &mut self.screen {
                    Screen::Main(library) => library.lyrics_sync().map(Message::Library),
                    _ => Task::none(),
                };
                return Task::batch([save, sync]);
            }
            Message::SetLyricsGenius(lyrics_genius) => {
                let prefs = Prefs {
                    lyrics_genius,
                    ..self.prefs
                };
                let save = self.change_prefs(prefs);
                let sync = match &mut self.screen {
                    Screen::Main(library) => library.lyrics_sync().map(Message::Library),
                    _ => Task::none(),
                };
                return Task::batch([save, sync]);
            }
            Message::SetNormalize(normalize) => {
                let prefs = Prefs {
                    normalize,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetOffline(offline) => {
                return self.change_prefs(Prefs {
                    offline,
                    ..self.prefs
                });
            }
            Message::ClearOffline => {
                self.close_dialog();
                let clear = match &mut self.screen {
                    Screen::Main(library) => library.offline_clear().map(Message::Library),
                    _ => Task::none(),
                };
                // Иначе всё скачается снова.
                let save = self.change_prefs(Prefs {
                    offline: crate::offline::Prefs {
                        liked: false,
                        played: false,
                        ..self.prefs.offline
                    },
                    ..self.prefs
                });
                return Task::batch([clear, save]);
            }
            Message::ToggleVisualizer => {
                let prefs = Prefs {
                    visualizer: !self.prefs.visualizer,
                    ..self.prefs
                };
                return self.change_prefs(prefs);
            }
            Message::SetTimelineTop(timeline_top) => {
                return self.change_prefs(Prefs {
                    timeline_top,
                    ..self.prefs
                });
            }
            Message::ToggleAutoUpdate => {
                let prefs = Prefs {
                    auto_update: !self.prefs.auto_update,
                    ..self.prefs
                };
                let enabled = prefs.auto_update;
                let save = self.change_prefs(prefs);
                // Включили — проверяем сразу, а не через 6 часов.
                return if enabled {
                    Task::batch([save, self.auto_update_check()])
                } else {
                    save
                };
            }
            Message::UpdateAuto => return self.auto_update_check(),
            Message::UpdateCheck => {
                if self.settings.update.start_check() {
                    return Task::perform(check_update(), |result| {
                        Message::UpdateChecked(true, result)
                    });
                }
            }
            Message::UpdateChecked(manual, result) => {
                if let Some(version) = self.settings.update.finish_check(result, manual)
                    && self.update_toasted.as_deref() != Some(version.as_str())
                {
                    self.show_toast(format!(
                        "Доступна Plastinka {version} — Настройки → Обновления"
                    ));
                    self.update_toasted = Some(version);
                }
            }
            Message::UpdateInstall => {
                if let Some(package) = self.settings.update.start_install() {
                    return Task::perform(install_update(package), Message::UpdateInstalled);
                }
            }
            Message::UpdateInstalled(result) => self.settings.update.installed(result),
            Message::UpdateRestart => {
                if let Some(exe) = self.settings.update.restart_target() {
                    match update::restart(&exe) {
                        // Обычный выход окна: все сохранения успевают пройти.
                        Ok(()) => return self.close(),
                        Err(err) => {
                            self.show_toast(format!("Не удалось перезапустить: {err}"));
                        }
                    }
                }
            }
            Message::PrefsSaved(result) => {
                self.saving = false;
                if let Err(failure) = result {
                    self.save_again = false;
                    self.show_toast(format!("Не удалось сохранить настройки: {}", failure.text));
                } else if std::mem::take(&mut self.save_again) {
                    return self.save_prefs();
                }
            }

            Message::OpenDialog(dialog) => self.open_dialog(dialog),
            Message::CloseDialog => self.close_dialog(),
            Message::CoverLoaded(key, bytes) => {
                let http = self.http.as_ref().ok();
                return self.covers.finished(key, bytes, http);
            }
            Message::BigCoverLoaded(uri, big) => {
                self.covers.big_finished(uri, big);
                // Оттенок обложки заменяет предварительный цвет из метаданных.
                if let Screen::Main(library) = &mut self.screen {
                    library.sync_wave_tint(&self.covers, Instant::now());
                }
            }
            Message::Library(message) => {
                // «Забыть» устройство: из конфига убирает окно, секрет — служба.
                let forget = if let library::Message::Together(library::TogetherMsg::Forget(id)) =
                    &message
                {
                    self.sync_cfg.forget(id);
                    self.save_prefs()
                } else {
                    Task::none()
                };
                if matches!(self.screen, Screen::Main(_)) {
                    let update = self.update_library(message);
                    return Task::batch([update, forget]);
                }
            }
        }
        Task::none()
    }

    /// Сообщение библиотеке и всё, что из него следует для приложения.
    fn update_library(&mut self, message: library::Message) -> Task<Message> {
        let Screen::Main(library) = &mut self.screen else {
            return Task::none();
        };
        let http = self.http.as_ref().ok();
        let (task, effect) = library.update(message, http);
        let task = task.map(Message::Library);
        library.sync_wave_tint(&self.covers, self.now);
        let covers = Task::batch([
            self.covers.show(library.visible_covers(), http),
            self.covers.want_big(library.fullscreen_cover(), http),
            self.covers.want_big(library.wave_cover(), http),
            self.covers
                .want_big(self.mini.and(library.mini_cover()), http),
        ]);
        let effect = match effect {
            Some(library::Effect::Relogin) => self.relogin(),
            Some(library::Effect::Toast(text)) => {
                self.show_toast(text);
                Task::none()
            }
            Some(library::Effect::OpenDialog(dialog)) => {
                self.open_dialog(dialog);
                Task::none()
            }
            Some(library::Effect::DialogDone(toast)) => {
                self.close_dialog();
                if let Some(text) = toast {
                    self.show_toast(text);
                }
                Task::none()
            }
            Some(library::Effect::OpenMini) => self.open_mini(),
            Some(library::Effect::WaveSettings(settings)) => {
                self.wave_settings = settings;
                self.save_prefs()
            }
            Some(library::Effect::DownloadDir(dir)) => {
                self.show_toast(format!("Папка для файлов: {}", dir.display()));
                self.download_dir = Some(dir);
                self.save_prefs()
            }
            Some(library::Effect::TogetherPaired(device)) => {
                self.sync_cfg.remember(device);
                self.save_prefs()
            }
            None => Task::none(),
        };
        let check = match &mut self.screen {
            Screen::Main(library) => library.take_net_check(),
            _ => false,
        };
        let probe = if check { self.probe() } else { Task::none() };
        Task::batch([task, covers, effect, probe])
    }

    /// Новые настройки плагинов: окну — тоже.
    fn apply_plugins(&mut self, plugins: PluginSettings) -> Task<Message> {
        self.plugins = plugins;
        self.strip
            .go_mut(self.plugins.title_shown(), Instant::now());
        let Screen::Main(library) = &mut self.screen else {
            return Task::none();
        };
        let task = library.plugins_changed(&self.plugins).map(Message::Library);
        library.sync_wave_tint(&self.covers, Instant::now());
        let cover = self
            .covers
            .want_big(library.wave_cover(), self.http.as_ref().ok());
        // Плагину статистики нужны данные устройства для синхронизации.
        let sync = self.bind_sync();
        Task::batch([task, cover, sync])
    }

    fn apply_prefs(&mut self, prefs: Prefs) {
        self.sidebar.go_mut(prefs.sidebar_collapsed, Instant::now());
        theme::set_accent(prefs.accent);
        if let Screen::Main(library) = &mut self.screen {
            library.set_sound(prefs.quality, prefs.normalize);
            library.set_lyrics_lrclib(prefs.lyrics_lrclib);
            library.set_history_sync(prefs.history_sync);
            library.set_lyrics_genius(
                prefs.lyrics_genius,
                crate::lyrics::genius::token(self.genius_override.as_deref()),
            );
        }
        self.prefs = prefs;
        self.sync_scheme();
    }

    /// Итоговый тон: выбранный в настройках или тон системы.
    fn tone(&self) -> theme::Tone {
        self.prefs.theme_mode.tone(self.system_tone)
    }

    /// Применяет семейство и тон: общая схема цветов и тема iced.
    fn sync_scheme(&mut self) {
        theme::set_scheme(self.prefs.theme, self.tone());
        self.theme = theme::theme();
    }

    /// Экран настроек. «Сбросить всё» возвращает значения по умолчанию и
    /// применяет их так же, как обычное изменение каждой настройки.
    fn settings_message(&mut self, message: settings::Msg) -> Task<Message> {
        match message {
            settings::Msg::ResetAll => {}
            settings::Msg::Eq(message) => return self.eq_message(message),
            message => return self.settings.update(message),
        }
        self.close_dialog();
        let prefs = settings::reset_prefs(
            &self.prefs,
            self.discord_override.as_deref(),
            self.genius_override.as_deref(),
        );
        let rescaled = prefs.scale != self.prefs.scale;
        self.palette.sync(prefs.accent);
        let plugins = self.apply_plugins(PluginSettings::default());
        self.apply_eq(settings::reset_eq(&self.eq));
        let save = self.change_prefs(prefs);
        // Открытая панель текста перезапрашивает его (LRCLib мог включиться):
        // после `change_prefs`, когда новое значение уже у главного экрана.
        let lyrics = match &mut self.screen {
            Screen::Main(library) => library.lyrics_sync().map(Message::Library),
            _ => Task::none(),
        };
        let size = if rescaled {
            self.refresh_size()
        } else {
            Task::none()
        };
        let history = self.history_sync_switched();
        Task::batch([plugins, lyrics, save, size, history])
    }

    /// Страница эквалайзера. Параметры сразу уходят плееру, а в
    /// `config.toml` пишутся только по отпусканию и дискретным действиям.
    fn eq_message(&mut self, message: settings::EqMsg) -> Task<Message> {
        let opens_name = matches!(message, settings::EqMsg::NameOpen);
        let effect = settings::update_eq(&mut self.eq, &mut self.settings.eq_name, message);
        if effect.apply
            && let Screen::Main(library) = &mut self.screen
        {
            library.set_equalizer(self.eq.settings);
        }
        let focus = if opens_name && self.settings.eq_name.open {
            settings::State::focus_eq_name()
        } else {
            Task::none()
        };
        let save = if effect.save {
            self.save_prefs()
        } else {
            Task::none()
        };
        Task::batch([focus, save])
    }

    /// Новые параметры эквалайзера: окну и плееру.
    fn apply_eq(&mut self, eq: EqState) {
        self.eq = eq;
        if let Screen::Main(library) = &mut self.screen {
            library.set_equalizer(self.eq.settings);
        }
    }

    /// Палитра своего акцента. Перетаскивание только показывает цвет
    /// (во всём окне), запись в `config.toml` — когда кнопку отпустили.
    fn palette_message(&mut self, message: palette::Msg) -> Task<Message> {
        use palette::Msg;
        match message {
            Msg::Toggle => {
                self.palette.open = !self.palette.open;
                if self.palette.open {
                    self.palette.sync(self.prefs.accent);
                }
                Task::none()
            }
            Msg::Field(x, y) => {
                self.palette.pick(x, y);
                self.preview_accent();
                Task::none()
            }
            Msg::Hue(x) => {
                self.palette.pick_hue(x);
                self.preview_accent();
                Task::none()
            }
            Msg::Released => {
                if self.palette.take_dirty() {
                    self.save_prefs()
                } else {
                    Task::none()
                }
            }
            Msg::Hex(text) => match self.palette.input(text) {
                Some(accent) if accent != self.prefs.accent => {
                    let prefs = Prefs {
                        accent,
                        ..self.prefs
                    };
                    self.change_prefs(prefs)
                }
                _ => Task::none(),
            },
        }
    }

    /// Цвет из палитры сразу становится акцентом окна, но не пишется на диск.
    fn preview_accent(&mut self) {
        let accent = self.palette.accent();
        if accent != self.prefs.accent {
            self.prefs.accent = accent;
            theme::set_accent(accent);
            self.theme = theme::theme();
        }
    }

    /// Новые настройки: применить и записать в `config.toml`.
    fn change_prefs(&mut self, prefs: Prefs) -> Task<Message> {
        let icon = self.prefs.tray_icon;
        self.apply_prefs(prefs);
        let offline = match &mut self.screen {
            Screen::Main(library) => library
                .set_offline_prefs(prefs.offline)
                .map(Message::Library),
            _ => Task::none(),
        };
        let tray = if icon == prefs.tray_icon {
            Task::none()
        } else if prefs.tray_icon {
            Task::done(Message::TrayInit(0))
        } else {
            self.tray = None;
            self.settings.tray = false;
            Task::none()
        };
        Task::batch([tray, offline, self.save_prefs()])
    }

    /// Пишет настройки. Пока идёт запись, новая не начинается: иначе старая
    /// могла бы закончиться позже и затереть новые значения.
    fn save_prefs(&mut self) -> Task<Message> {
        // Громкость уйдёт с этой записью. Снимаем и тогда, когда писать нельзя:
        // иначе таймер тикал бы вечно.
        self.volume_unsaved = false;
        // С фальшивым токеном окно в `config.toml` не пишет.
        if storage::test_hooks_active() {
            return Task::none();
        }
        if self.saving {
            self.save_again = true;
            return Task::none();
        }
        self.saving = true;
        Task::perform(
            save_prefs(
                (self.prefs, self.volume),
                self.plugins.clone(),
                self.eq.clone(),
                self.wave_settings.clone(),
                self.mini_prefs,
                self.sync_cfg.clone(),
                self.download_dir.clone(),
            ),
            Message::PrefsSaved,
        )
    }

    /// Размер окна в единицах раскладки меняется вместе с масштабом.
    fn refresh_size(&self) -> Task<Message> {
        self.with_window(|id| window::size(id).map(Message::WindowResized))
    }

    fn with_window(&self, task: impl FnOnce(window::Id) -> Task<Message>) -> Task<Message> {
        self.window.map_or_else(Task::none, task)
    }

    /// Открывает мини-плеер из нижнего плеера. Главное окно сворачивается
    /// (мини-плеер занимает его место), его возвращает «развернуть» или
    /// крестик мини-плеера.
    fn open_mini(&mut self) -> Task<Message> {
        let on_main = matches!(self.screen, Screen::Main(_));
        if !mini::should_open(on_main, self.mini.is_some()) {
            return Task::none();
        }
        let (id, open) = window::open(mini::settings(&self.mini_prefs, self.mini_pinned));
        self.mini = Some(id);
        self.mini_resizes = 0;
        let http = self.http.as_ref().ok();
        let cover = match &self.screen {
            Screen::Main(library) => self.covers.want_big(library.mini_cover(), http),
            _ => Task::none(),
        };
        Task::batch([
            open.discard()
                .chain(window::run(id, native_handle).map(Message::MiniHandle)),
            self.with_window(|main| window::minimize(main, true)),
            cover,
        ])
    }

    /// Закрывает мини-плеер и возвращает главное окно (`focus` — на передний
    /// план). Положение окна запоминается.
    fn close_mini(&mut self, focus: bool) -> Task<Message> {
        let Some(id) = self.mini.take() else {
            return Task::none();
        };
        // Закрытое окно `Unfocused` может не прислать.
        if self.focus == Some(id) {
            self.focus = None;
            self.sync_focus();
        }
        let restore = self.with_window(|main| {
            if focus {
                Task::batch([window::minimize(main, false), window::gain_focus(main)])
            } else {
                window::minimize(main, false)
            }
        });
        Task::batch([window::close(id), restore, self.save_prefs()])
    }

    /// Мини-плеер сам закрывается, когда главное окно ушло с главного экрана
    /// (выход из аккаунта).
    fn sync_mini(&mut self) -> Task<Message> {
        let on_main = matches!(self.screen, Screen::Main(_));
        if self.closing || !mini::should_close(on_main, self.mini.is_some()) {
            return Task::none();
        }
        self.close_mini(true)
    }

    /// Закрывает окно. Несохранённый токен сначала отзывается, но не дольше
    /// [`REVOKE_ON_CLOSE`]: без сети окно всё равно закроется.
    fn close(&mut self) -> Task<Message> {
        // Значок убираем до выхода: иначе Windows оставит его до наведения мыши.
        self.tray = None;
        // Статус в Discord очищается до закрытия окна и больше не появляется.
        self.discord = None;
        // Время прослушивания: файл небольшой, пишем до выхода синхронно. Если
        // свои данные изменились, их выгрузка в DataSync идёт не дольше
        // [`SYNC_ON_CLOSE`]: без сети окно всё равно закроется.
        let sync_exit = if let Screen::Main(library) = &mut self.screen {
            library.listen_shutdown();
            // Последняя очередь: тоже сразу, при следующем запуске встанет на паузу.
            library.queue_shutdown();
            // Статистика и история выгружаются вместе, под одним сроком.
            match (library.sync_exit(), library.history_sync_exit()) {
                (None, None) => None,
                (Some(job), None) | (None, Some(job)) => Some(job),
                (Some(stats), Some(history)) => {
                    let both: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                        Box::pin(async move {
                            tokio::join!(stats, history);
                        });
                    Some(both)
                }
            }
        } else {
            None
        };
        let uploading = sync_exit.is_some();
        let after = match sync_exit {
            Some(job) => Task::perform(
                async move {
                    let _ = tokio::time::timeout(SYNC_ON_CLOSE, job).await;
                },
                |()| Message::Exit,
            ),
            None => Task::done(Message::Exit),
        };
        // Собеседник узнаёт о выходе (`bye shutdown`), служба останавливается.
        self.sync = None;
        // Статус, Discord и прочее после этого заново не заводятся.
        self.closing = true;
        // Мини-плеер закрывается вместе с главным окном: положение
        // запоминается до выхода. Так же и не записанная ещё громкость.
        let mini = self.mini.take().is_some();
        if mini || self.volume_unsaved {
            // Выходим только после записи: иначе выход оборвёт её.
            return self.save_prefs().chain(after);
        }
        if uploading {
            // Выход придёт сообщением `Exit` и закончит остальное (отзыв токена).
            return after;
        }
        let (Some(token), Ok(http)) = (self.unsaved.take(), self.http()) else {
            return iced::exit();
        };
        Task::perform(
            async move {
                let _ = tokio::time::timeout(REVOKE_ON_CLOSE, revoke(http, token)).await;
            },
            |()| Message::Exit,
        )
    }

    /// Систему просили вернуть программу (док, Cmd+Tab): окно уже на виду.
    fn back_from_dock(&mut self) {
        if self.docked == dock::Stage::Hidden {
            self.docked = dock::Stage::Out;
            self.hidden = false;
            self.apply_paused();
        }
    }

    /// Крестик главного окна: с треем и включённой настройкой окно прячется
    /// (музыка играет), иначе программа закрывается. В macOS трей не нужен:
    /// окно возвращает док.
    fn request_close(&mut self) -> Task<Message> {
        let returns = dock::RETURNS_WINDOW || self.tray.is_some();
        if returns && self.prefs.close_to_tray && !self.closing {
            return self.hide_window();
        }
        self.close()
    }

    /// Прячет главное окно в трей. Где окно скрыть нельзя (Wayland), оно
    /// закрывается совсем и открывается заново при показе.
    fn hide_window(&mut self) -> Task<Message> {
        if self.hidden {
            return Task::none();
        }
        self.hidden = true;
        self.apply_paused();
        if self.focus.is_some() && self.focus == self.window {
            self.focus = None;
            self.sync_focus();
        }
        let Some(id) = self.window else {
            return Task::none();
        };
        if tray::hide_by_closing() {
            self.window = None;
            window::close(id)
        } else if dock::RETURNS_WINDOW && self.mini.is_none() {
            self.docked = dock::Stage::Closing;
            window::mode(id).then(move |mode| {
                // Из полноэкранного режима `Mode::Hidden` вывел бы окно.
                if mode == window::Mode::Fullscreen {
                    return Task::done(Message::DockHide(false));
                }
                let closed = async {
                    tokio::time::sleep(dock::CLOSES_IN).await;
                    Message::DockHide(true)
                };
                window::set_mode(id, window::Mode::Hidden).chain(Task::future(closed))
            })
        } else {
            // С программой целиком пропал бы и мини-плеер.
            window::set_mode(id, window::Mode::Hidden)
        }
    }

    /// Показывает главное окно: из трея, из свёрнутого или просто поднимает
    /// его, если оно на виду.
    fn show_window(&mut self) -> Task<Message> {
        let was_hidden = std::mem::replace(&mut self.hidden, false);
        self.apply_paused();
        let Some(id) = self.window else {
            // Последний размер. `self.size` — в единицах раскладки: на масштаб
            // программы iced умножает `settings.size` сам.
            let mut settings = window_settings();
            let scale = self.prefs.scale as f32 / 100.0;
            let size = self.size;
            if size.width.is_finite() && size.height.is_finite() && size.width > 0.0 {
                settings.size = size;
            }
            let (id, open) = window::open(fit::prepare(settings, scale));
            self.window = Some(id);
            return open.map(|id| Message::WindowOpened(Some(id)));
        };
        let docked = std::mem::replace(&mut self.docked, dock::Stage::Out) != dock::Stage::Out;
        let mut tasks = Vec::new();
        if was_hidden {
            tasks.push(window::set_mode(id, window::Mode::Windowed));
        }
        tasks.push(window::minimize(id, false));
        tasks.push(window::gain_focus(id));
        let show = Task::batch(tasks);
        if docked {
            // Фокус winit даёт только видимому окну, а программа появляется не сразу.
            let unhide = async {
                dock::unhide();
                tokio::time::sleep(dock::SHOWS_IN).await;
            };
            Task::future(unhide).discard().chain(show)
        } else {
            show
        }
    }

    fn tray_action(&mut self, action: tray::Action) -> Task<Message> {
        use media_controls::Command;
        match action {
            tray::Action::Show => self.show_window(),
            tray::Action::Toggle if self.hidden => self.show_window(),
            tray::Action::Toggle => self.hide_window(),
            tray::Action::PlayPause => self.handle(Message::Media(Command::Toggle)),
            tray::Action::Next => self.handle(Message::Media(Command::Next)),
            tray::Action::Previous => self.handle(Message::Media(Command::Previous)),
            tray::Action::Quit => self.close(),
        }
    }

    /// Окно не на виду (свёрнуто или в трее): кадры и серия дней стоят.
    fn paused(&self) -> bool {
        self.minimized || self.hidden
    }

    /// Какое-то окно приложения в фокусе. Не путать с [`Self::paused`]: без
    /// фокуса окно видно, но декоративные анимации ему не нужны.
    fn focused(&self) -> bool {
        self.focus.is_some()
    }

    /// Окно потеряло фокус: столбики спектра сразу опускаются, чтобы видимое
    /// окно не показывало застывший спектр.
    fn sync_focus(&mut self) {
        if !self.focused()
            && let Screen::Main(library) = &mut self.screen
        {
            library.clear_spectrum();
        }
    }

    /// Пора ли отдать системе неиспользуемую память (см. `trim`).
    fn trim_due(&self) -> bool {
        let loading = matches!(self.screen, Screen::Starting | Screen::Checking);
        trim::due(self.paused(), self.mini.is_some(), self.trimmed, loading)
    }

    /// Пора ли отдать системе память, нужную только для запуска (см. `trim`).
    fn startup_trim_due(&self) -> bool {
        let main = matches!(self.screen, Screen::Main(_));
        trim::startup_due(main, self.paused(), self.startup_trimmed)
    }

    fn apply_paused(&mut self) {
        let paused = self.paused();
        if !paused {
            self.trimmed = false;
        }
        #[cfg(debug_assertions)]
        fps::set_minimized(paused);
        // Окно не на виду серию дней не отмечает.
        if let Screen::Main(library) = &mut self.screen {
            library.listen_minimized(paused);
        }
    }

    /// Приводит значок в трее к состоянию окна и плеера.
    fn sync_tray(&mut self) {
        let Some(tray) = &mut self.tray else {
            return;
        };
        let mut view = tray::View {
            hidden: self.hidden,
            ..tray::View::default()
        };
        if let Screen::Main(library) = &self.screen {
            view.player = true;
            let state = library.media_state();
            view.playing = state.playing;
            if let Some(track) = state.track {
                view.track = format!("{} — {}", track.artists, track.title);
            }
        }
        tray.apply(&view);
    }

    /// Esc: закрыть диалог, иначе меню трека, иначе полноэкранный плеер,
    /// иначе сбросить поиск.
    fn escape(&mut self) -> Task<Message> {
        if self.dialog.is_some() {
            self.close_dialog();
        } else if let Screen::Main(library) = &mut self.screen
            && !library.close_overlay()
            && !library.close_fullscreen()
            && !library.close_lyrics()
        {
            // В настройках Esc сначала очищает поиск настроек.
            if library.settings_open() && self.settings.clear_query() {
                return Task::none();
            }
            if let Some(task) = library.clear_search() {
                return task.map(Message::Library);
            }
        }
        Task::none()
    }

    /// Автопроверка идёт, если она включена и установку не ведёт менеджер
    /// пакетов (winget, Scoop, пакет системы). Конфиг при этом не меняется.
    fn auto_update_on(&self) -> bool {
        self.prefs.auto_update && update::managed().is_none()
    }

    /// Автоматическая проверка обновлений: только если она включена и ничего
    /// другого не идёт. Состояние не трогает, пока не пришёл ответ.
    fn auto_update_check(&self) -> Task<Message> {
        if !self.auto_update_on() || self.settings.update.busy() {
            return Task::none();
        }
        Task::perform(check_update(), |result| {
            Message::UpdateChecked(false, result)
        })
    }

    fn show_toast(&mut self, text: String) {
        self.toast = Some((text, Instant::now() + TOAST_FOR));
        self.toast_anim.go_mut(true, Instant::now());
    }

    fn key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            repeat,
            ..
        } = event
        else {
            return Task::none();
        };
        // Пробел — пауза и продолжение из любого раздела. В поле ввода он
        // печатается и сюда не доходит, а зажатый не щёлкает паузой.
        if key == keyboard::Key::Named(keyboard::key::Named::Space) && modifiers.is_empty() {
            return if repeat {
                Task::none()
            } else {
                self.handle(Message::Media(media_controls::Command::Toggle))
            };
        }
        // Ctrl + F — по физической клавише, чтобы работало в любой
        // раскладке (в русской это «а»).
        if modifiers.command()
            && physical_key == keyboard::key::Physical::Code(keyboard::key::Code::KeyF)
        {
            let http = self.http.as_ref().ok();
            return match &mut self.screen {
                Screen::Main(library) => library.focus_search(http).map(Message::Library),
                _ => Task::none(),
            };
        }
        // Cmd + W, тоже в любой раскладке: закрывает окно, которое в фокусе.
        if cfg!(target_os = "macos")
            && modifiers.command()
            && physical_key == keyboard::key::Physical::Code(keyboard::key::Code::KeyW)
        {
            return if self.mini.is_some() && self.mini == self.focus {
                self.close_mini(false)
            } else {
                self.request_close()
            };
        }
        match key.as_ref() {
            keyboard::Key::Character(ch) if modifiers.command() => match ch {
                "=" | "+" => self.update(Message::Zoom(Zoom::In)),
                "-" | "_" => self.update(Message::Zoom(Zoom::Out)),
                "0" => self.update(Message::Zoom(Zoom::Reset)),
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }

    /// Раз в секунду: отсчёты, повтор без сети, скрытие подсказок.
    fn tick(&mut self, now: Instant) -> Task<Message> {
        if self.toast.as_ref().is_some_and(|(_, until)| now >= *until) {
            // Сообщение тает, текст убирается после.
            self.toast_anim.go_mut(false, now);
        }
        match &mut self.screen {
            Screen::Login(login) => {
                if login.copied_until.is_some_and(|until| now >= until) {
                    login.copied_until = None;
                }
                login.expire_if_due(now);
            }
            Screen::Problem(problem) if problem.retry_at.is_some_and(|at| now >= at) => {
                return self.retry();
            }
            _ => {}
        }
        Task::none()
    }

    fn problem(&mut self, failure: &Failure, title: &str, retry: Retry) {
        let retry_at =
            (failure.kind == FailureKind::Offline).then(|| Instant::now() + OFFLINE_RETRY);
        self.screen = Screen::Problem(Problem {
            kind: failure.kind,
            title: title.to_owned(),
            text: sentence(&failure.text),
            retry,
            retry_at,
            show_help: false,
        });
    }

    fn retry(&mut self) -> Task<Message> {
        let Screen::Problem(problem) = &self.screen else {
            return Task::none();
        };
        match problem.retry.clone() {
            Retry::Start => {
                self.screen = Screen::Starting;
                Task::perform(load_token(), Message::TokenLoaded)
            }
            Retry::Login => self.start_login(None),
            Retry::Save(token, status) => self.save_token(token, status),
            Retry::Check(token) => {
                self.screen = Screen::Checking;
                self.check_status(token)
            }
        }
    }

    fn token_loaded(&mut self, result: Result<Option<Arc<StoredToken>>, Failure>) -> Task<Message> {
        match result {
            Ok(Some(token)) => {
                self.screen = Screen::Checking;
                self.check_status(token)
            }
            Ok(None) => self.start_login(None),
            Err(failure) => {
                self.problem(&failure, "Не удалось прочитать вход", Retry::Start);
                Task::none()
            }
        }
    }

    fn start_login(&mut self, notice: Option<String>) -> Task<Message> {
        self.close_dialog();
        self.screen = Screen::Login(gate::Login::new(notice));
        match self.http() {
            Ok(http) => Task::perform(prepare_login(http), Message::CodeReceived),
            Err(failure) => Task::done(Message::CodeReceived(Err(failure))),
        }
    }

    fn code_received(
        &mut self,
        result: Result<(Arc<LoginSetup>, Arc<DeviceCode>), Failure>,
    ) -> Task<Message> {
        let http = self.http();
        let Screen::Login(login) = &mut self.screen else {
            return Task::none();
        };
        let (setup, code) = match result {
            Ok(received) => received,
            Err(failure) => {
                let title = match failure.kind {
                    FailureKind::Keyring => "Не удалось сохранить вход",
                    FailureKind::Offline => "Нет подключения к интернету",
                    _ => "Не удалось начать вход",
                };
                self.problem(&failure, title, Retry::Login);
                return Task::none();
            }
        };
        let Ok(http) = http else {
            return Task::none();
        };
        let app = setup.app.clone();
        let wait_code = code.clone();
        let (task, handle) = Task::perform(
            async move {
                auth::wait_for_token(&http, &app, &wait_code)
                    .await
                    .map(|token| Arc::new(token.into_stored()))
                    .map_err(Failure::from)
            },
            Message::TokenReceived,
        )
        .abortable();
        login.waiting(code, handle.abort_on_drop());
        self.login_setup = Some(setup);
        task
    }

    fn token_received(&mut self, result: Result<Arc<StoredToken>, Failure>) -> Task<Message> {
        let Screen::Login(login) = &mut self.screen else {
            return Task::none();
        };
        match result {
            Ok(token) => {
                login.finishing();
                self.unsaved = Some(token.clone());
                match self.http() {
                    Ok(http) => {
                        let check = token.clone();
                        Task::perform(
                            async move {
                                api::fetch_status(&http, &check.access_token)
                                    .await
                                    .map_err(Failure::from)
                            },
                            move |result| Message::LoginChecked(token.clone(), result),
                        )
                    }
                    Err(failure) => Task::done(Message::LoginChecked(token, Err(failure))),
                }
            }
            Err(failure) if failure.kind == FailureKind::CodeExpired => {
                login.expire();
                Task::none()
            }
            Err(failure) if failure.kind == FailureKind::Offline => {
                self.problem(&failure, "Нет подключения к интернету", Retry::Login);
                Task::none()
            }
            Err(failure) => {
                login.fail(sentence(&failure.text));
                Task::none()
            }
        }
    }

    fn login_checked(
        &mut self,
        token: Arc<StoredToken>,
        result: Result<AccountStatus, Failure>,
    ) -> Task<Message> {
        let Screen::Login(login) = &mut self.screen else {
            return Task::none();
        };
        match result {
            Err(failure) if failure.kind == FailureKind::Unauthorized => {
                login.fail(
                    "Яндекс выдал токен, но сервис музыки его не принимает. Токен не сохранён."
                        .to_owned(),
                );
                self.unsaved = None;
                self.revoke_in_background(token)
            }
            // Подписку проверим ещё раз после сохранения.
            result => self.save_token(token, result.ok()),
        }
    }

    fn save_token(
        &mut self,
        token: Arc<StoredToken>,
        status: Option<AccountStatus>,
    ) -> Task<Message> {
        let Some(setup) = self.login_setup.clone() else {
            return self.start_login(None);
        };
        if let Screen::Login(login) = &mut self.screen {
            login.finishing();
        } else {
            self.screen = Screen::Checking;
        }
        let stored = token.clone();
        Task::perform(
            in_storage(move || setup.store.save(&stored)),
            move |result| Message::TokenSaved(token.clone(), status.clone(), result),
        )
    }

    fn token_saved(
        &mut self,
        token: Arc<StoredToken>,
        status: Option<AccountStatus>,
        result: Result<(), Failure>,
    ) -> Task<Message> {
        if let Err(failure) = result {
            let title = if failure.kind == FailureKind::Keyring {
                "Не удалось сохранить вход"
            } else {
                "Не удалось сохранить токен"
            };
            self.problem(&failure, title, Retry::Save(token, status));
            return Task::none();
        }
        self.login_setup = None;
        self.unsaved = None;
        match status {
            Some(status) => self.route(token, status),
            None => {
                self.screen = Screen::Checking;
                self.check_status(token)
            }
        }
    }

    fn check_status(&self, token: Arc<StoredToken>) -> Task<Message> {
        let slow = if matches!(self.screen, Screen::Checking) {
            self.watch_slow_check(token.clone())
        } else {
            Task::none()
        };
        let check = match self.http() {
            Ok(http) => {
                let check = token.clone();
                Task::perform(
                    async move {
                        api::fetch_status(&http, &check.access_token)
                            .await
                            .map_err(Failure::from)
                    },
                    move |result| Message::StatusChecked(token.clone(), result),
                )
            }
            Err(failure) => Task::done(Message::StatusChecked(token, Err(failure))),
        };
        Task::batch([check, slow])
    }

    fn status_checked(
        &mut self,
        token: Arc<StoredToken>,
        result: Result<AccountStatus, Failure>,
    ) -> Task<Message> {
        // Долгий ответ пришёл, когда окно уже открыто без сети: второй раз
        // его не открываем.
        if matches!(self.screen, Screen::Main(_)) {
            return self.probed(&token, result);
        }
        let on_paywall = match &self.screen {
            Screen::Checking => false,
            Screen::Paywall(paywall) if paywall.checking => true,
            _ => return Task::none(),
        };
        match result {
            Ok(status) => self.route(token, status),
            Err(failure) if failure.kind == FailureKind::Unauthorized => self.relogin(),
            Err(failure) if on_paywall => {
                if let Screen::Paywall(paywall) = &mut self.screen {
                    paywall.checking = false;
                    paywall.error =
                        Some(format!("Проверить не удалось. {}", sentence(&failure.text)));
                }
                Task::none()
            }
            Err(failure) => {
                // Нет сети: может быть, есть что играть без неё.
                if failure.kind == FailureKind::Offline {
                    return self.look_for_offline(token, failure);
                }
                // Ошибка запроса — «проверить не удалось», а не «подписка есть».
                let title = if failure.kind == FailureKind::Offline {
                    "Нет подключения к интернету"
                } else {
                    "Не удалось проверить подписку"
                };
                self.problem(&failure, title, Retry::Check(token));
                Task::none()
            }
        }
    }

    /// Куда идти после проверки подписки. Главное окно — только с пропуском.
    fn route(&mut self, token: Arc<StoredToken>, status: AccountStatus) -> Task<Message> {
        match status.playback_permit() {
            Some(permit) => {
                let remember = self.remember_plus(&status);
                let open = self.open_main(token, status, permit);
                Task::batch([open, remember])
            }
            None => {
                self.screen = Screen::Paywall(gate::Paywall::new(token, status));
                let forget = self.forget_plus();
                // Нет Плюса — сохранённой очереди тоже нет.
                let queue = Task::perform(
                    queue_store::remove_in_background(queue_store::system_path()),
                    |()| Message::Noop,
                );
                Task::batch([forget, queue])
            }
        }
    }

    fn open_main(
        &mut self,
        token: Arc<StoredToken>,
        status: AccountStatus,
        permit: impl Into<Permit>,
    ) -> Task<Message> {
        let (library, task) = library::Library::new(
            token,
            status,
            permit,
            self.size.height,
            self.http.as_ref().ok(),
            &self.plugins,
        );
        let mut library = library;
        library.set_dpi(self.dpi);
        library.set_volume(self.volume);
        library.set_sound(self.prefs.quality, self.prefs.normalize);
        library.set_lyrics_lrclib(self.prefs.lyrics_lrclib);
        library.set_history_sync(self.prefs.history_sync);
        library.set_lyrics_genius(
            self.prefs.lyrics_genius,
            crate::lyrics::genius::token(self.genius_override.as_deref()),
        );
        // Параметры эквалайзера уходят плееру вместе с громкостью и качеством.
        library.set_equalizer(self.eq.settings);
        library.set_wave_settings(self.wave_settings.clone());
        library.set_download_dir(self.download_dir.clone());
        // Пока config.toml не прочитан, лимиты по умолчанию не применяем: они
        // могли бы удалить скачанное. Их принесёт `ConfigLoaded`.
        let offline = if self.sync_cfg_ready {
            library.set_offline_prefs(self.prefs.offline)
        } else {
            Task::none()
        };
        // Окно могло остаться в трее: серия дней его не засчитывает.
        library.listen_minimized(self.paused());
        self.screen = Screen::Main(Box::new(library));
        self.show_whats_new();
        let sync = self.bind_sync();
        let history = self.bind_history_sync();
        Task::batch([
            task.map(Message::Library),
            offline.map(Message::Library),
            sync,
            history,
        ])
    }

    /// Общая история прослушиваний: окну нужны данные этого устройства (те
    /// же, что у статистики). От плагина не зависит, нужен лишь включённый
    /// переключатель и прочитанные настройки.
    fn bind_history_sync(&mut self) -> Task<Message> {
        // Без сети общую базу не открываем.
        if !self.sync_cfg_ready
            || !self.prefs.history_sync
            || !matches!(&self.screen, Screen::Main(library) if !library.is_net_off())
        {
            return Task::none();
        }
        let mut config = Config {
            sync: self.sync_cfg.clone(),
            ..Config::default()
        };
        let (device, created) = crate::datasync::own_device(&mut config);
        self.sync_cfg = config.sync;
        let save = if created {
            self.save_prefs()
        } else {
            Task::none()
        };
        let Screen::Main(library) = &mut self.screen else {
            return save;
        };
        let open = library
            .history_sync_set_device(device)
            .map(Message::Library);
        Task::batch([save, open])
    }

    /// Переключатель истории изменился (или сброшены настройки).
    fn history_sync_switched(&mut self) -> Task<Message> {
        let on = self.prefs.history_sync;
        let bind = if on {
            self.bind_history_sync()
        } else {
            Task::none()
        };
        let Screen::Main(library) = &mut self.screen else {
            return bind;
        };
        let switched = library.history_sync_switched().map(Message::Library);
        Task::batch([bind, switched])
    }

    /// Синхронизация статистики: окно получает данные этого устройства
    /// (идентификатор тот же, что у «Слушать вместе») и готовит DataSync. Только
    /// когда плагин и переключатель включены (иначе идентификатор зря
    /// создавался бы) и настройки прочитаны (иначе новый идентификатор затёр
    /// бы сохранённый).
    fn bind_sync(&mut self) -> Task<Message> {
        if !self.sync_cfg_ready
            || !self.plugins.listen_time
            || !self.plugins.listen_sync
            || !matches!(&self.screen, Screen::Main(library) if !library.is_net_off())
        {
            return Task::none();
        }
        let mut config = Config {
            sync: self.sync_cfg.clone(),
            ..Config::default()
        };
        let (device, created) = crate::datasync::own_device(&mut config);
        self.sync_cfg = config.sync;
        let save = if created {
            self.save_prefs()
        } else {
            Task::none()
        };
        let Screen::Main(library) = &mut self.screen else {
            return save;
        };
        let open = library.sync_set_device(device).map(Message::Library);
        Task::batch([save, open])
    }

    fn logout(&mut self) -> Task<Message> {
        self.close_dialog();
        let token = match &self.screen {
            Screen::Paywall(paywall) => paywall.token.clone(),
            Screen::Main(library) => library.token(),
            _ => return Task::none(),
        };
        // Сначала удаляем токен с компьютера, отзываем после удаления.
        Task::perform(
            in_storage(|| {
                TokenStore::open()?.delete()?;
                // Офлайн-копии уходят вместе с аккаунтом; сбой не отменяет выход.
                let _ = crate::offline::forget_all();
                Ok(())
            }),
            move |result| Message::LoggedOut(token.clone(), result),
        )
    }

    /// Отзывает токен на сервере. Результат не важен: локально токена нет.
    fn revoke_in_background(&self, token: Arc<StoredToken>) -> Task<Message> {
        let Ok(http) = self.http() else {
            return Task::none();
        };
        Task::perform(revoke(http, token), |()| Message::Noop)
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            window::resize_events().map(|(id, size)| Message::AnyResized(id, size)),
            keyboard::listen().map(Message::Key),
            // Поле поиска забирает Esc себе и только снимает фокус, а
            // `keyboard::listen` видит лишь незабранные клавиши.
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::Escape),
                _ => None,
            }),
            // Кнопка мыши «Назад» — на предыдущую страницу.
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                    iced::mouse::Button::Back,
                )) => Some(Message::Library(library::Message::Back)),
                _ => None,
            }),
            window::close_requests().map(Message::CloseRequested),
            iced::system::theme_changes().map(Message::SystemTone),
            iced::event::listen_with(|event, _, id| match event {
                iced::Event::Window(window::Event::Rescaled(dpi)) => {
                    Some(Message::DpiChanged(id, dpi))
                }
                iced::Event::Window(window::Event::Focused) => Some(Message::Focus(id, true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Focus(id, false)),
                _ => None,
            }),
        ];
        // Автопроверка обновлений раз в 6 часов (первая — при запуске).
        if self.auto_update_on() {
            subscriptions.push(iced::time::every(UPDATE_EVERY).map(|_| Message::UpdateAuto));
        }
        // Новую громкость пишем не на каждое движение ползунка.
        if self.volume_unsaved {
            subscriptions.push(iced::time::every(VOLUME_SAVE_AFTER).map(|_| Message::SaveVolume));
        }
        // Окно не на виду: один раз, чуть погодя, отдаём системе память.
        if self.trim_due() {
            subscriptions.push(iced::time::every(trim::TRIM_AFTER).map(|_| Message::TrimMemory));
        }
        // Главный экран показан: один раз за запуск, когда он догрузился.
        if self.startup_trim_due() {
            subscriptions
                .push(iced::time::every(trim::STARTUP_AFTER).map(|_| Message::TrimStartup));
        }
        // Положение мини-плеера запоминаем, только пока оно открыто.
        if self.mini.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, id| match event {
                iced::Event::Window(window::Event::Moved(point)) => {
                    Some(Message::MiniMoved(id, point))
                }
                _ => None,
            }));
        }
        // Прогресс мини-плеера обновляет позиция плеера (раз в секунду), тик ему
        // не нужен.
        let ticking = self.toast_anim.value()
            || match &self.screen {
                Screen::Login(_) => true,
                Screen::Problem(problem) => problem.retry_at.is_some(),
                _ => false,
            };
        if ticking {
            subscriptions.push(iced::time::every(Duration::from_secs(1)).map(Message::Tick));
        }
        // Кадры гонит невидимый виджет `heartbeat` из самой перерисовки (в
        // `decorate`): так анимации и спектр идут и пока окно тянут за
        // заголовок или край, когда таймеры и подписки стоят.
        if let Screen::Main(library) = &self.screen {
            subscriptions.push(library.subscription());
        }
        if let Some(service) = &self.sync {
            subscriptions.push(
                Subscription::run_with(
                    service.events(),
                    |events: &crate::sync::service::Events| events.stream(),
                )
                .map(|event| {
                    Message::Library(library::Message::Together(library::TogetherMsg::Event(
                        Box::new(event),
                    )))
                }),
            );
        }
        // Второй запуск просит показать окно (только пока мы первый экземпляр).
        if instance::serving() {
            subscriptions
                .push(Subscription::run(instance::requests).map(|()| Message::ShowRequested));
        }
        // Всегда, а не пока есть значок: приёмник действий забирается один раз,
        // и после «выключить и включить» меню значка молчало бы.
        subscriptions.push(Subscription::run(tray::actions).map(Message::Tray));
        if let Some(controls) = &self.media {
            subscriptions.push(
                Subscription::run_with(controls.events(), |events: &media_controls::Events| {
                    events.stream()
                })
                .map(Message::Media),
            );
        }
        Subscription::batch(subscriptions)
    }

    /// Нужны ли кадры: окно не свёрнуто, и что-то движется.
    fn wants_frames(&self) -> bool {
        frames_wanted(
            self.paused(),
            self.focused(),
            self.transitioning(),
            self.animating(),
        )
    }

    /// Идёт ли то, чему нужны кадры раз в 30 мс: спиннеры, скелетон, спектр.
    /// Это декоративные анимации, они бесконечны: без фокуса их не рисуем
    /// (см. [`frames_wanted`]).
    fn animating(&self) -> bool {
        match &self.screen {
            Screen::Starting | Screen::Checking => true,
            Screen::Login(login) => login.animating(),
            Screen::Paywall(paywall) => paywall.checking,
            Screen::Main(library) => {
                library.animating() || library.visualizing(self.prefs.visualizer)
            }
            Screen::Problem(_) => false,
        }
    }

    fn view(&self, window: window::Id) -> Element<'_, Message> {
        if self.mini == Some(window) {
            return self.mini_view();
        }
        let turn = self.turn();
        let moment = self.moment();
        let body: Element<'_, Message> = match &self.screen {
            Screen::Starting => gate::loading("Открываем…", turn),
            Screen::Checking => gate::loading("Проверяем подписку…", turn),
            Screen::Problem(problem) => gate::problem(problem, self.now),
            Screen::Login(login) => gate::login(login, self.now, turn),
            Screen::Paywall(paywall) => gate::paywall(paywall, turn),
            // Полноэкранный плеер закрыл окно целиком: под ним строить нечего.
            Screen::Main(library) if library.fullscreen_shown(self.now) >= 1.0 => {
                return self.decorate(iced::widget::Space::new().into());
            }
            Screen::Main(library) => {
                return self.decorate(library.view(
                    &self.covers,
                    &self.prefs,
                    &self.palette,
                    &self.settings,
                    &self.eq,
                    moment,
                    self.compact(),
                    self.size.width,
                    turn,
                ));
            }
        };
        self.decorate(appear(gate::frame(body), moment.page))
    }

    /// Окно мини-плеера. Вне главного экрана его нет (правило 2), поэтому
    /// пустое: окно тут же закрывается.
    fn mini_view(&self) -> Element<'_, Message> {
        let Screen::Main(library) = &self.screen else {
            return iced::widget::Space::new().into();
        };
        let average = library
            .mini_cover()
            .and_then(|uri| self.covers.big(Some(uri), self.now))
            .and_then(|(big, _)| big.average);
        // Фон мини-плеера всегда тёмный: тёмный тон при любой теме окна.
        let view = theme::dark_scope(|| {
            dark::scope(library.mini_view(
                &self.covers,
                self.mini_prefs.compact,
                self.mini_pinned,
                average,
                self.now,
            ))
        });
        // Без фокуса бегущая строка стоит.
        let view = pause::idle(view, !self.focused());
        // Мини-плеер не разворачивается, масштаба у него нет.
        let radius = corners::radius(corners::ENABLED, false, false, 1.0);
        match corners::eraser(radius) {
            Some(eraser) => stack![view, eraser]
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            None => view,
        }
    }

    /// Заголовок окна, края для изменения размера, диалог и сообщение.
    fn decorate<'a>(&'a self, content: Element<'a, Message>) -> Element<'a, Message> {
        let with_brand = !matches!(self.screen, Screen::Main(_));
        // Таймер YandexMusicTime — по центру заголовка главного окна.
        let timer = match &self.screen {
            Screen::Main(library) => library.listen_title(false),
            _ => None,
        };
        let bar = gate::title_bar(with_brand, timer);
        let body: Element<'a, Message> = if with_brand {
            column![bar, content].into()
        } else {
            // Полоса лежит под содержимым: страница может заходить на неё, а
            // пустое место сверху по-прежнему тянет окно.
            stack![bar, content]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        let window = container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(theme::bg().into()),
                ..container::Style::default()
            });
        let mut layers = stack![window].width(Length::Fill).height(Length::Fill);
        if let Screen::Main(library) = &self.screen {
            // Фон полноэкранного плеера — затемнённая обложка: тёмный тон при
            // любой теме окна.
            let sheet = theme::dark_scope(|| {
                library
                    .fullscreen(
                        &self.covers,
                        &self.prefs,
                        self.now,
                        self.compact(),
                        self.size,
                        self.moment().sidebar,
                        self.turn(),
                        gate::title_bar(false, library.listen_title(true)),
                    )
                    .map(dark::scope)
            });
            if let Some(sheet) = sheet {
                layers = layers.push(sheet);
            }
            if let Some(panel) = library.volume_panel(self.now) {
                layers = layers.push(panel);
            }
            if let Some(panel) = library.sound_panel(&self.prefs, self.now, self.size) {
                layers = layers.push(panel);
            }
            if let Some(panel) = library.together_panel(self.now) {
                layers = layers.push(panel);
            }
            if let Some(dialog) = library.together_pairing_dialog() {
                layers = layers.push(dialog);
            }
            // Размер в единицах раскладки уже учитывает масштаб iced.
            if let Some(menu) = library.wave_menu(self.now, self.size, &self.moment()) {
                layers = layers.push(menu);
            }
            if let Some(overlay) = library.overlay(self.now, self.size, &self.covers, self.turn()) {
                layers = layers.push(overlay);
            }
        }
        if let Some((text, _)) = &self.toast {
            // В главном окне — по центру плеера, а не всего окна.
            // В полноэкранном плеере плеер во всю ширину окна.
            let insets = match &self.screen {
                Screen::Main(library) if library.fullscreen_shown(self.now) < 0.5 => {
                    library::player_insets(self.moment().sidebar)
                }
                _ => (0.0, 0.0),
            };
            let shown = anim::progress(&self.toast_anim, self.now);
            layers = layers.push(gate::toast(text, insets, shown));
        }
        if let Some(dialog) = self.dialog_shown {
            let shown = anim::progress(&self.dialog_anim, self.now);
            let detail = match &self.screen {
                Screen::Main(library) => library.listen_restore_text(),
                _ => "",
            };
            layers = layers.push(gate::dialog(
                dialog,
                shown,
                self.dialog.is_some(),
                detail,
                self.size,
            ));
        }
        // Переходам — кадры с частотой экрана, спиннерам и спектру хватает 30
        // в секунду. Когда ничего не движется, кадров нет вовсе.
        let transitioning = self.transitioning();
        // Свёрнутому окну кадры не нужны (и пауза всё равно их не пропустит).
        let layers = layers.push(heartbeat::heartbeat(
            self.wants_frames(),
            transitioning,
            Message::Frame,
        ));
        // В macOS рамка системная и размер меняет сама система: своих полос
        // нет. Развёрнутое окно за край не тянется: курсор там обычный.
        #[cfg(not(target_os = "macos"))]
        let layers = if self.maximized || self.fullscreen {
            layers
        } else {
            layers.push(resize_edges())
        };
        // Скругление углов — поверх всего, мышь не ловит.
        let scale = self.prefs.scale as f32 / 100.0;
        let radius = corners::radius(corners::ENABLED, self.maximized, self.fullscreen, scale);
        let layers = match corners::eraser(radius) {
            Some(eraser) => layers.push(eraser),
            None => layers,
        };
        // Где нажали мышь — для меню трека у курсора.
        let root: Element<'a, Message> = if matches!(self.screen, Screen::Main(_)) {
            pointer::pointer(layers, |at| {
                Message::Library(library::Message::Plugin(library::PluginMsg::Pointer(at)))
            })
        } else {
            layers.into()
        };
        let root = scroll::touchpad(root, self.dpi * scale);
        // Без фокуса декоративные виджеты не просят кадр сами, но конечные
        // переходы доигрывают. В свёрнутом окне (клиентская область не 0×0)
        // перерисовку не просим совсем.
        let idle = pause::idle(root, is_idle(self.focused(), self.transitioning()));
        pause::pause(idle, self.paused())
    }
}

/// Нужны ли кадры. Переходы (страницы, меню, диалоги) конечны и доигрывают
/// всегда, пока окно не свёрнуто. Декоративные анимации (спектр, спиннеры,
/// кольца «Моей волны») бесконечны и идут только в фокусе.
fn frames_wanted(paused: bool, focused: bool, transitioning: bool, animating: bool) -> bool {
    !paused && (transitioning || (focused && animating))
}

/// Окно без фокуса и без переходов: виджетам не передаём перерисовки.
fn is_idle(focused: bool, transitioning: bool) -> bool {
    !focused && !transitioning
}

/// Что нужно видам для анимаций в этом кадре.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub now: Instant,
    /// Появление раздела: 0 — только что сменился, 1 — на месте.
    pub page: f32,
    /// Ширина меню сейчас (меню сворачивается плавно).
    pub sidebar: f32,
    /// Отступ страницы от верха окна, см. [`page_top`].
    pub top: f32,
}

/// Отступ страницы от верха окна. `strip` — насколько выдвинута полоса
/// заголовка (0…1). В macOS без таймера в заголовке страница поднимается до
/// верха: кнопки окна стоят над меню, и пустая полоса над ней не нужна. В
/// Windows и Linux кнопки справа, над самой страницей, там полоса всегда.
fn page_top(strip: f32) -> f32 {
    if cfg!(target_os = "macos") {
        library::PAGE_GAP + (gate::TITLE_BAR_HEIGHT - library::PAGE_GAP) * strip
    } else {
        gate::TITLE_BAR_HEIGHT
    }
}

/// Появление экрана: снизу на несколько пикселей и из черноты.
pub fn appear<'a>(content: Element<'a, Message>, shown: f32) -> Element<'a, Message> {
    if shown >= 1.0 {
        return content;
    }
    let hidden = 1.0 - shown;
    anim::motion(content)
        .offset(0.0, 12.0 * hidden)
        .veil(theme::alpha(theme::bg(), hidden), 0.0)
        .into()
}

/// Невидимые полосы по краям окна: окно без рамки само размер не меняет.
#[cfg(not(target_os = "macos"))]
fn resize_edges<'a>() -> Element<'a, Message> {
    const EDGE: f32 = 5.0;
    let edge = |width: Length, height: Length, direction: window::Direction, cursor| {
        iced::widget::mouse_area(
            container(iced::widget::Space::new())
                .width(width)
                .height(height),
        )
        .interaction(cursor)
        .on_press(Message::ResizeWindow(direction))
    };
    use iced::mouse::Interaction::{
        ResizingDiagonallyDown as Down, ResizingDiagonallyUp as Up,
        ResizingHorizontally as Horizontal, ResizingVertically as Vertical,
    };
    let fixed = Length::Fixed(EDGE);
    let top = row![
        edge(fixed, fixed, window::Direction::NorthWest, Down),
        edge(Length::Fill, fixed, window::Direction::North, Vertical),
        edge(fixed, fixed, window::Direction::NorthEast, Up),
    ];
    let middle = row![
        edge(fixed, Length::Fill, window::Direction::West, Horizontal),
        iced::widget::Space::new()
            .width(Length::Fill)
            .height(Length::Fill),
        edge(fixed, Length::Fill, window::Direction::East, Horizontal),
    ]
    .height(Length::Fill);
    let bottom = row![
        edge(fixed, fixed, window::Direction::SouthWest, Up),
        edge(Length::Fill, fixed, window::Direction::South, Vertical),
        edge(fixed, fixed, window::Direction::SouthEast, Down),
    ];
    column![top, middle, bottom].into()
}

/// Блокирующая работа с хранилищем в фоне, ошибка — для окна.
async fn in_storage<T, F>(work: F) -> Result<T, Failure>
where
    F: FnOnce() -> Result<T, StorageError> + Send + 'static,
    T: Send + 'static,
{
    storage::blocking(work).await.map_err(Failure::from)
}

/// Читает токен. Повреждённая запись — как будто входа не было: вход её
/// перезапишет.
async fn load_token() -> Result<Option<Arc<StoredToken>>, Failure> {
    storage::blocking(|| match TokenStore::open()?.load() {
        Ok(token) => Ok(token.map(Arc::new)),
        Err(StorageError::BadStoredToken) => Ok(None),
        Err(err) => Err(err),
    })
    .await
    .map_err(Failure::from)
}

/// Включён ли автозапуск в системе. При проверке (хуки или профиль проверок)
/// реестр не трогаем.
async fn load_autostart() -> Result<bool, String> {
    if storage::test_run() {
        return Ok(false);
    }
    tokio::task::spawn_blocking(autostart::is_enabled)
        .await
        .unwrap_or_else(|_| Err("фоновая операция прервалась".to_owned()))
}

/// Включает или выключает автозапуск в системе (реестр, файл на диске).
async fn set_autostart(enable: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || autostart::set_enabled(enable))
        .await
        .unwrap_or_else(|_| Err("фоновая операция прервалась".to_owned()))
}

/// Отзывает токен на сервере. Ошибка не важна: токена на компьютере нет.
/// Проверка обновлений на GitHub; ошибка — текст для пользователя.
async fn check_update() -> Result<update::Check, String> {
    update::check().await.map_err(|err| err.to_string())
}

/// Скачивание, сверка SHA-256 и замена файла программы.
async fn install_update(package: update::Package) -> Result<update::Installed, String> {
    update::install(package)
        .await
        .map_err(|err| err.to_string())
}

async fn revoke(http: reqwest::Client, token: Arc<StoredToken>) {
    let config = load_config().await.unwrap_or_default();
    let app = OAuthApp::from_config(&config);
    let _ = auth::revoke(&http, &app, &token.access_token).await;
}

/// Настройки плагинов из `config.toml`. С отладочным хуком
/// `PLASTINKA_TEST_PLUGINS` включены все плагины (и ничего не пишется).
fn plugin_settings(config: &Config) -> PluginSettings {
    #[cfg(debug_assertions)]
    if crate::plugins::test_hook().is_some() {
        return PluginSettings::all_on();
    }
    PluginSettings::from_config(&config.plugins)
}

/// Запоминает вид меню, внешний вид, громкость, плагины и эквалайзер. Остальные настройки не трогает.
async fn save_prefs(
    (prefs, volume): (Prefs, library::VolumePrefs),
    plugins: PluginSettings,
    eq: EqState,
    wave_settings: api::WaveSettings,
    mini_prefs: mini::MiniPrefs,
    sync: SyncConfig,
    download_dir: Option<PathBuf>,
) -> Result<(), Failure> {
    let path = AppDirs::discover()?.config_file();
    storage::blocking(move || {
        Config::update(&path, |config| {
            prefs.write(config);
            volume.write(config);
            plugins.write(&mut config.plugins);
            config.set_equalizer(&eq);
            wave_settings.write(&mut config.wave_settings);
            mini_prefs.write(&mut config.mini_player);
            config.sync = sync;
            config.download_dir = download_dir.map(|dir| dir.to_string_lossy().into_owned());
        })
    })
    .await
    .map_err(Failure::from)
}

/// Что делать с окном «Что нового» при запуске.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsNewStart {
    /// Для этой версии уже показано.
    Seen,
    /// Первый запуск программы: показывать нечего, версию запомнить.
    Fresh,
    /// Программу обновили: показать один раз.
    Updated,
}

impl WhatsNewStart {
    fn from_config(config: &Config) -> Self {
        if config.whats_new_seen.as_deref() == Some(env!("CARGO_PKG_VERSION")) {
            Self::Seen
        } else if config.whats_new_seen.is_none() && config.device_id.is_none() {
            // Идентификатор устройства появляется при первом входе: без него
            // программой ещё не пользовались, и «Что нового» не к чему.
            Self::Fresh
        } else {
            Self::Updated
        }
    }
}

/// Запоминает, что «Что нового» этой версии показано. Сбой записи не
/// страшен: окно просто покажется при следующем запуске ещё раз.
async fn mark_whats_new_seen() -> Result<(), Failure> {
    let path = AppDirs::discover()?.config_file();
    storage::blocking(move || {
        Config::update(&path, |config| {
            config.whats_new_seen = Some(env!("CARGO_PKG_VERSION").to_owned());
        })
    })
    .await
    .map_err(Failure::from)
}

async fn load_config() -> Result<Config, StorageError> {
    let path = AppDirs::discover()?.config_file();
    storage::blocking(move || Config::load(&path)).await
}

/// Готовит вход и запрашивает код устройства. Хранилище проверяется до
/// запроса кода: без него незачем просить пользователя вводить код.
async fn prepare_login(
    http: reqwest::Client,
) -> Result<(Arc<LoginSetup>, Arc<DeviceCode>), Failure> {
    let config_path = AppDirs::discover()?.config_file();
    let (config, device_id) = storage::blocking(move || {
        Config::update(&config_path, |config| {
            let (device_id, _) = config.ensure_device_id();
            (config.clone(), device_id)
        })
    })
    .await?;
    let store = storage::blocking(|| {
        let store = TokenStore::open()?;
        match store.load() {
            Ok(_) | Err(StorageError::BadStoredToken) => Ok(store),
            Err(err) => Err(err),
        }
    })
    .await?;
    let app = OAuthApp::from_config(&config);
    let code = auth::request_device_code(&http, &app, &device_id).await?;
    Ok((Arc::new(LoginSetup { app, store }), Arc::new(code)))
}

/// Системный дескриптор окна для таймера перетаскивания (только Windows).
fn native_handle(window: &dyn window::Window) -> Option<isize> {
    use window::raw_window_handle::RawWindowHandle;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_decodes() {
        assert!(app_icon().is_some());
    }

    /// Выбор в панели звука доходит до `config.toml` и обратно; неизвестное
    /// значение даёт «Оптимальное».
    #[test]
    fn sound_choice_goes_to_config_and_back() {
        for quality in [
            AudioQuality::Lossless,
            AudioQuality::Normal,
            AudioQuality::Low,
        ] {
            // `discord_ready` не пишется в конфиг, а вычисляется по ID.
            let prefs = Prefs {
                quality,
                normalize: true,
                discord_ready: Prefs::from_config(&Config::default()).discord_ready,
                genius_ready: Prefs::from_config(&Config::default()).genius_ready,
                ..Prefs::default()
            };
            let mut config = Config::default();
            prefs.write(&mut config);
            assert_eq!(config.audio_quality.as_deref(), Some(quality.key()));
            assert_eq!(config.normalize, Some(true));
            assert_eq!(Prefs::from_config(&config), prefs);
        }
        let config = Config {
            audio_quality: Some("ultra".to_owned()),
            ..Config::default()
        };
        assert_eq!(Prefs::from_config(&config).quality, AudioQuality::Normal);
        assert!(!Prefs::from_config(&Config::default()).normalize);
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn decorative_frames_need_focus_transitions_do_not() {
        // В фокусе: идёт всё.
        assert!(frames_wanted(false, true, false, true));
        assert!(frames_wanted(false, true, true, false));
        // Без фокуса: спектр и спиннеры стоят, переходы доигрывают.
        assert!(!frames_wanted(false, false, false, true));
        assert!(frames_wanted(false, false, true, true));
        // Ничего не движется.
        assert!(!frames_wanted(false, true, false, false));
        // Свёрнутое окно не рисуется никогда.
        assert!(!frames_wanted(true, true, true, true));
    }

    #[test]
    fn idle_only_without_focus_and_transitions() {
        assert!(is_idle(false, false));
        assert!(!is_idle(false, true));
        assert!(!is_idle(true, false));
        assert!(!is_idle(true, true));
    }
}
