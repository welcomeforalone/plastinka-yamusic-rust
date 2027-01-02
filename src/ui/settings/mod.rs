//! Экран «Настройки»: слева разделы с поиском и кнопкой «Сбросить всё»,
//! справа страница выбранного раздела из карточек. Состояние экрана (раздел,
//! запрос) живёт в окне и в `config.toml` не пишется.

pub mod controls;
mod eq_bands;
mod eq_page;
mod pages;
mod pair;
mod toggle;

use std::borrow::Cow;

use iced::widget::{Space, button, column, container, row, scrollable};
use iced::{Alignment, Border, Element, Length, Padding, Shadow, Task};

use super::Message as App;
use super::anim;
use super::icons::{Icon, icon};
use super::library::{Library, PAGE_SIDE, PAGE_TOP};
use super::palette;
use super::scroll;
use super::theme::{self, Style};
use super::widgets;
use super::{Dialog, Prefs};
use crate::discord;
use crate::player::eq::EqState;
use controls::Field;
pub use eq_page::{Msg as EqMsg, update as update_eq};
pub use pages::{changelog_items, sound_options};

/// Прокручиваемая страница и поле поиска: для прокрутки в начало и фокуса.
const PAGE_ID: &str = "settings-page";
const SEARCH_ID: &str = "settings-search";
/// Ширина карточек, навигации (обычной и узкой) и отступ слева в узкой.
const PAGE_MAX: f32 = 920.0;
const NAV_WIDTH: f32 = 312.0;
const NAV_WIDTH_NARROW: f32 = 244.0;
const NAV_SIDE_NARROW: f32 = 24.0;
/// Отступ справа от поиска и «Сбросить всё»: там у списка разделов полоса
/// прокрутки.
const NAV_RIGHT: f32 = 10.0;
/// Поля страницы: сверху, справа (с полосой прокрутки), снизу и слева; рядом с
/// узкой навигацией слева меньше.
const BODY: [f32; 4] = [30.0, 22.0, 32.0, 30.0];
const BODY_LEFT_NARROW: f32 = 22.0;
/// Промежутки: между карточками и под шапкой страницы.
const CARD_GAP: f32 = 8.0;
const HEADER_GAP: f32 = 20.0;
/// Место справа от меню уже этого — навигация узкая, ещё уже — лента разделов
/// сверху. Считается по месту, а не по окну: при крупном масштабе и раскрытом
/// меню навигации иначе не хватало ширины.
const NARROW_BELOW: f32 = 820.0;
const RIBBON_BELOW: f32 = 640.0;
/// Размер заголовка «Настройки» в узкой навигации: крупный в неё не влезает.
const NARROW_TITLE: f32 = 28.0;
/// Высота пункта навигации.
const NAV_ITEM: f32 = 36.0;
/// Поля страницы в режиме ленты. Шапка там не прокручивается, поэтому сверху
/// поле меньше обычного.
const RIBBON_SIDE: f32 = 20.0;
const RIBBON_TOP: f32 = 18.0;

/// Группа разделов в навигации.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Main,
    Player,
    Extensions,
    Network,
    System,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Self::Main => "Основное",
            Self::Player => "Плеер",
            Self::Extensions => "Расширения",
            Self::Network => "Сеть",
            Self::System => "Система",
        }
    }
}

/// Раздел настроек.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Appearance,
    Sound,
    Equalizer,
    Lyrics,
    Downloads,
    Offline,
    Plugins,
    Discord,
    Together,
    Startup,
    Account,
    WhatsNew,
    Updates,
    About,
}

