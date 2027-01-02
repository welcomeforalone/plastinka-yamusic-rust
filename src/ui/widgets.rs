//! Общие элементы окна: кнопки, карточки, логотип, обложки, плашки.

use iced::widget::{
    Space, button, center, column, container, image, row, stack, text, text_input, tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Vector};

use super::Message;
use super::anim;
use super::icons::{Icon, icon, spinner};
use super::theme::{self, Style};

/// Скругления: обложка в строке; кнопка, поле и пункт меню; всплывающее меню;
/// остров окна и диалог.
pub const RADIUS_S: f32 = 6.0;
pub const RADIUS_M: f32 = 10.0;
pub const RADIUS_L: f32 = 14.0;
pub const RADIUS_XL: f32 = 16.0;
pub const ROUND: f32 = 999.0;

/// Заливка кнопки без акцента ([`theme::tint`]): в покое, при наведении и при
/// нажатии. У кнопки со значком в покое заливки нет.
pub const TINT: f32 = 0.055;
pub const TINT_HOVER: f32 = 0.1;
pub const TINT_PRESSED: f32 = 0.15;
const TINT_STRONG: f32 = 0.2;

/// Вид кнопки с подписью.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    /// [`Kind::Secondary`] на карточке: там заливка заметнее, иначе кнопка
    /// сливается с подложкой.
    OnCard,
    Danger,
}

impl Kind {
    /// Цвет подписи и иконки.
    fn content(self, enabled: bool) -> Color {
        if !enabled {
            return theme::text_disabled();
        }
        match self {
            Self::Primary => theme::on_accent(),
            Self::Secondary | Self::OnCard => theme::text_primary(),
            Self::Danger => theme::error(),
        }
    }

    fn background(self, status: button::Status) -> Option<Color> {
        use button::Status::{Active, Disabled, Hovered, Pressed};
        match (self, status) {
            (Self::Primary, Active) => Some(theme::accent_fill()),
            (Self::Primary, Hovered) => Some(theme::accent_hover()),
            (Self::Primary, Pressed) => Some(theme::accent_pressed()),
            (Self::Secondary, Active) => Some(theme::tint(TINT)),
            (Self::Secondary, Hovered) => Some(theme::tint(TINT_HOVER)),
            (Self::Secondary, Pressed) => Some(theme::tint(TINT_PRESSED)),
            (Self::OnCard, Active) => Some(theme::tint(TINT_HOVER)),
            (Self::OnCard, Hovered) => Some(theme::tint(TINT_PRESSED)),
            (Self::OnCard, Pressed) => Some(theme::tint(TINT_STRONG)),
            (Self::Danger, Active) => Some(theme::error_soft()),
            (Self::Danger, Hovered) => Some(theme::error_hover()),
            (Self::Danger, Pressed) => Some(theme::error_pressed()),
            (Self::Secondary | Self::OnCard, Disabled) => None,
            (_, Disabled) => Some(theme::tint(TINT)),
        }
    }
}

/// Стиль кнопки. Фон в покое и при наведении рисует [`anim::hover_fill`]
/// (плавно), здесь — только нажатие и недоступность.
fn button_style(kind: Kind, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Pressed | button::Status::Disabled => kind.background(status),
        button::Status::Active | button::Status::Hovered => None,
    };
    button::Style {
        background: background.map(Background::Color),
        text_color: kind.content(status != button::Status::Disabled),
        border: Border::default().rounded(RADIUS_M),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Кнопка с подписью и необязательной иконкой, высота 40.
/// `on_press: None` — кнопка недоступна.
pub fn action<'a>(
    kind: Kind,
    leading: Option<Icon>,
    caption: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let color = kind.content(on_press.is_some());
    action_with(
        kind,
        leading.map(|name| icon(name, 18.0, color).into()),
        caption,
        on_press,
    )
}

/// Кнопка с подписью на всю доступную ширину, содержимое по центру.
pub fn wide_action<'a>(
    kind: Kind,
    leading: Option<Icon>,
    caption: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let color = kind.content(on_press.is_some());
    action_button(
        kind,
        leading.map(|name| icon(name, 18.0, color).into()),
        caption,
        on_press,
        true,
    )
}

/// Кнопка, у которой вместо иконки свой элемент (например, спиннер).
pub fn action_with<'a>(
    kind: Kind,
    leading: Option<Element<'a, Message>>,
    caption: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    action_button(kind, leading, caption, on_press, false)
}

