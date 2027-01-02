//! Экраны до главного окна: вход по коду, карточки ошибок, «Нужна подписка».
//! Здесь же заголовок окна, диалоги и всплывающее сообщение.

use std::sync::Arc;
use std::time::Instant;

use iced::task;
use iced::widget::{
    Space, center, column, container, mouse_area, opaque, right, row, scrollable, stack,
};
use iced::{Alignment, Border, Element, Length, Padding};

use super::anim;
use super::library;
use super::scroll;

#[cfg(not(target_os = "macos"))]
use super::icons::icon;
use super::icons::{Icon, spinner};
use super::theme::{self, Style};
use super::widgets::{self, Kind, Size};
use super::{Dialog, FailureKind, Message, Problem};
use crate::api::{AccountStatus, Subscription};
use crate::auth::DeviceCode;
use crate::storage::token::{StoredToken, UNAVAILABLE_HINT};
use crate::{APP_NAME, DISCLAIMER};

/// Где оформить подписку.
const PLUS_URL: &str = "https://plus.yandex.ru";
/// Текст «нет сети»: окно и плагин.
pub(super) const OFFLINE_TEXT: &str =
    "Не получилось связаться с сервером Яндекса. Проверьте сеть или прокси.";

/// Поля внутри карточки диалога.
const CARD_PAD: f32 = 24.0;
/// Просвет между карточкой и краем окна, не меньше.
const CARD_GAP: f32 = 16.0;

// ---------------------------------------------------------------- состояние

/// Экран входа.
pub struct Login {
    /// Пояснение сверху, например «вход больше не действует».
    notice: Option<String>,
    phase: Phase,
    pub copied_until: Option<Instant>,
}

enum Phase {
    /// Запрашиваем код.
    Requesting,
    /// Код показан, ждём подтверждения. Опрос отменяется, когда фаза меняется.
    Waiting {
        code: Arc<DeviceCode>,
        expires_at: Instant,
        _poll: task::Handle,
    },
    /// Токен получен: проверяем и сохраняем.
    Finishing {
        code: Arc<DeviceCode>,
    },
    Expired {
        code: Arc<DeviceCode>,
    },
    Failed {
        code: Option<Arc<DeviceCode>>,
        message: String,
    },
}

impl Login {
    pub fn new(notice: Option<String>) -> Self {
        Self {
            notice,
            phase: Phase::Requesting,
            copied_until: None,
        }
    }

    /// Код, который ещё можно ввести.
    pub fn code(&self) -> Option<&DeviceCode> {
        match &self.phase {
            Phase::Waiting { code, .. } | Phase::Finishing { code } => Some(code),
            _ => None,
        }
    }

    fn shown_code(&self) -> Option<&DeviceCode> {
        match &self.phase {
            Phase::Requesting => None,
            Phase::Waiting { code, .. } | Phase::Finishing { code } | Phase::Expired { code } => {
                Some(code)
            }
            Phase::Failed { code, .. } => code.as_deref(),
        }
    }

    pub fn waiting(&mut self, code: Arc<DeviceCode>, poll: task::Handle) {
        let expires_at = Instant::now() + code.expires_in;
        self.phase = Phase::Waiting {
            code,
            expires_at,
            _poll: poll,
        };
    }

    pub fn finishing(&mut self) {
        let phase = std::mem::replace(&mut self.phase, Phase::Requesting);
        self.phase = match phase {
            Phase::Waiting { code, .. } | Phase::Finishing { code } => Phase::Finishing { code },
            other => other,
        };
    }

    pub fn expire(&mut self) {
        let phase = std::mem::replace(&mut self.phase, Phase::Requesting);
        self.phase = match phase {
            Phase::Waiting { code, .. } | Phase::Finishing { code } | Phase::Expired { code } => {
                Phase::Expired { code }
            }
            other => other,
        };
    }