impl Category {
    /// Разделы в порядке навигации.
    pub const ALL: [Self; 14] = [
        Self::Appearance,
        Self::Sound,
        Self::Equalizer,
        Self::Lyrics,
        Self::Downloads,
        Self::Offline,
        Self::Plugins,
        Self::Discord,
        Self::Together,
        Self::Startup,
        Self::Account,
        Self::WhatsNew,
        Self::Updates,
        Self::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Оформление",
            Self::Sound => "Звук",
            Self::Equalizer => "Эквалайзер",
            Self::Lyrics => "Текст песни",
            Self::Downloads => "Сохранение файлами",
            Self::Offline => "Офлайн",
            Self::Plugins => "Плагины",
            Self::Discord => "Discord",
            Self::Together => "Слушать вместе",
            Self::Startup => "Запуск и трей",
            Self::Account => "Аккаунт",
            Self::WhatsNew => "Что нового",
            Self::Updates => "Обновления",
            Self::About => "О программе",
        }
    }

    /// Пояснение под названием раздела в шапке страницы.
    pub fn summary(self) -> &'static str {
        match self {
            Self::Appearance => "Акцент, масштаб и визуализатор",
            Self::Sound => "Качество потока и громкость",
            Self::Equalizer => "Десять полос, пресеты и предусилитель",
            Self::Lyrics => "Откуда брать текст",
            Self::Downloads => "Сохранение треков файлами в вашу папку",
            Self::Offline => "Музыка без интернета: что скачивать и сколько",
            Self::Plugins => "Встроенные модули: FckCensor включён сразу, остальные выключены",
            Self::Discord => "Статус «Слушает» в профиле Discord",
            Self::Together => "Один трек на двух ваших устройствах в одной сети",
            Self::Startup => "Сворачивание в трей и автозапуск",
            Self::Account => "Профиль и подписка",
            Self::WhatsNew => "Что изменилось в каждой версии",
            Self::Updates => "Версия, проверка и автообновление",
            Self::About => "Версия, лицензии, авторство",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Appearance => Icon::Palette,
            Self::Sound => Icon::Volume,
            Self::Equalizer => Icon::Equalizer,
            Self::Lyrics => Icon::Lyrics,
            Self::Downloads => Icon::ExternalLink,
            Self::Offline => Icon::Download,
            Self::Plugins => Icon::Plug,
            Self::Discord => Icon::Chat,
            Self::Together => Icon::Devices,
            Self::Startup => Icon::MiniPlayer,
            Self::Account => Icon::Artist,
            Self::WhatsNew => Icon::Sparkles,
            Self::Updates => Icon::Retry,
            Self::About => Icon::About,
        }
    }

    fn group(self) -> Group {
        match self {
            Self::Appearance => Group::Main,
            Self::Sound | Self::Equalizer | Self::Lyrics | Self::Downloads | Self::Offline => {
                Group::Player
            }
            Self::Plugins => Group::Extensions,
            Self::Discord | Self::Together => Group::Network,
            Self::Startup | Self::Account | Self::WhatsNew | Self::Updates | Self::About => {
                Group::System
            }
        }
    }
}

/// Состояние экрана: открытый раздел и запрос поиска.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub category: Category,
    pub query: String,
    /// Поле имени своего пресета эквалайзера.
    pub eq_name: eq_page::NameField,
    /// Обновление программы («Обновления»).
    pub update: super::updates::State,
    /// Значок в трее создан (иначе строки «в трей» неактивны).
    pub tray: bool,
    /// Автозапуск включён в системе (в `config.toml` не пишется).
    pub autostart: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            category: Category::Appearance,
            query: String::new(),
            eq_name: eq_page::NameField::default(),
            update: super::updates::State::default(),
            tray: false,
            autostart: false,
        }
    }
}

/// Сообщения экрана настроек.
#[derive(Debug, Clone)]
pub enum Msg {
    /// Открыть раздел (и очистить запрос).
    Open(Category),
    Query(String),
    ClearQuery,
    /// Подтверждён диалог «Сбросить настройки?»: обрабатывает окно.
    ResetAll,
    /// Страница эквалайзера: разбирает окно (там состояние и плеер).
    Eq(eq_page::Msg),
}

impl State {
    /// Применяет сообщение экрана. `ResetAll` окно разбирает само.
    pub fn update(&mut self, msg: Msg) -> Task<App> {
        match msg {
            Msg::Open(category) => {
                self.category = category;
                self.query.clear();
                scroll_to_top()
            }
            Msg::Query(query) => {
                self.query = query;
                scroll_to_top()
            }
            Msg::ClearQuery => {
                self.query.clear();
                scroll_to_top()
            }
            Msg::ResetAll | Msg::Eq(_) => Task::none(),
        }
    }