/// Широкая кнопка со своим элементом вместо иконки.
pub fn wide_action_with<'a>(
    kind: Kind,
    leading: Option<Element<'a, Message>>,
    caption: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    action_button(kind, leading, caption, on_press, true)
}

fn action_button<'a>(
    kind: Kind,
    leading: Option<Element<'a, Message>>,
    caption: &'a str,
    on_press: Option<Message>,
    wide: bool,
) -> Element<'a, Message> {
    let color = kind.content(on_press.is_some());
    let mut content = row![].spacing(8).align_y(Alignment::Center);
    let left = if leading.is_some() { 14.0 } else { 16.0 };
    if let Some(leading) = leading {
        content = content.push(leading);
    }
    content = content.push(theme::line(caption, Style::BodyStrong, color));
    let content = container(content).center_y(Length::Fill);
    let content = if wide {
        content.center_x(Length::Fill)
    } else {
        content
    };
    let enabled = on_press.is_some();
    let button = button(content)
        .width(if wide { Length::Fill } else { Length::Shrink })
        .height(40)
        .padding(Padding {
            top: 0.0,
            right: 16.0,
            bottom: 0.0,
            left,
        })
        .style(move |_, status| button_style(kind, status))
        .on_press_maybe(on_press);
    if !enabled {
        return button.into();
    }
    let idle = kind.background(button::Status::Active);
    let hovered = kind.background(button::Status::Hovered);
    let (idle, hovered) = match (idle, hovered) {
        (Some(idle), Some(hovered)) => (idle, hovered),
        (None, Some(hovered)) => (theme::clear(hovered), hovered),
        (Some(idle), None) => (idle, theme::clear(idle)),
        (None, None) => (Color::TRANSPARENT, Color::TRANSPARENT),
    };
    anim::hover_fill(button, idle, hovered, RADIUS_M).into()
}

/// Размер кнопки со значком.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// 40 px, иконка 20.
    M,
    /// 32 px, иконка 18.
    S,
}

/// Кнопка со значком. `active` — включённая функция (акцент).
/// Без `on_press` кнопка недоступна.
pub fn icon_button<'a>(
    name: Icon,
    size: Size,
    active: bool,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let (side, glyph) = match size {
        Size::M => (40.0, 20.0),
        Size::S => (32.0, 18.0),
    };
    icon_button_sized(name, side, glyph, active, on_press)
}

/// [`icon_button`] со своей стороной и размером значка.
pub fn icon_button_sized<'a>(
    name: Icon,
    side: f32,
    glyph: f32,
    active: bool,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let make = move |hovered: bool, on_press: Option<Message>| -> Element<'a, Message> {
        let color = match (enabled, active, hovered) {
            (false, _, _) => theme::text_disabled(),
            (true, true, _) => theme::accent_text(),
            (true, false, false) => theme::text_secondary(),
            (true, false, true) => theme::text_primary(),
        };
        button(center(icon(name, glyph, color)))
            .width(side)
            .height(side)
            .padding(0)
            .style(move |_, status| button::Style {
                background: match status {
                    button::Status::Pressed => Some(theme::tint(TINT).into()),
                    _ => None,
                },
                border: Border::default().rounded(RADIUS_M),
                ..button::Style::default()
            })
            .on_press_maybe(on_press)
            .into()
    };
    if enabled {
        anim::hover_fill(
            anim::swap(make(false, None), make(true, on_press)),
            theme::tint(0.0),
            theme::tint(TINT_HOVER),
            RADIUS_M,
        )
        .into()
    } else {
        make(false, None)
    }
}