    pub fn expire_if_due(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Waiting { expires_at, .. } if now >= expires_at) {
            self.expire();
        }
    }

    pub fn fail(&mut self, message: String) {
        let phase = std::mem::replace(&mut self.phase, Phase::Requesting);
        let code = match phase {
            Phase::Waiting { code, .. } | Phase::Finishing { code } | Phase::Expired { code } => {
                Some(code)
            }
            Phase::Failed { code, .. } => code,
            Phase::Requesting => None,
        };
        self.phase = Phase::Failed { code, message };
    }

    pub fn animating(&self) -> bool {
        matches!(
            self.phase,
            Phase::Requesting | Phase::Waiting { .. } | Phase::Finishing { .. }
        )
    }
}

/// Экран «Нужна подписка».
pub struct Paywall {
    pub token: Arc<StoredToken>,
    status: AccountStatus,
    pub checking: bool,
    pub error: Option<String>,
}

impl Paywall {
    pub fn new(token: Arc<StoredToken>, status: AccountStatus) -> Self {
        Self {
            token,
            status,
            checking: false,
            error: None,
        }
    }
}

// ---------------------------------------------------------------- каркас

/// Высота полосы заголовка. В macOS — высота системного заголовка, чтобы
/// «светофоры» стояли по центру полосы.
#[cfg(target_os = "macos")]
pub const TITLE_BAR_HEIGHT: f32 = 28.0;
#[cfg(not(target_os = "macos"))]
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

/// Отступ слева под системные кнопки macOS.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_INSET: f32 = 76.0;

/// Полоса заголовка: тянет окно, двойной клик разворачивает. В macOS своих
/// кнопок нет: слева системные, поэтому слева отступ. `center` — подпись по
/// центру окна (таймер YandexMusicTime): лежит поверх полосы и мышь не
/// ловит, поэтому перетаскивание и двойной клик работают и под ней.
pub fn title_bar<'a>(
    with_brand: bool,
    center: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let brand: Element<'a, Message> = if with_brand {
        row![
            widgets::logo(18.0),
            theme::line(APP_NAME, Style::CaptionStrong, theme::text_secondary()),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        Space::new().into()
    };
    #[cfg(target_os = "macos")]
    let left = TRAFFIC_LIGHTS_INSET;
    #[cfg(not(target_os = "macos"))]
    let left = 16.0;
    let drag = mouse_area(
        container(brand)
            .padding(Padding::default().left(left))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press(Message::DragWindow);
    // В macOS двойной клик по заголовку обрабатывает система (зум или
    // полноэкранный режим по настройке пользователя): свой не добавляем,
    // иначе окно переключится дважды.
    #[cfg(not(target_os = "macos"))]
    let drag = drag.on_double_click(Message::ToggleMaximize);
    #[cfg(target_os = "macos")]
    let bar = row![drag];
    #[cfg(not(target_os = "macos"))]
    let bar = row![
        drag,
        window_button(Icon::WindowMinimize, Message::Minimize, false),
        window_button(Icon::WindowMaximize, Message::ToggleMaximize, false),
        window_button(Icon::WindowClose, Message::CloseWindow, true),
    ];
    let bar = bar.height(TITLE_BAR_HEIGHT);
    match center {
        Some(center) => iced::widget::stack![bar, center]
            .width(Length::Fill)
            .height(TITLE_BAR_HEIGHT)
            .into(),
        None => bar.into(),
    }
}

#[cfg(not(target_os = "macos"))]
fn window_button<'a>(name: Icon, on_press: Message, close: bool) -> Element<'a, Message> {
    use iced::widget::button;
    let make = move |hovered: bool| -> Element<'a, Message> {
        let color = if hovered {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        button(center(icon(name, 16.0, color)))
            .width(46)
            .height(TITLE_BAR_HEIGHT)
            .padding(0)
            .style(move |_, status| button::Style {
                background: match status {
                    button::Status::Hovered | button::Status::Pressed if close => {
                        Some(theme::CLOSE_HOVER.into())
                    }
                    button::Status::Hovered => Some(theme::tint(widgets::TINT).into()),
                    button::Status::Pressed => Some(theme::tint(widgets::TINT_HOVER).into()),
                    _ => None,
                },
                ..button::Style::default()
            })
            .on_press(on_press.clone())
            .into()
    };
    anim::swap(make(false), make(true))
}