    /// Фокус на поле имени пресета (после «Сохранить как…»).
    pub fn focus_eq_name() -> Task<App> {
        iced::widget::operation::focus(eq_page::NAME_ID)
    }

    /// Esc в поле поиска: очищает запрос. `false` — запрос и так пуст.
    pub fn clear_query(&mut self) -> bool {
        if self.query.is_empty() {
            return false;
        }
        self.query.clear();
        true
    }
}

fn scroll_to_top() -> Task<App> {
    iced::widget::operation::scroll_to(
        PAGE_ID,
        scrollable::AbsoluteOffset {
            x: None,
            y: Some(0.0),
        },
    )
}

/// Запись страницы: одна строка настройки (или блок строк) и то, по чему её
/// ищут.
pub struct Entry<'a> {
    /// Заголовок строки.
    pub title: Cow<'a, str>,
    /// Пояснение.
    pub hint: Cow<'a, str>,
    /// Дополнительные слова для поиска через пробел.
    pub keywords: &'static str,
    /// Готовая строка.
    pub view: Element<'a, App>,
    /// Поля карточки у записи свои (ряды внутри доходят почти до краёв).
    bleed: bool,
}

impl<'a> Entry<'a> {
    pub fn new(
        title: impl Into<Cow<'a, str>>,
        hint: impl Into<Cow<'a, str>>,
        keywords: &'static str,
        view: Element<'a, App>,
    ) -> Self {
        Self {
            title: title.into(),
            hint: hint.into(),
            keywords,
            view,
            bleed: false,
        }
    }

    /// Запись сама отвечает за отступы от краёв карточки.
    fn bleed(self) -> Self {
        Self {
            bleed: true,
            ..self
        }
    }

    /// Карточка с этой записью.
    fn card(self) -> Element<'a, App> {
        let pad = if self.bleed {
            Padding::ZERO
        } else {
            Padding::from([controls::CARD_PAD_Y, controls::CARD_PAD_X])
        };
        container(self.view)
            .padding(pad)
            .width(Length::Fill)
            .style(widgets::card_style)
            .into()
    }

    /// Подходит ли запись под запрос (см. [`matches`]); `category` — название
    /// раздела тоже участвует в поиске.
    fn found_by(&self, query: &str, category: Category) -> bool {
        matches(
            query,
            &[&self.title, &self.hint, self.keywords, category.title()],
        )
    }
}

/// Всё, что нужно страницам: окно главного экрана, настройки, палитра,
/// эквалайзер.
pub struct Ctx<'a> {
    pub library: &'a Library,
    pub prefs: Prefs,
    pub palette: &'a palette::State,
    pub eq: &'a EqState,
    pub eq_name: &'a eq_page::NameField,
    /// Физических пикселей в логическом (для аватара).
    pub pixel_scale: f32,
    /// Состояние обновления программы.
    pub update: &'a super::updates::State,
    /// Значок в трее создан.
    pub tray: bool,
    /// Автозапуск включён в системе.
    pub autostart: bool,
}

// ------------------------------------------------------------------ поиск

/// Приведение текста к виду для сравнения: без регистра, «ё» = «е».
fn fold(text: &str) -> String {
    text.to_lowercase().replace('ё', "е")
}

/// Ищут ли сейчас: запрос из одних пробелов — это пустой запрос.
pub fn is_searching(query: &str) -> bool {
    !query.trim().is_empty()
}