/// Переключатель из нескольких вариантов: подсветка выбранного переезжает
/// пружиной. Вариант без сообщения недоступен. `plate` — с подложкой: она нужна
/// внутри карточек настроек, а на странице варианты стоят сами по себе.
pub fn segmented<'a>(
    items: impl IntoIterator<Item = (String, Option<Message>)>,
    selected: usize,
    plate: bool,
) -> Element<'a, Message> {
    const RADIUS: f32 = 8.0;
    const PAD: f32 = 3.0;
    let segments = items
        .into_iter()
        .enumerate()
        .map(|(index, (label, message))| {
            let make = move |label: String, color: Color| {
                button(container(theme::line(label, Style::SecondaryStrong, color)).center_y(30))
                    .padding([0, 12])
                    .style(|_, _| button::Style::default())
            };
            let Some(message) = message else {
                return make(label, theme::text_disabled()).into();
            };
            if index == selected {
                return make(label, theme::text_primary()).on_press(message).into();
            }
            anim::swap(
                make(label.clone(), theme::text_secondary()),
                make(label, theme::text_primary()).on_press(message),
            )
        });
    // В светлом тоне выбранный вариант — белая карточка с тенью на сером, в
    // тёмном — просто светлее.
    let (base, color, shadow) = match (theme::current_tone(), plate) {
        (theme::Tone::Dark, _) => (theme::surface_1(), theme::surface_4(), Shadow::default()),
        (theme::Tone::Light, true) => (
            theme::surface_3(),
            theme::surface_1(),
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.16),
                offset: Vector::new(0.0, 1.0),
                blur_radius: 3.0,
            },
        ),
        (theme::Tone::Light, false) => (theme::surface_1(), theme::surface_3(), Shadow::default()),
    };
    let strip = anim::glide(
        iced::widget::Row::from_iter(segments),
        selected,
        color,
        shadow,
        RADIUS,
    );
    if !plate {
        return strip.into();
    }
    container(strip)
        .padding(PAD)
        .style(move |_| container::Style {
            background: Some(base.into()),
            border: Border::default().rounded(RADIUS_M),
            ..container::Style::default()
        })
        .into()
}

/// Высота таблетки выбора и её скругление.
pub const CHOICE: f32 = 32.0;
pub const CHOICE_RADIUS: f32 = 9.0;

/// Таблетка выбора (настройки волны, пресеты эквалайзера): выбранная залита
/// акцентом.
pub fn choice<'a>(title: String, selected: bool, on_press: Message) -> Element<'a, Message> {
    choice_pill(title, selected, on_press, Length::Shrink, 12)
}

/// Таблетка выбора в сетке: занимает свою долю строки, подпись по центру.
pub fn choice_cell<'a>(title: String, selected: bool, on_press: Message) -> Element<'a, Message> {
    choice_pill(title, selected, on_press, Length::Fill, CHOICE_CELL_PAD)
}

/// Поле у подписи в [`choice_cell`].
pub const CHOICE_CELL_PAD: u16 = 8;

fn choice_pill<'a>(
    title: String,
    selected: bool,
    on_press: Message,
    width: Length,
    pad: u16,
) -> Element<'a, Message> {
    let color = if selected {
        theme::on_accent()
    } else {
        theme::text_primary()
    };
    let caption = container(theme::line(title, Style::SecondaryMedium, color))
        .center_x(width)
        .center_y(CHOICE);
    let pill = button(caption)
        .width(width)
        .padding([0, pad])
        .style(|_, _| button::Style::default())
        .on_press(on_press);
    let (idle, hovered) = choice_fill(selected);
    anim::hover_fill(pill, idle, hovered, CHOICE_RADIUS).into()
}

/// Заливка таблетки выбора: в покое и под мышью.
pub fn choice_fill(selected: bool) -> (Color, Color) {
    if selected {
        (theme::accent_fill(), theme::accent_hover())
    } else {
        (theme::surface_3(), theme::surface_4())
    }
}

/// Вид поля ввода: заливка без рамки, в фокусе — тонкая рамка акцентом.
pub fn field_style(_: &iced::Theme, status: text_input::Status) -> text_input::Style {
    // Рамка только в фокусе: прозрачная съедала бы пиксель заливки по краю.
    let (share, width) = match status {
        text_input::Status::Focused { .. } => (TINT_HOVER, 1.0),
        text_input::Status::Hovered => (TINT_HOVER, 0.0),
        text_input::Status::Active | text_input::Status::Disabled => (TINT, 0.0),
    };
    text_input::Style {
        background: theme::tint(share).into(),
        border: Border {
            color: theme::accent(),
            width,
            radius: RADIUS_M.into(),
        },
        icon: theme::text_tertiary(),
        placeholder: theme::text_tertiary(),
        value: theme::text_primary(),
        selection: theme::alpha(theme::accent(), 0.35),
    }
}

/// Ссылка справа от заголовка («Все треки»): тихая, под мышью с подложкой.
pub fn more_link<'a>(caption: &'a str, on_press: Message) -> Element<'a, Message> {
    let make = |color: Color| {
        button(theme::line(caption, Style::SecondaryStrong, color))
            .padding([4, 8])
            .style(|_, _| button::Style::default())
    };
    anim::hover_fill(
        anim::swap(
            make(theme::text_secondary()),
            make(theme::text_primary()).on_press(on_press),
        ),
        theme::tint(0.0),
        theme::tint(TINT),
        8.0,
    )
    .into()
}