/// Экран до главного окна: содержимое по центру, внизу обязательная строка.
pub fn frame<'a>(body: Element<'a, Message>) -> Element<'a, Message> {
    column![
        center(scroll::smooth(
            scrollable(center(body).padding(24)).height(Length::Shrink)
        ))
        .height(Length::Fill),
        container(theme::line(
            DISCLAIMER,
            Style::Caption,
            theme::text_tertiary()
        ))
        .center_x(Length::Fill)
        .padding(Padding::default().bottom(14)),
    ]
    .into()
}

pub fn loading<'a>(caption: &'a str, turn: f32) -> Element<'a, Message> {
    column![
        spinner(32.0, theme::accent(), turn),
        theme::line(caption, Style::Body, theme::text_secondary()),
    ]
    .spacing(16)
    .align_x(Alignment::Center)
    .into()
}

// ---------------------------------------------------------------- ошибки

pub fn problem<'a>(problem: &'a Problem, now: Instant) -> Element<'a, Message> {
    let (badge_icon, body) = match problem.kind {
        FailureKind::Offline => {
            let mut body = OFFLINE_TEXT.to_owned();
            if let Some(at) = problem.retry_at {
                let left = at.saturating_duration_since(now).as_secs_f32().ceil();
                body.push_str(&format!(" Новая попытка через {left:.0} с."));
            }
            (Icon::Offline, body)
        }
        FailureKind::Keyring => (
            Icon::Lock,
            format!(
                "Системное хранилище паролей недоступно. Без него {APP_NAME} не запомнит \
                 вход. Включите Диспетчер учётных данных (Windows) или Secret Service \
                 (Linux) и повторите."
            ),
        ),
        _ => (Icon::Error, problem.text.clone()),
    };
    let mut buttons = row![widgets::action(
        Kind::Primary,
        Some(Icon::Retry),
        "Повторить",
        Some(Message::Retry)
    )]
    .spacing(12);
    if problem.kind == FailureKind::Keyring {
        buttons = buttons.push(widgets::action(
            Kind::Secondary,
            Some(Icon::About),
            if problem.show_help {
                "Скрыть подробности"
            } else {
                "Как включить"
            },
            Some(Message::ToggleHelp),
        ));
    }
    let mut content = column![
        widgets::badge(badge_icon, theme::error(), theme::error_soft()),
        widgets::heading(problem.title.clone(), body),
    ]
    .spacing(20)
    .align_x(Alignment::Center);
    if problem.kind == FailureKind::Keyring && problem.show_help {
        content = content.push(widgets::notice(
            Icon::About,
            format!("{UNAVAILABLE_HINT}. Подробности: {}", problem.text),
            false,
        ));
    }
    widgets::card(content.push(buttons))
}

// ---------------------------------------------------------------- вход