/// Все слова запроса входят в один из `parts` (без учёта регистра, «ё» = «е»).
/// Пустой запрос подходит всему.
pub fn matches(query: &str, parts: &[&str]) -> bool {
    let haystack = parts
        .iter()
        .map(|part| fold(part))
        .collect::<Vec<_>>()
        .join(" ");
    fold(query)
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

// ------------------------------------------------------------------ сброс

/// Эквалайзер после «Сбросить всё»: параметры и выбранный пресет по
/// умолчанию, свои пресеты остаются.
pub fn reset_eq(current: &EqState) -> EqState {
    EqState {
        custom: current.custom.clone(),
        ..EqState::default()
    }
}

/// Настройки после «Сбросить всё»: всё по умолчанию, кроме вида меню.
/// `discord_ready` пересчитывается по `discord_app_id` из `config.toml`,
/// `genius_ready` — по `genius_token`.
pub fn reset_prefs(
    current: &Prefs,
    discord_override: Option<&str>,
    genius_override: Option<&str>,
) -> Prefs {
    Prefs {
        sidebar_collapsed: current.sidebar_collapsed,
        // Меньший предел места молча удалил бы скачанное.
        offline: current.offline,
        discord_ready: !discord::app_id(discord_override, discord::AppName::default()).is_empty(),
        genius_ready: !crate::lyrics::genius::token(genius_override).is_empty(),
        ..Prefs::default()
    }
}

// ------------------------------------------------------------------- вид

/// Ширина карточек на странице, если справа от меню есть `width`.
fn cards_width(width: f32) -> f32 {
    let [_, right, _, left] = BODY;
    let free = if width < RIBBON_BELOW {
        width - 2.0 * RIBBON_SIDE
    } else if width < NARROW_BELOW {
        width - NAV_WIDTH_NARROW - BODY_LEFT_NARROW - right
    } else {
        width - NAV_WIDTH - left - right
    };
    free.clamp(0.0, PAGE_MAX)
}

/// Экран настроек. `width` — ширина места справа от меню в единицах
/// раскладки.
pub fn view<'a>(ctx: Ctx<'a>, state: &'a State, width: f32) -> Element<'a, App> {
    let body = page(&ctx, state, cards_width(width));
    if width < RIBBON_BELOW {
        return ribbon_layout(body, state);
    }
    let narrow = width < NARROW_BELOW;
    let [top, right, bottom, left] = BODY;
    let left = if narrow { BODY_LEFT_NARROW } else { left };
    let page = scrolled(
        body,
        Padding {
            top,
            right,
            bottom,
            left,
        },
    );
    row![navigation(state, narrow), page]
        .height(Length::Fill)
        .into()
}

/// Прокручиваемая страница с полями `pad`.
fn scrolled<'a>(body: Element<'a, App>, pad: Padding) -> Element<'a, App> {
    scroll::smooth(
        scrollable(
            container(container(body).width(Length::Fill).max_width(PAGE_MAX))
                .width(Length::Fill)
                .padding(pad),
        )
        .id(PAGE_ID)
        .direction(scroll::bar(scroll::EDGE))
        .style(scroll::thin)
        .width(Length::Fill)
        .height(Length::Fill),
    )
}

/// Узкое окно: название, поиск и лента разделов сверху, страница под ними,
/// «Сбросить всё» в конце страницы.
fn ribbon_layout<'a>(body: Element<'a, App>, state: &'a State) -> Element<'a, App> {
    let top = column![
        theme::line("Настройки", Style::Display, theme::text_primary()),
        search_field(state),
        ribbon(state),
    ]
    .spacing(10)
    .padding(Padding {
        top: RIBBON_TOP,
        right: RIBBON_SIDE,
        bottom: 0.0,
        left: RIBBON_SIDE,
    });
    let page = scrolled(
        column![body, Space::new().height(24), reset_button()].into(),
        Padding {
            top: 12.0,
            right: RIBBON_SIDE,
            bottom: PAGE_TOP,
            left: RIBBON_SIDE,
        },
    );
    column![top, page].height(Length::Fill).into()
}