/// Подсказка при наведении.
pub fn with_tooltip<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: impl iced::widget::text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(
        content,
        // Цвета наоборот: подсказку не спутать с меню и карточками.
        container(theme::line(tip, Style::Caption, theme::bg()))
            .padding([5, 9])
            .style(|_| container::Style {
                background: Some(theme::text_primary().into()),
                border: Border::default().rounded(7),
                ..container::Style::default()
            }),
        position,
    )
    .gap(6)
    .into()
}

/// `Shadow/Raised`.
pub fn raised_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, theme::shadow_alpha(0.35)),
        offset: Vector::new(0.0, 4.0),
        blur_radius: 12.0,
    }
}

/// `Shadow/Popover`.
pub fn popover_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, theme::shadow_alpha(0.5)),
        offset: Vector::new(0.0, 12.0),
        blur_radius: 32.0,
    }
}

/// Карточка всплывающей панели со скруглением `radius`: фон, рамка и тень с
/// общей непрозрачностью `alpha` (для появления и ухода панели).
pub fn popover_card(alpha: f32, radius: f32) -> container::Style {
    let alpha = alpha.clamp(0.0, 1.0);
    let mut shadow = popover_shadow();
    shadow.color.a *= alpha;
    container::Style {
        background: Some(theme::alpha(theme::popover(), alpha).into()),
        border: Border::default()
            .rounded(radius)
            .width(1)
            .color(theme::alpha(theme::border(), alpha)),
        shadow,
        ..container::Style::default()
    }
}

/// Общая рамка для выпадающих меню трека и волны.
pub fn menu_card() -> container::Style {
    popover_card(1.0, RADIUS_L)
}

/// Сплошной прямоугольник: фон, разделитель, полоса скелетона.
pub fn block<'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    color: Color,
    radius: f32,
) -> Element<'a, Message> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border::default().rounded(radius),
            ..container::Style::default()
        })
        .into()
}

/// Горизонтальный разделитель 1 px.
pub fn divider<'a>() -> Element<'a, Message> {
    block(Length::Fill, 1, theme::border(), 0.0)
}

/// Тень большой обложки в шапке.
pub fn cover_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, theme::shadow_alpha(0.5)),
        offset: Vector::new(0.0, 8.0),
        blur_radius: 24.0,
    }
}

/// Скругление карточек на странице: строк настроек, блоков статистики.
pub const RADIUS_CARD: f32 = 12.0;

/// Карточка на странице: спокойная заливка без рамки.
pub fn card_style(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(theme::surface_2().into()),
        border: Border::default().rounded(RADIUS_CARD),
        ..container::Style::default()
    }
}

/// Карточка входа и подписки: остров шириной 480 px.
pub fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(480)
        .padding(40)
        .style(|_| container::Style {
            background: Some(theme::surface_1().into()),
            border: Border::default().rounded(RADIUS_XL),
            ..container::Style::default()
        })
        .into()
}

/// Круг 64 px с иконкой 28 px: заголовок карточки.
pub fn badge<'a>(name: Icon, color: Color, background: Color) -> Element<'a, Message> {
    container(center(icon(name, 28.0, color)))
        .width(64)
        .height(64)
        .style(move |_| container::Style {
            background: Some(background.into()),
            border: Border::default().rounded(ROUND),
            ..container::Style::default()
        })
        .into()
}