pub fn login<'a>(login: &'a Login, now: Instant, turn: f32) -> Element<'a, Message> {
    let shown = login.shown_code();
    let url = shown.map(|code| {
        let url = &code.verification_url;
        let host = url.host_str().unwrap_or_default();
        (url.as_str().to_owned(), format!("{host}{}", url.path()))
    });

    let mut content = column![
        widgets::logo(56.0),
        widgets::heading(
            format!("Вход в {APP_NAME}"),
            "Подтвердите вход на странице Яндекса. Пароль вводится только там — приложение его не видит."
                .to_owned(),
        ),
    ]
    .spacing(20)
    .align_x(Alignment::Center);
    if let Some(notice) = &login.notice {
        content = content.push(widgets::notice(Icon::About, notice.clone(), false));
    }

    let open_step: Element<'a, Message> = match &url {
        Some((full, short)) => widgets::link(
            short.clone(),
            Style::BodyStrong,
            Message::OpenUrl(full.clone()),
        ),
        None => theme::line("страницу входа", Style::Body, theme::text_secondary()).into(),
    };
    let steps = column![
        step(
            "1",
            row![
                theme::line("Откройте", Style::Body, theme::text_secondary()),
                open_step
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        ),
        step(
            "2",
            theme::line("Введите код:", Style::Body, theme::text_secondary()).into()
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    let copyable = login.code().is_some();
    content = content.push(column![steps, code_box(shown, copyable, turn)].spacing(16));

    let copied = login.copied_until.is_some_and(|until| now < until);
    let bottom: Element<'a, Message> = match &login.phase {
        Phase::Requesting => widgets::waiting("Получаем код…".to_owned(), turn),
        Phase::Waiting { .. } | Phase::Finishing { .. } => {
            let open = url.as_ref().map(|(full, _)| Message::OpenUrl(full.clone()));
            let buttons = row![
                widgets::wide_action(
                    Kind::Primary,
                    Some(Icon::ExternalLink),
                    "Открыть страницу",
                    open
                ),
                widgets::wide_action(
                    Kind::Secondary,
                    Some(if copied { Icon::Check } else { Icon::Copy }),
                    if copied {
                        "Скопировано"
                    } else {
                        "Скопировать код"
                    },
                    Some(Message::CopyCode)
                ),
            ]
            .spacing(12);
            let status: Element<'a, Message> = match &login.phase {
                Phase::Waiting { expires_at, .. } => {
                    let left = expires_at.saturating_duration_since(now).as_secs();
                    row![
                        widgets::waiting("Ждём подтверждения…".to_owned(), turn),
                        Space::new().width(Length::Fill),
                        theme::line(
                            format!("Код действует {}", crate::texts::clock(left)),
                            Style::Secondary,
                            theme::text_tertiary()
                        ),
                    ]
                    .align_y(Alignment::Center)
                    .into()
                }
                _ => widgets::waiting("Проверяем вход…".to_owned(), turn),
            };
            column![buttons, status].spacing(20).into()
        }
        Phase::Expired { .. } => column![
            widgets::notice(
                Icon::Expired,
                "Код истёк. Получите новый, чтобы продолжить.".to_owned(),
                true
            ),
            wide_new_code(),
        ]
        .spacing(20)
        .into(),
        Phase::Failed { message, .. } => column![
            widgets::notice(Icon::Error, message.clone(), true),
            wide_new_code()
        ]
        .spacing(20)
        .into(),
    };
    widgets::card(content.push(bottom))
}

fn wide_new_code<'a>() -> Element<'a, Message> {
    widgets::wide_action(
        Kind::Primary,
        Some(Icon::Retry),
        "Получить новый код",
        Some(Message::NewCode),
    )
}