/// Левая колонка: название, поиск, разделы по группам и «Сбросить всё».
fn navigation(state: &State, narrow: bool) -> Element<'_, App> {
    let mut groups: Vec<Element<'_, App>> = Vec::new();
    let mut last = None;
    // Подсветка ищет выбранный раздел по месту в колонке, вместе с подписями.
    let mut target = 0;
    for category in Category::ALL {
        let group = category.group();
        if last != Some(group) {
            last = Some(group);
            groups.push(
                container(theme::line(
                    group.title(),
                    Style::Caption,
                    theme::text_tertiary(),
                ))
                .padding(Padding {
                    top: 14.0,
                    right: 12.0,
                    bottom: 4.0,
                    left: 12.0,
                })
                .into(),
            );
        }
        if state.category == category {
            target = groups.len();
        }
        groups.push(nav_item(category, state.category == category));
    }
    let groups = anim::glide(
        column(groups).spacing(2).width(Length::Fill),
        target,
        theme::surface_2(),
        Shadow::default(),
        widgets::RADIUS_M,
    );
    let title = theme::line("Настройки", Style::Display, theme::text_primary());
    let (title, width, side) = if narrow {
        (title.size(NARROW_TITLE), NAV_WIDTH_NARROW, NAV_SIDE_NARROW)
    } else {
        (title, NAV_WIDTH, PAGE_SIDE)
    };
    let inset = |top: f32, bottom: f32| Padding {
        top,
        right: NAV_RIGHT,
        bottom,
        left: 0.0,
    };
    column![
        title,
        container(search_field(state)).padding(inset(16.0, 8.0)),
        scroll::smooth(
            scrollable(container(groups).padding(inset(0.0, 0.0)))
                .direction(scroll::bar(scroll::EDGE))
                .style(scroll::thin)
                .height(Length::Fill)
        ),
        container(reset_button()).padding(inset(12.0, 0.0)),
    ]
    .width(width)
    .height(Length::Fill)
    .padding(Padding {
        top: PAGE_TOP,
        right: 0.0,
        bottom: 20.0,
        left: side,
    })
    .into()
}

fn search_field(state: &State) -> Element<'_, App> {
    controls::text_field(
        Field {
            id: Some(SEARCH_ID),
            placeholder: "Найти настройку",
            value: &state.query,
            icon: Some(Icon::Search),
            width: Length::Fill,
        },
        |query| App::Settings(Msg::Query(query)),
        Some(App::Settings(Msg::ClearQuery)),
    )
}

/// Значок и название раздела; подсветку под выбранным рисует [`anim::glide`].
fn nav_label<'a>(category: Category, selected: bool, glyph: f32) -> Element<'a, App> {
    let make = |hovered: bool| -> Element<'a, App> {
        let (icon_color, style, color) = if selected {
            (
                theme::accent_text(),
                Style::BodyStrong,
                theme::text_primary(),
            )
        } else if hovered {
            (
                theme::text_primary(),
                Style::BodyMedium,
                theme::text_primary(),
            )
        } else {
            (
                theme::text_secondary(),
                Style::BodyMedium,
                theme::text_secondary(),
            )
        };
        container(
            row![
                icon(category.icon(), glyph, icon_color),
                theme::line(category.title(), style, color),
            ]
            .spacing(if glyph < 18.0 { 8 } else { 12 })
            .align_y(Alignment::Center),
        )
        .height(NAV_ITEM)
        .center_y(NAV_ITEM)
        .padding([0, 12])
        .into()
    };
    anim::swap(make(false), make(true))
}

/// Пункт навигации.
fn nav_item<'a>(category: Category, selected: bool) -> Element<'a, App> {
    button(container(nav_label(category, selected, 18.0)).width(Length::Fill))
        .width(Length::Fill)
        .height(NAV_ITEM)
        .padding(0)
        .style(nav_style)
        .on_press(App::Settings(Msg::Open(category)))
        .into()
}

fn nav_style(_: &iced::Theme, status: button::Status) -> button::Style {
    button::Style {
        background: match status {
            button::Status::Pressed => Some(theme::tint(widgets::TINT).into()),
            _ => None,
        },
        border: Border::default().rounded(widgets::RADIUS_M),
        ..button::Style::default()
    }
}

/// Лента разделов для узкого окна: те же пункты в ряд с горизонтальной
/// прокруткой.
fn ribbon(state: &State) -> Element<'_, App> {
    let target = Category::ALL
        .iter()
        .position(|category| *category == state.category)
        .unwrap_or_default();
    let items = row(Category::ALL.into_iter().map(|category| {
        button(nav_label(category, state.category == category, 16.0))
            .height(NAV_ITEM)
            .padding(0)
            .style(nav_style)
            .on_press(App::Settings(Msg::Open(category)))
            .into()
    }))
    .spacing(4);
    let items = anim::glide(
        items,
        target,
        theme::surface_2(),
        Shadow::default(),
        widgets::RADIUS_M,
    );
    scrollable(container(items).padding(Padding::default().bottom(8)))
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(4).scroller_width(4),
        ))
        .style(scroll::thin)
        .into()
}