/// Плашка с иконкой и текстом: ошибка (`error-soft`) или пояснение (`surface-2`).
pub fn notice<'a>(name: Icon, message: String, error: bool) -> Element<'a, Message> {
    let (icon_color, text_color, background) = if error {
        (theme::error(), theme::text_primary(), theme::error_soft())
    } else {
        (
            theme::text_secondary(),
            theme::text_secondary(),
            theme::surface_2(),
        )
    };
    container(
        row![
            icon(name, 20.0, icon_color),
            theme::label(message, Style::Secondary, text_color).width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([12, 14])
    .style(move |_| container::Style {
        background: Some(background.into()),
        border: Border::default().rounded(RADIUS_M),
        ..container::Style::default()
    })
    .into()
}

/// Логотип: чёрная виниловая пластинка с наклейкой цвета акцента. Диаметр
/// `size`. Диск чёрный в любой теме, как настоящий: дорожки — полупрозрачный
/// белый поверх диска, а не цвета темы (в светлой теме те были светлыми
/// кольцами на чёрном). Светлая обводка края нужна только на тёмном фоне.
pub fn logo<'a>(size: f32) -> Element<'a, Message> {
    let disc =
        |diameter: f32, fill: Option<Color>, stroke: Option<Color>| -> Element<'a, Message> {
            center(
                container(Space::new())
                    .width(diameter)
                    .height(diameter)
                    .style(move |_| container::Style {
                        background: fill.map(Background::Color),
                        border: Border {
                            color: stroke.unwrap_or(Color::TRANSPARENT),
                            width: if stroke.is_some() { 1.0 } else { 0.0 },
                            radius: ROUND.into(),
                        },
                        ..container::Style::default()
                    }),
            )
            .into()
        };
    let scale = size / 28.0;
    let groove = Color {
        a: 0.1,
        ..Color::WHITE
    };
    let edge = match theme::current_tone() {
        theme::Tone::Dark => Some(theme::surface_4()),
        theme::Tone::Light => None,
    };
    container(stack![
        disc(size, Some(Color::from_rgb8(0x08, 0x09, 0x0B)), edge),
        disc(22.0 * scale, None, Some(groove)),
        disc(17.0 * scale, None, Some(groove)),
        disc(11.0 * scale, Some(theme::accent()), None),
        disc((3.0 * scale).max(2.0), Some(theme::bg()), None),
    ])
    .width(size)
    .height(size)
    .into()
}

/// Обложка: картинка, заглушка-градиент или `surface-3`, пока грузится.
pub enum CoverArt<'h> {
    /// Картинка и её непрозрачность.
    Image(&'h image::Handle, f32),
    Placeholder(Background),
    Loading,
}

/// Картинка обложки без подложки.
pub fn picture<'a>(
    handle: &image::Handle,
    size: f32,
    radius: f32,
    opacity: f32,
) -> Element<'a, Message> {
    image(handle.clone())
        .width(size)
        .height(size)
        .border_radius(radius)
        .opacity(opacity * theme::ink())
        .into()
}

pub fn cover<'a>(art: CoverArt<'_>, size: f32, radius: f32) -> Element<'a, Message> {
    match art {
        CoverArt::Image(handle, opacity) => {
            let picture = picture(handle, size, radius, opacity);
            if opacity >= 1.0 {
                picture
            } else {
                // Свежая обложка проявляется поверх заглушки загрузки.
                stack![block(size, size, theme::surface_3(), radius), picture].into()
            }
        }
        CoverArt::Placeholder(background) => container(Space::new())
            .width(size)
            .height(size)
            .style(move |_| container::Style {
                background: Some(background.scale_alpha(theme::ink())),
                border: Border::default().rounded(radius),
                ..container::Style::default()
            })
            .into(),
        CoverArt::Loading => block(size, size, theme::surface_3(), radius),
    }
}

/// Строка «спиннер + подпись».
pub fn waiting<'a>(caption: String, turn: f32) -> Element<'a, Message> {
    row![
        spinner(16.0, theme::accent(), turn),
        theme::line(caption, Style::Secondary, theme::text_secondary()),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// Текстовая ссылка акцентом.
pub fn link<'a>(caption: String, style: Style, on_press: Message) -> Element<'a, Message> {
    let font = match style {
        Style::BodyStrong | Style::CaptionStrong => theme::SEMIBOLD,
        _ => theme::REGULAR,
    };
    button(text(caption).font(font).size(match style {
        Style::Caption | Style::CaptionStrong => 12.0,
        Style::Secondary => 13.0,
        _ => 14.0,
    }))
    .padding(0)
    .style(|_, status| button::Style {
        background: None,
        text_color: if status == button::Status::Hovered {
            theme::text_primary()
        } else {
            theme::accent_text()
        },
        ..button::Style::default()
    })
    .on_press(on_press)
    .into()
}

/// Заголовок и текст карточки по центру.
pub fn heading<'a>(title: String, body: String) -> Element<'a, Message> {
    column![
        theme::label(title, Style::Title, theme::text_primary()).center(),
        theme::label(body, Style::Body, theme::text_secondary())
            .center()
            .width(Length::Fill),
    ]
    .spacing(12)
    .align_x(Alignment::Center)
    .into()
}