fn step<'a>(number: &'a str, content: Element<'a, Message>) -> Element<'a, Message> {
    row![
        container(theme::line(number, Style::Caption, theme::text_secondary()))
            .center(24)
            .style(|_| container::Style {
                background: Some(theme::surface_3().into()),
                border: Border::default().rounded(widgets::ROUND),
                ..container::Style::default()
            }),
        content,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

/// Код устройства крупно. Трекинга в iced нет: буквы ставим по одной.
fn code_box<'a>(code: Option<&DeviceCode>, copyable: bool, turn: f32) -> Element<'a, Message> {
    let inner: Element<'a, Message> = match code {
        None => center(spinner(28.0, theme::accent(), turn)).into(),
        Some(code) => {
            let color = if copyable {
                theme::text_primary()
            } else {
                theme::text_disabled()
            };
            let letters = code
                .user_code
                .chars()
                .map(|ch| theme::line(ch.to_string(), Style::Code, color).into());
            stack![
                center(iced::widget::Row::with_children(letters).spacing(3)),
                right(widgets::icon_button(
                    Icon::Copy,
                    Size::S,
                    false,
                    copyable.then_some(Message::CopyCode)
                ))
                .center_y(Length::Fill)
                .padding(Padding::default().right(20)),
            ]
            .into()
        }
    };
    container(inner)
        .width(Length::Fill)
        .height(76)
        .style(|_| container::Style {
            background: Some(theme::surface_2().into()),
            border: Border::default().rounded(14),
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------- подписка

/// Заголовок, текст и подсказка экрана «Нужна подписка»: окно и плагин.
pub(super) fn paywall_texts(status: &AccountStatus) -> (&'static str, String, &'static str) {
    let name = status.account().name();
    match status.subscription() {
        Subscription::Missing { can_start_trial } => {
            let mut body = format!(
                "{APP_NAME} воспроизводит музыку только при активной подписке Яндекс Плюс. \
                 В аккаунте {name} подписки не нашлось."
            );
            if *can_start_trial {
                body.push_str(" Для аккаунта доступен пробный период.");
            }
            (
                "Нужна подписка Плюс",
                body,
                "Только что оформили подписку? Подождите минуту и проверьте снова.",
            )
        }
        Subscription::RegionUnavailable { region_code } => {
            let region = region_code
                .as_deref()
                .map(|code| format!(" (код региона {code})"))
                .unwrap_or_default();
            (
                "Сервис недоступен в регионе",
                format!(
                    "Сервис музыки недоступен в регионе аккаунта {name}{region}. \
                     Воспроизведение невозможно, даже если подписка Плюс есть."
                ),
                "Если вы сменили регион аккаунта, проверьте снова.",
            )
        }
        Subscription::Unconfirmed | Subscription::Offline | Subscription::Active(_) => (
            "Подписку не удалось подтвердить",
            format!(
                "Сервис не прислал понятных сведений о подписке Плюс для аккаунта {name}. \
                 Пока подписка не подтверждена, воспроизведение недоступно."
            ),
            "Попробуйте проверить снова через минуту.",
        ),
    }
}

pub fn paywall<'a>(paywall: &'a Paywall, turn: f32) -> Element<'a, Message> {
    let (title, body, hint) = paywall_texts(&paywall.status);
    let mut content = column![
        widgets::badge(Icon::Lock, theme::accent(), theme::accent_soft()),
        widgets::heading(title.to_owned(), body),
        widgets::notice(Icon::About, hint.to_owned(), false),
    ]
    .spacing(20)
    .align_x(Alignment::Center);
    if let Some(error) = &paywall.error {
        content = content.push(widgets::notice(Icon::Error, error.clone(), true));
    }
    let recheck: Element<'a, Message> = if paywall.checking {
        widgets::wide_action_with(
            Kind::Primary,
            Some(spinner(18.0, theme::on_accent(), turn).into()),
            "Проверяем…",
            Some(Message::Noop),
        )
    } else {
        widgets::wide_action(
            Kind::Primary,
            Some(Icon::Retry),
            "Проверить снова",
            Some(Message::Recheck),
        )
    };
    let buttons = row![
        recheck,
        widgets::wide_action(
            Kind::Secondary,
            Some(Icon::Logout),
            "Выйти",
            (!paywall.checking).then_some(Message::Logout)
        ),
    ]
    .spacing(12);
    let plus = row![
        theme::line(
            "Оформить подписку:",
            Style::Secondary,
            theme::text_tertiary()
        ),
        widgets::link(
            "plus.yandex.ru".to_owned(),
            Style::Secondary,
            Message::OpenUrl(PLUS_URL.to_owned())
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    widgets::card(content.push(buttons).push(plus))
}

// ---------------------------------------------------------------- поверх окна

/// Всплывающее сообщение над плеером.
/// Сообщение внизу, по центру между отступами `insets` (слева, справа).
/// `shown` — доля появления: сообщение поднимается и проявляется.
pub fn toast<'a>(text: &'a str, insets: (f32, f32), shown: f32) -> Element<'a, Message> {
    let card = container(theme::label(
        text,
        Style::BodyMedium,
        theme::alpha(theme::text_primary(), shown),
    ))
    .max_width(560)
    .padding([10, 16])
    .style(move |_| widgets::popover_card(shown, widgets::RADIUS_M));
    container(anim::motion(card).offset(0.0, 16.0 * (1.0 - shown)))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(
            Padding::default()
                .bottom(110)
                .left(insets.0)
                .right(insets.1),
        )
        .into()
}

/// Диалог поверх затемнения. Клик мимо карточки закрывает его.
/// `shown` — доля появления; `interactive: false` — диалог уже закрыт и тает,
/// клики проходят сквозь него.
/// `detail` — пояснение с данными для диалога восстановления статистики.
pub fn dialog<'a>(
    dialog: Dialog,
    shown: f32,
    interactive: bool,
    detail: &str,
    window: iced::Size,
) -> Element<'a, Message> {
    let body: Element<'a, Message> = match dialog {
        Dialog::Licenses => licenses(),
        Dialog::ConfirmLogout => confirm_logout(),
        Dialog::ConfirmResetSettings => confirm_reset_settings(),
        Dialog::SloplessConsent => slopless_consent(),
        Dialog::ConfirmListenReset => confirm_listen_reset(),
        Dialog::ConfirmListenRestore => confirm_listen_restore(detail.to_owned()),
        Dialog::ConfirmOfflineClear => confirm_offline_clear(),
        Dialog::WhatsNew => whats_new(window.height),
    };
    // У «Что нового» поля внутри: список идёт до края карточки, и его полоса
    // прокрутки не сужает текст с одной стороны.
    let (width, side) = match dialog {
        Dialog::WhatsNew => (520.0, 0.0),
        _ => (460.0, CARD_PAD),
    };
    let close = right(widgets::icon_button(
        Icon::Close,
        Size::S,
        false,
        Some(Message::CloseDialog),
    ))
    .padding(Padding::default().right(CARD_PAD - side));
    // Во всю ширину карточки: иначе крестик встал бы по краю текста.
    let card = container(stack![body, close].width(Length::Fill))
        .width(f32::min(width, window.width - 2.0 * CARD_GAP))
        .padding(Padding::from([CARD_PAD, side]))
        .style(|_| widgets::popover_card(1.0, widgets::RADIUS_XL));
    // Карточка чуть подрастает и проявляется, затемнение густеет.
    let hidden = 1.0 - shown;
    let card = anim::motion(card)
        .fade(shown)
        .scale(0.96 + 0.04 * shown)
        .offset(0.0, anim::DIALOG_RISE * hidden);
    let scrim = container(opaque(card))
        .center(Length::Fill)
        .style(move |_| container::Style {
            background: Some(theme::alpha(theme::scrim(), theme::scrim().a * shown).into()),
            ..container::Style::default()
        });
    if interactive {
        opaque(mouse_area(scrim).on_press(Message::CloseDialog))
    } else {
        scrim.into()
    }
}