/// «Сбросить всё»: тихая кнопка с текстом цвета ошибки, дальше — диалог
/// подтверждения.
fn reset_button<'a>() -> Element<'a, App> {
    let button = button(
        container(theme::line(
            "Сбросить всё",
            Style::BodyStrong,
            theme::error(),
        ))
        .center(Length::Fill),
    )
    .width(Length::Fill)
    .height(40)
    .padding(0)
    .style(nav_style)
    .on_press(App::OpenDialog(Dialog::ConfirmResetSettings));
    anim::hover_fill(
        button,
        theme::tint(widgets::TINT),
        theme::tint(widgets::TINT_HOVER),
        widgets::RADIUS_M,
    )
    .into()
}

/// Страница: раздел или, при запросе, найденные записи всех разделов. `room` —
/// ширина карточек.
fn page<'a>(ctx: &Ctx<'a>, state: &'a State, room: f32) -> Element<'a, App> {
    if is_searching(&state.query) {
        return search_results(ctx, &state.query, room);
    }
    let category = state.category;
    column![
        controls::header(category.title(), category.summary()),
        cards(pages::entries(category, ctx, room)),
    ]
    .spacing(HEADER_GAP)
    .into()
}

/// Записи одна под другой, каждая в своей карточке.
fn cards<'a>(entries: Vec<Entry<'a>>) -> Element<'a, App> {
    column(entries.into_iter().map(Entry::card))
        .spacing(CARD_GAP)
        .into()
}