/// Главные сторонние компоненты. Полный список зависимостей с лицензиями
/// кладём в релиз отдельным файлом.
const LICENSES: &[(&str, &str)] = &[
    ("iced — интерфейс", "MIT"),
    ("Inter — шрифт", "SIL Open Font License 1.1"),
    ("Lucide — иконки", "ISC"),
    ("tokio, reqwest, serde — сеть и данные", "MIT"),
    ("keyring-core — хранилище паролей", "MIT или Apache-2.0"),
    (
        "rustls, aws-lc-rs — защищённое соединение",
        "Apache-2.0, ISC, MIT",
    ),
    ("image — обложки", "MIT или Apache-2.0"),
    // MPL-2.0: код symphonia не меняем, исходники — github.com/pdeljanov/Symphonia.
    ("symphonia — декодер MP3, FLAC, Ogg, WAV, AAC", "MPL-2.0"),
    ("rfd — окно выбора файла", "MIT"),
    ("lofty — теги скачанных файлов", "MIT или Apache-2.0"),
    ("chrono — местное время и дата", "MIT или Apache-2.0"),
    ("rodio, cpal — вывод звука", "MIT или Apache-2.0"),
    ("md-5 — подпись ссылок", "MIT или Apache-2.0"),
    (
        "mdns-sd, if-addrs — поиск устройств в сети",
        "Apache-2.0 или MIT",
    ),
    ("tray-icon, muda — значок в трее", "MIT или Apache-2.0"),
    ("ksni — значок в трее в Linux", "Unlicense"),
    ("auto-launch — автозапуск", "MIT"),
];