/// Найденные записи, сгруппированные по разделам; название раздела — ссылка.
fn search_results<'a>(ctx: &Ctx<'a>, query: &str, room: f32) -> Element<'a, App> {
    let mut found = column![].spacing(HEADER_GAP);
    let mut count = 0usize;
    for category in Category::ALL {
        let entries: Vec<Entry<'a>> = pages::entries(category, ctx, room)
            .into_iter()
            .filter(|entry| entry.found_by(query, category))
            .collect();
        if entries.is_empty() {
            continue;
        }
        count += entries.len();
        let heading = |color: iced::Color| {
            button(theme::line(category.title(), Style::Headline, color))
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(App::Settings(Msg::Open(category)))
        };
        let heading = anim::swap(
            heading(theme::text_primary()),
            heading(theme::accent_text()),
        );
        found = found.push(column![heading, cards(entries)].spacing(10));
    }
    if count == 0 {
        return container(
            column![
                theme::line("Ничего не нашлось", Style::Headline, theme::text_primary()),
                theme::label(
                    "Проверьте запрос или попробуйте другое слово",
                    Style::Secondary,
                    theme::text_tertiary(),
                ),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .padding(Padding::default().top(48))
        .into();
    }
    found.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::AudioQuality;

    #[test]
    fn empty_query_matches_nothing_in_particular() {
        assert!(!is_searching(""));
        assert!(!is_searching("   \t "));
        assert!(is_searching(" а "));
        // Пустой запрос подходит любой записи: страница просто не фильтруется.
        assert!(matches("", &["Акцент"]));
        assert!(matches("   ", &["Акцент"]));
    }

    #[test]
    fn ignores_case() {
        assert!(matches("АКЦЕНТ", &["Акцент"]));
        assert!(matches("discord", &["Показывать статус в Discord"]));
        assert!(matches("DISCORD", &["показывать статус в discord"]));
    }

    #[test]
    fn yo_equals_ye() {
        assert!(matches("елка", &["Ёлка"]));
        assert!(matches("ёлка", &["елка"]));
        assert!(matches("ЕЛКА", &["ёлка"]));
    }

    #[test]
    fn every_word_must_be_found() {
        let parts = ["Масштаб", "Ctrl + = меняет масштаб", "размер zoom"];
        assert!(matches("масштаб zoom", &parts));
        assert!(matches("  zoom   размер ", &parts));
        assert!(!matches("масштаб громкость", &parts));
        // Слова могут быть в разных частях записи.
        assert!(matches("ctrl размер", &parts));
    }

    #[test]
    fn category_title_is_searchable() {
        let found = Category::Discord.title();
        assert!(matches(
            "discord статус",
            &["Показывать статус", "", "", found]
        ));
        assert!(!matches(
            "плагины статус",
            &["Показывать статус", "", "", found]
        ));
    }

    #[test]
    fn cards_take_what_navigation_leaves() {
        // Окно 1280 с меню, окно 960, лента при открытой очереди.
        assert_eq!(cards_width(1040.0), 676.0);
        assert_eq!(cards_width(720.0), 432.0);
        assert_eq!(cards_width(352.0), 312.0);
        // Широкое окно: карточки не растягиваются; без места — не минус.
        assert_eq!(cards_width(2200.0), PAGE_MAX);
        assert_eq!(cards_width(0.0), 0.0);
    }

    #[test]
    fn nothing_found() {
        assert!(!matches("эквалайзер", &["Акцент", "цвет"]));
    }

    #[test]
    fn every_category_has_unique_title() {
        for (index, category) in Category::ALL.into_iter().enumerate() {
            for other in Category::ALL.into_iter().skip(index + 1) {
                assert_ne!(category.title(), other.title());
            }
        }
    }

    #[test]
    fn reset_restores_defaults_but_keeps_sidebar() {
        let current = Prefs {
            sidebar_collapsed: true,
            accent: theme::Accent::Blue,
            theme: theme::Family::Midnight,
            theme_mode: theme::ThemeMode::Light,
            scale: 150,
            visualizer: false,
            timeline_top: true,
            auto_update: true,
            close_to_tray: false,
            tray_icon: false,
            history_sync: false,
            quality: AudioQuality::Low,
            normalize: true,
            offline: crate::offline::Prefs {
                liked: true,
                ..crate::offline::Prefs::default()
            },
            lyrics_lrclib: false,
            lyrics_genius: true,
            genius_ready: false,
            discord: discord::Settings {
                enabled: false,
                ..discord::Settings::default()
            },
            discord_ready: false,
        };
        let reset = reset_prefs(&current, None, None);
        let expected = Prefs {
            sidebar_collapsed: true,
            offline: current.offline,
            discord_ready: !discord::app_id(None, discord::AppName::default()).is_empty(),
            genius_ready: !crate::lyrics::genius::token(None).is_empty(),
            ..Prefs::default()
        };
        assert_eq!(reset, expected);
        // Вид меню не сбрасывается и в обратную сторону.
        let open = Prefs {
            sidebar_collapsed: false,
            ..current
        };
        assert!(!reset_prefs(&open, None, None).sidebar_collapsed);
    }

    #[test]
    fn reset_recomputes_discord_ready_from_config() {
        // Свой Application ID из конфига не теряется при сбросе.
        let current = Prefs::default();
        let with_id = reset_prefs(&current, Some("1234567890"), None);
        assert_eq!(
            with_id.discord_ready,
            !discord::app_id(Some("1234567890"), discord::AppName::default()).is_empty()
        );
    }

    #[test]
    fn reset_recomputes_genius_ready_from_config() {
        let current = Prefs {
            lyrics_genius: true,
            ..Prefs::default()
        };
        let reset = reset_prefs(&current, None, Some("свой-токен"));
        assert!(reset.genius_ready);
        // Переключатель после сброса выключен.
        assert!(!reset.lyrics_genius);
    }

    #[test]
    fn reset_eq_keeps_custom_presets_only() {
        use crate::player::eq::{BANDS, PresetId};
        let mut current = EqState::default();
        current.settings.enabled = true;
        current.settings.auto_preamp = false;
        current.settings.preamp = -30;
        current.settings.gains = [40; BANDS];
        assert!(current.add_custom("Мой", -10, [20; BANDS]).is_ok());
        current.preset = Some(PresetId::Custom("Мой".to_owned()));
        let reset = reset_eq(&current);
        assert_eq!(reset.settings, EqState::default().settings);
        assert_eq!(reset.preset, None);
        assert_eq!(reset.custom, current.custom);
        assert_eq!(reset.custom.len(), 1);
    }

    #[test]
    fn state_clears_query() {
        let mut state = State {
            query: "акцент".to_owned(),
            ..State::default()
        };
        assert!(state.clear_query());
        assert!(state.query.is_empty());
        assert!(!state.clear_query());
    }
}