fn licenses<'a>() -> Element<'a, Message> {
    let rows = LICENSES.iter().map(|(name, license)| {
        row![
            theme::label(*name, Style::Body, theme::text_primary()).width(Length::Fill),
            theme::label(*license, Style::Secondary, theme::text_secondary()),
        ]
        .spacing(12)
        .into()
    });
    column![
        theme::line("Сторонние лицензии", Style::Title, theme::text_primary()),
        theme::label(
            "Полный список зависимостей с текстами лицензий прилагается к релизу.",
            Style::Secondary,
            theme::text_secondary()
        ),
        iced::widget::Column::with_children(rows).spacing(10),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

fn slopless_consent<'a>() -> Element<'a, Message> {
    column![
        theme::line(
            "Ставить «Не нравится» ИИ-трекам?",
            Style::Title,
            theme::text_primary()
        ),
        theme::label(
            "Slopless будет отмечать пропущенные ИИ-треки как «Не нравится» в вашем \
             аккаунте. Это меняет рекомендации и видно на всех устройствах. Снять \
             отметку можно в списке «Не нравится» на сайте музыки.",
            Style::Body,
            theme::text_secondary()
        ),
        row![
            widgets::action(
                Kind::Primary,
                None,
                "Разрешить",
                Some(Message::AllowDislike)
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

fn confirm_reset_settings<'a>() -> Element<'a, Message> {
    column![
        theme::line("Сбросить настройки?", Style::Title, theme::text_primary()),
        theme::label(
            "Оформление, звук, эквалайзер, тексты, Discord и плагины вернутся к значениям \
             по умолчанию. Аккаунт, свои пресеты эквалайзера и замены треков останутся.",
            Style::Body,
            theme::text_secondary()
        ),
        row![
            widgets::action(
                Kind::Danger,
                None,
                "Сбросить",
                Some(Message::Settings(super::settings::Msg::ResetAll))
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

fn confirm_listen_reset<'a>() -> Element<'a, Message> {
    column![
        theme::line(
            "Сбросить время прослушивания?",
            Style::Title,
            theme::text_primary()
        ),
        theme::label(
            "Удалится всё накопленное время. Серия дней подряд и рекорд останутся. Отменить сброс нельзя.",
            Style::Body,
            theme::text_secondary()
        ),
        row![
            widgets::action(
                Kind::Danger,
                None,
                "Сбросить",
                Some(Message::Library(library::Message::Listen(
                    library::ListenMsg::ResetConfirmed
                )))
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

/// Текст с цифрами копии приходит из окна (`detail`): диалог без данных
/// внутри (`Dialog` — `Copy`) их не знает.
fn confirm_listen_restore<'a>(detail: String) -> Element<'a, Message> {
    column![
        theme::line(
            "Восстановить статистику из копии?",
            Style::Title,
            theme::text_primary()
        ),
        theme::label(detail, Style::Body, theme::text_secondary()),
        row![
            widgets::action(
                Kind::Primary,
                None,
                "Восстановить",
                Some(Message::Library(library::Message::Listen(
                    library::ListenMsg::RestoreConfirmed
                )))
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

/// «Что нового в X.Y.Z»: пункты установленной версии, прокрутка, если не
/// влезают, и переход ко всему списку.
/// `height` — высота окна в единицах раскладки.
fn whats_new<'a>(height: f32) -> Element<'a, Message> {
    let Some(release) = crate::changelog::current() else {
        return Space::new().into();
    };
    let items = container(super::settings::changelog_items(&release.items))
        .width(Length::Fill)
        .padding(Padding::from([0.0, CARD_PAD]));
    let items = scrollable(items)
        .width(Length::Fill)
        .direction(scroll::bar(8.0))
        .style(scroll::thin);
    let title = column![
        theme::line(
            format!("Что нового в {}", release.version),
            Style::Title,
            theme::text_primary()
        ),
        theme::line(
            release.date.as_str(),
            Style::Secondary,
            theme::text_tertiary()
        ),
    ]
    .spacing(4)
    .width(Length::Fill)
    .align_x(Alignment::Center);
    let buttons = row![
        widgets::wide_action(
            Kind::Secondary,
            None,
            "Все изменения",
            Some(Message::OpenWhatsNew)
        ),
        widgets::wide_action(Kind::Primary, None, "Понятно", Some(Message::CloseDialog)),
    ]
    .spacing(12)
    .padding(Padding::from([0.0, CARD_PAD]));
    column![
        title,
        container(scroll::smooth(items)).max_height(whats_new_list(height)),
        buttons
    ]
    .spacing(20)
    .into()
}

/// Высота списка «Что нового» в окне высотой `height`: карточка с кнопками
/// всегда помещается в окно целиком.
fn whats_new_list(height: f32) -> f32 {
    // Поля карточки и окна, заголовок с датой, кнопки и промежутки.
    const AROUND: f32 = 2.0 * (CARD_PAD + CARD_GAP) + 56.0 + 40.0 + 40.0;
    (height - AROUND).clamp(64.0, 460.0)
}

fn confirm_logout<'a>() -> Element<'a, Message> {
    column![
        theme::line("Выйти из аккаунта?", Style::Title, theme::text_primary()),
        theme::label(
            "Токен удалится с этого компьютера и будет отозван на сервере Яндекса. \
             Чтобы снова слушать музыку, нужно будет войти заново.",
            Style::Body,
            theme::text_secondary()
        ),
        row![
            widgets::action(
                Kind::Danger,
                Some(Icon::Logout),
                "Выйти",
                Some(Message::Logout)
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

fn confirm_offline_clear<'a>() -> Element<'a, Message> {
    column![
        theme::line(
            "Удалить всё скачанное?",
            Style::Title,
            theme::text_primary()
        ),
        theme::label(
            "Офлайн-копии удалятся с этого компьютера, а скачивание «Мне нравится» и \
             сохранение прослушанного выключатся. Файлы, сохранённые в вашу папку, останутся.",
            Style::Body,
            theme::text_secondary()
        ),
        row![
            widgets::action(
                Kind::Danger,
                None,
                "Удалить всё",
                Some(Message::ClearOffline)
            ),
            widgets::action(Kind::Secondary, None, "Отмена", Some(Message::CloseDialog)),
        ]
        .spacing(12),
    ]
    .spacing(16)
    .padding(Padding::default().top(4))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_new_fits_window() {
        // 300 — самое маленькое окно при масштабе 200 %: карточка ниже окна.
        for height in [300.0, 480.0, 600.0, 1400.0] {
            let card = whats_new_list(height) + 2.0 * CARD_PAD + 136.0;
            assert!(card + 2.0 * CARD_GAP <= height, "{height}: {card}");
        }
        assert!(whats_new_list(1400.0) <= 460.0);
    }
}
