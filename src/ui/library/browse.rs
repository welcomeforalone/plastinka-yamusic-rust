//! Виды страниц и разделов каталога: общий виртуальный список, строки
//! треков со ссылками на исполнителя и альбом, сетка карточек, шапки
//! альбома, плейлиста и исполнителя, поиск и коллекция.
//!
//! Прокручиваемая часть любого экрана устроена одинаково ([`Body`]): блок
//! сверху известной высоты и одинаковые строки (треки или ряды карточек).
//! Поэтому высоту всего списка можно посчитать без раскладки, а строятся
//! только видимые строки.

use std::borrow::Cow;

use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    Space, button, center, column, container, mouse_area, rich_text, row, span, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length, Padding, mouse};

use super::copies::Link;
use super::pages::{
    AlbumView, ArtistView, Entry, Load, Page, Paged, PlaylistTab, PlaylistView, ShelfId, Target,
};
use super::{
    App, LIST_BOTTOM, LIST_TOP, Lib, Library, Message, OVERSCAN, PAGE_TOP, ROW, Section,
    TrackMenuMsg, list_header, page_side, state_block,
};
use crate::api::{
    self, AlbumCard, AlbumKind, AllFound, ArtistCard, ArtistRef, Best, MonthTop, PlaylistCard,
    SearchKind, TopArtist, Track, Trend,
};
use crate::texts::{self, plural, sentence};
use crate::ui::FailureKind;
use crate::ui::covers::{Art, Covers, Grade};
use crate::ui::ellipsis::Links;
use crate::ui::gate;
use crate::ui::icons::{Icon, icon};
use crate::ui::queue::ListKey;
use crate::ui::rail;
use crate::ui::theme::{self, Style};
use crate::ui::widgets::{self, CoverArt, Kind, Size};
use crate::ui::{Failure, anim};
use iced::time::Instant;

/// Сетка карточек. У карточки поле вокруг обложки и подписей: под мышью на
/// нём проступает подложка. Список шире страницы на это поле, поэтому обложки
/// стоят вровень с текстом, а всё остальное сдвигает [`inset`].
pub(super) const CARD_PAD: f32 = 10.0;
const GRID_GAP: f32 = 8.0;
const GRID_ROW_GAP: f32 = 8.0;
/// Самая узкая карточка вместе с полями.
const CARD_MIN: f32 = 156.0;
/// На сколько карточка выше своей ширины: отступ 10, название 20 и подпись 18
/// (поля по вертикали такие же, как по горизонтали).
const CARD_TEXT: f32 = 48.0;
const MAX_COLUMNS: usize = 8;
/// Обложка альбома и плейлиста в карточке и в шапке.
const CARD_RADIUS: f32 = 8.0;
const HEADER_RADIUS: f32 = 12.0;
/// Блок сверху над первой строкой: отступ (с `LIST_TOP` выходит `PAGE_TOP`).
pub(super) const TOP_PAD: f32 = PAGE_TOP - LIST_TOP;
/// Кнопка «Назад» вместе с отступами над ней и под ней. Она выше остального
/// на свои поля: значок стоит там же, где на других страницах заголовок.
const BACK_LIFT: f32 = 8.0;
const BACK_ROW: f32 = 40.0;
const BACK_GAP: f32 = 12.0;
const BACK: f32 = TOP_PAD - BACK_LIFT + BACK_ROW + BACK_GAP;
/// Отступ под шапкой.
pub(super) const HEADER_GAP: f32 = 24.0;
/// Заголовок таблицы треков.
pub(super) const LIST_HEADER: f32 = 32.0;
/// Заголовок блока («Популярные треки», «Альбомы»), отступы под ним и над ним.
const SECTION_TITLE: f32 = 32.0;
const TITLE_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 24.0;
/// Популярных треков на странице исполнителя.
const POPULAR: usize = 5;
/// Шапка «Все треки» исполнителя.
const TRACKS_HEADER: f32 = 140.0;
/// Шапка раздела коллекции: заголовок и подпись.
const COLLECTION_HEADER: f32 = 40.0 + 6.0 + 20.0;
/// Полка коллекции: отступ после рядов (с промежутком ряда выходит
/// `SECTION_GAP`), рядов новых релизов.
const SHELF_AFTER: f32 = SECTION_GAP - GRID_ROW_GAP;
const RELEASE_ROWS: usize = 2;
/// Строка «Здесь пока пусто» под заголовком сетки.
const EMPTY_NOTE: f32 = 28.0;
/// Вторая строка подписи под карточкой.
const NOTE_LINE: f32 = 18.0;
/// Строка «Показаны результаты по запросу …».
const SEARCH_NOTE: f32 = 32.0;
/// Строк треков в разделе «Треки» вкладки «Всё».
const ALL_TRACKS: usize = 5;
/// Карточка «Лучший результат»: обложка 72 и отступы по 12.
const BEST_COVER: f32 = 72.0;
const BEST_CARD: f32 = BEST_COVER + 24.0;
/// Поле поиска по каталогу: высота и наибольшая ширина.
const SEARCH_FIELD: f32 = 44.0;
const SEARCH_FIELD_WIDTH: f32 = 560.0;
/// Через сколько показывать скелетон страницы.
const SKELETON_AFTER: f32 = 0.3;

/// Полка раздела коллекции: заголовок и несколько рядов карточек в блоке
/// сверху. `link` — «Весь топ», «Показать все» или «Свернуть».
pub(super) struct Shelf<'a> {
    title: &'static str,
    rows: usize,
    items: ShelfItems<'a>,
    link: Option<(&'static str, App)>,
}

impl Shelf<'_> {
    /// Прибавка к высоте ряда: у «Собираем для вас» описание в две строки.
    fn extra(&self) -> f32 {
        match self.items {
            ShelfItems::Playlists(_) => NOTE_LINE,
            _ => 0.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ShelfItems<'a> {
    Top(&'a [TopArtist]),
    Artists(&'a [ArtistCard]),
    Albums(&'a [AlbumCard]),
    Playlists(&'a [PlaylistCard]),
}

impl ShelfItems<'_> {
    fn len(self) -> usize {
        match self {
            Self::Top(items) => items.len(),
            Self::Artists(items) => items.len(),
            Self::Albums(items) => items.len(),
            Self::Playlists(items) => items.len(),
        }
    }
}

/// Высота полки из `rows` рядов высотой `row`.
fn shelf_height(rows: usize, row: f32) -> f32 {
    SECTION_TITLE + TITLE_GAP + span_of(rows, row) + SHELF_AFTER
}

/// Прокручиваемая часть экрана: блок сверху высотой `top` и `rows` строк
/// высотой `row`.
#[derive(Debug, Clone, Copy)]
pub struct Body {
    pub top: f32,
    pub rows: usize,
    pub row: f32,
}

impl Body {
    const EMPTY: Self = Self {
        top: 0.0,
        rows: 0,
        row: ROW,
    };

    pub fn content(&self) -> f32 {
        LIST_TOP + self.top + span_of(self.rows, self.row) + LIST_BOTTOM
    }
}

/// Высота `count` строк. Строк меньше 2^24, поэтому точность не теряется.
fn span_of(count: usize, row: f32) -> f32 {
    count as f32 * row
}

/// Сколько целых строк высотой `row` помещается в `px`. Отрицательное и не
/// число — ноль.
fn rows_at(px: f32, row: f32) -> usize {
    let rows = px / row;
    if rows.is_finite() && rows > 0.0 {
        // Значение неотрицательное и не больше высоты списка: потерь нет.
        rows as usize
    } else {
        0
    }
}

/// Размеры шапки раздела, альбома, плейлиста и исполнителя: слева плитка или
/// обложка, справа подпись, крупный заголовок, сведения и кнопки. В низком
/// окне и рядом с открытой очередью шапка меньше, чтобы не съедать список.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Head {
    pub(super) cover: f32,
    pub(super) height: f32,
    gap: f32,
    title: Style,
    /// Отступы под заголовком и над кнопками.
    under_title: f32,
    over_actions: f32,
    /// Место под текст справа от обложки.
    room: f32,
}

impl Head {
    /// Ниже этой высоты страницы обложка мельче.
    const LOW: f32 = 520.0;
    /// Уже этого места кнопкам с подписями тесно: подпись только у «Слушать».
    const ACTIONS: f32 = 430.0;

    /// Шапка на странице `width` × `height`. `byline` — между заголовком и
    /// сведениями есть строка с автором.
    fn at(width: f32, height: f32, byline: bool) -> Self {
        let (cover, gap, title) = if width <= super::NARROW_PAGE {
            (96.0, 16.0, Style::Title)
        } else if width <= super::MIDDLE_PAGE {
            (128.0, 20.0, Style::Display)
        } else if height <= Self::LOW {
            (132.0, 28.0, Style::Display)
        } else if width <= 700.0 {
            (148.0, 24.0, Style::Display)
        } else {
            (184.0, 28.0, Style::Hero)
        };
        let (under_title, over_actions) = match title {
            Style::Hero => (6.0, 16.0),
            Style::Display => (4.0, 12.0),
            _ => (4.0, 10.0),
        };
        // Подпись 18 и 4 под ней, заголовок, автор 20 и 2, сведения 20 и
        // кнопки 40.
        let (_, line, _) = title.metrics();
        let byline = if byline { 22.0 } else { 0.0 };
        let text = 22.0 + line + under_title + byline + 20.0 + over_actions + 40.0;
        Self {
            cover,
            height: text.max(cover),
            gap,
            title,
            under_title,
            over_actions,
            room: (width - 2.0 * page_side(width) - cover - gap).max(0.0),
        }
    }

    /// Кнопки рядом со «Слушать» — только значками.
    pub(super) fn short(self) -> bool {
        self.room < Self::ACTIONS
    }

    /// Стиль заголовка: самый крупный обрезал бы длинное название посередине,
    /// поэтому такое набираем мельче. Ширину оцениваем по числу букв.
    fn title_style(self, title: &str) -> Style {
        let (size, ..) = self.title.metrics();
        let long = title.chars().count() as f32 * size * 0.6 > self.room;
        match self.title {
            Style::Hero if long => Style::Display,
            style => style,
        }
    }
}

/// Сдвигает содержимое списка на поле карточки (см. [`CARD_PAD`]).
pub(super) fn inset<'a>(content: impl Into<Element<'a, App>>) -> iced::widget::Container<'a, App> {
    container(content).padding([0.0, CARD_PAD])
}

/// Колонки сетки и сторона карточки (вместе с полями) при ширине раздела
/// `width`.
fn grid(width: f32) -> (usize, f32) {
    let inner = (width - 2.0 * (page_side(width) - CARD_PAD)).max(CARD_MIN);
    let fit = rows_at(inner + GRID_GAP, CARD_MIN + GRID_GAP).clamp(2, MAX_COLUMNS);
    let side = (inner - GRID_GAP * (fit as f32 - 1.0)) / fit as f32;
    (fit, side.max(1.0))
}

fn grid_rows(items: usize, columns: usize) -> usize {
    items.div_ceil(columns.max(1))
}

/// Высота блока над сеткой страницы «Топ месяца»: «Назад», шапка, строки
/// треков с заголовком раздела и заголовок раздела исполнителей. Пустая
/// страница — строка об этом.
fn top_page_top(top: Option<&MonthTop>) -> f32 {
    let mut height = BACK + COLLECTION_HEADER + HEADER_GAP;
    if let Some(top) = top {
        let tracks = top.tracks.len();
        if tracks > 0 {
            height += SECTION_TITLE + TITLE_GAP + span_of(tracks, ROW);
        }
        if !top.artists.is_empty() {
            if tracks > 0 {
                height += SECTION_GAP;
            }
            height += SECTION_TITLE + TITLE_GAP;
        }
        if tracks == 0 && top.artists.is_empty() {
            height += EMPTY_NOTE;
        }
    }
    height
}

/// Высота блока над альбомами исполнителя.
fn artist_top(head: Head, artist: Option<&ArtistView>) -> f32 {
    let mut top = BACK + head.height;
    if let Some(artist) = artist {
        let popular = artist.popular.len().min(POPULAR);
        if popular > 0 {
            top += SECTION_GAP + SECTION_TITLE + TITLE_GAP + span_of(popular, ROW);
        }
        if !artist.albums.is_empty() {
            top += SECTION_GAP + SECTION_TITLE + TITLE_GAP;
        }
    }
    top
}

/// Сколько показать в «Всё»: строки треков и карточки одного ряда сетки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AllCounts {
    best: bool,
    tracks: usize,
    albums: usize,
    artists: usize,
    playlists: usize,
}

/// Что из ответа `all` помещается на экран: до [`ALL_TRACKS`] строк треков и
/// один ряд (`columns` карточек) альбомов, исполнителей и плейлистов.
fn all_counts(all: &AllFound, columns: usize) -> AllCounts {
    AllCounts {
        best: all.best.is_some(),
        tracks: all.tracks.len().min(ALL_TRACKS),
        albums: all.albums.len().min(columns),
        artists: all.artists.len().min(columns),
        playlists: all.playlists.len().min(columns),
    }
}

/// Высота блока «Всё» над списком: подпись об исправлении, лучший результат
/// и разделы с промежутками между ними. `card_row` — высота ряда карточек.
fn all_top(counts: AllCounts, note: bool, card_row: f32) -> f32 {
    let mut blocks = Vec::new();
    if counts.best {
        blocks.push(SECTION_TITLE + TITLE_GAP + BEST_CARD);
    }
    if counts.tracks > 0 {
        blocks.push(SECTION_TITLE + TITLE_GAP + span_of(counts.tracks, ROW));
    }
    for shown in [counts.albums, counts.artists, counts.playlists] {
        if shown > 0 {
            blocks.push(SECTION_TITLE + TITLE_GAP + card_row);
        }
    }
    let gaps = blocks.len().saturating_sub(1);
    let note = if note { SEARCH_NOTE } else { 0.0 };
    note + blocks.iter().sum::<f32>() + span_of(gaps, SECTION_GAP)
}

const TRACKS_TOP: f32 = BACK + TRACKS_HEADER + HEADER_GAP + LIST_HEADER;
const COLLECTION_TOP: f32 = TOP_PAD + COLLECTION_HEADER + HEADER_GAP;

/// Строк в списке с догрузкой: треки и, пока есть что грузить, строка
/// «Загружаем ещё».
fn paged_rows<T>(paged: &Paged<T>) -> usize {
    let tail = paged.fetching || paged.error.is_some() || paged.more();
    paged.items.len() + usize::from(tail)
}

impl Library {
    // ---------------------------------------------------------- размеры

    pub(super) fn grid_columns(&self) -> usize {
        grid(self.panel_width).0
    }

    /// Размеры шапки для нынешнего места под страницу (см. [`Head::at`]).
    pub(super) fn head(&self, byline: bool) -> Head {
        let height = self.viewport - gate::TITLE_BAR_HEIGHT - super::PLAYER_HEIGHT;
        Head::at(self.panel_width, height, byline)
    }

    /// Высота блока над строками альбома и плейлиста.
    fn detail_top(&self) -> f32 {
        BACK + self.head(true).height + HEADER_GAP + LIST_HEADER
    }

    fn grid_body(&self, top: f32, items: usize) -> Body {
        let (columns, side) = grid(self.panel_width);
        Body {
            top,
            rows: grid_rows(items, columns),
            row: side + CARD_TEXT + GRID_ROW_GAP,
        }
    }

    /// Высота блока вкладки «Всё»: пока ответа нет, только подпись.
    fn search_all_top(&self) -> f32 {
        let (columns, side) = grid(self.panel_width);
        match self.search.all.as_ref().and_then(Load::ready) {
            Some(all) => all_top(
                all_counts(all, columns),
                self.search.corrected.is_some(),
                side + CARD_TEXT,
            ),
            None => 0.0,
        }
    }

    /// Прокручиваемая часть экрана, который сейчас открыт.
    pub(super) fn body(&self) -> Body {
        if let Some(entry) = self.stack.last() {
            return match &entry.page {
                Page::Album { load, .. } => Body {
                    top: self.detail_top(),
                    rows: load.ready().map_or(0, |album| album.tracks.len()),
                    row: ROW,
                },
                Page::Playlist { load, .. } => Body {
                    top: self.detail_top(),
                    rows: load.ready().map_or(0, |playlist| playlist.tracks.len()),
                    row: ROW,
                },
                Page::Artist { load, .. } => {
                    let artist = load.ready();
                    self.grid_body(
                        artist_top(self.head(false), artist),
                        artist.map_or(0, |artist| artist.albums.len()),
                    )
                }
                Page::ArtistTracks { load, .. } => Body {
                    top: TRACKS_TOP,
                    rows: load.ready().map_or(0, paged_rows),
                    row: ROW,
                },
                Page::TopArtists { load } => {
                    let top = load.ready();
                    self.grid_body(top_page_top(top), top.map_or(0, |top| top.artists.len()))
                }
            };
        }
        match self.section {
            Section::Liked => Body {
                top: self.liked_top(),
                rows: self.shown_count(),
                row: ROW,
            },
            Section::Downloaded => Body {
                top: self.downloaded_top(),
                rows: self.downloaded_count(),
                row: ROW,
            },
            Section::Search if self.net_off => Body {
                top: self.local_search_top(),
                rows: self.down.found.len(),
                row: ROW,
            },
            Section::Search => {
                let note = if self.search.corrected.is_some() {
                    SEARCH_NOTE
                } else {
                    0.0
                };
                match self.search.tab {
                    SearchKind::All => Body {
                        top: self.search_all_top(),
                        rows: 0,
                        row: ROW,
                    },
                    SearchKind::Tracks => Body {
                        top: note + LIST_HEADER,
                        rows: ready_paged(self.search.tracks.as_ref()).map_or(0, paged_rows),
                        row: ROW,
                    },
                    SearchKind::Albums => self.grid_body(
                        note,
                        ready_paged(self.search.albums.as_ref()).map_or(0, paged_rows),
                    ),
                    SearchKind::Artists => self.grid_body(
                        note,
                        ready_paged(self.search.artists.as_ref()).map_or(0, paged_rows),
                    ),
                    SearchKind::Playlists => self.grid_body(
                        note,
                        ready_paged(self.search.playlists.as_ref()).map_or(0, paged_rows),
                    ),
                }
            }
            Section::Playlists | Section::Albums | Section::Artists => {
                self.grid_body(self.collection_top(), self.collection_len())
            }
            Section::History => self.history_body(),
            _ => Body::EMPTY,
        }
    }

    /// Высота видимой части списка.
    fn list_view_height(&self) -> f32 {
        self.list_height.unwrap_or(self.viewport)
    }

    /// Диапазон строк, которые надо построить.
    pub(super) fn visible_range(&self) -> (usize, usize) {
        let body = self.body();
        let from = self.scroll_y - LIST_TOP - body.top;
        let first = rows_at(from, body.row).saturating_sub(OVERSCAN);
        let last = (rows_at(from + self.viewport, body.row) + 1 + OVERSCAN).min(body.rows);
        (first.min(last), last)
    }

    /// До какой строки список виден сейчас (без запаса).
    pub(super) fn last_visible_row(&self) -> usize {
        let body = self.body();
        let from = self.scroll_y - LIST_TOP - body.top;
        rows_at(from + self.list_view_height(), body.row) + 1
    }

    /// Дальше этого список не прокрутить. Пока `scrollable` не сообщил свою
    /// высоту, берём половину окна: цель поправится при первом сообщении.
    pub(super) fn max_scroll(&self) -> f32 {
        let height = self.list_height.unwrap_or(self.viewport * 0.5);
        (self.list_content() - height).max(0.0)
    }

    /// Что-то на экране загружается: нужны кадры для скелетона и спиннера.
    pub(super) fn loading_on_screen(&self) -> bool {
        if let Some(entry) = self.stack.last() {
            return match &entry.page {
                Page::Album { load, .. } => load.is_loading(),
                Page::Playlist { load, .. } => load.is_loading(),
                Page::Artist { load, .. } => load.is_loading(),
                Page::ArtistTracks { load, .. } => {
                    load.is_loading() || load.ready().is_some_and(|paged| paged.fetching)
                }
                Page::TopArtists { load } => load.is_loading(),
            };
        }
        let fetching = |paged: Option<&Paged<_>>| paged.is_some_and(|paged| paged.fetching);
        match self.section {
            Section::Search => {
                self.search.loading()
                    || match self.search.tab {
                        SearchKind::All => false,
                        SearchKind::Tracks => fetching(ready_paged(self.search.tracks.as_ref())),
                        SearchKind::Albums => {
                            ready_paged(self.search.albums.as_ref()).is_some_and(|p| p.fetching)
                        }
                        SearchKind::Artists => {
                            ready_paged(self.search.artists.as_ref()).is_some_and(|p| p.fetching)
                        }
                        SearchKind::Playlists => {
                            ready_paged(self.search.playlists.as_ref()).is_some_and(|p| p.fetching)
                        }
                    }
            }
            Section::Playlists => loading(self.collections.playlists.as_ref()),
            Section::Albums => loading(self.collections.albums.as_ref()),
            Section::Artists => loading(self.collections.artists.as_ref()),
            _ => false,
        }
    }

    /// Какой экран на виду: раздел и номер открытой страницы. Сменился —
    /// экран проявляется.
    pub fn view_key(&self) -> (Section, u64) {
        (
            self.section,
            self.stack.last().map_or(0, |entry| entry.serial),
        )
    }

    /// Обложки, которые сейчас на экране: видимые строки, карточки, шапка и
    /// трек в плеере.
    pub fn visible_covers(&self) -> Vec<(Grade, &str)> {
        let (first, last) = self.visible_range();
        let mut uris: Vec<(Grade, &str)> = self
            .current_shown()
            .and_then(|track| track.cover_uri.as_deref())
            .map(|uri| (Grade::Medium, uri))
            .into_iter()
            .collect();
        // Диалоги меню трека.
        uris.extend(self.menu_covers());
        // Вкладка «История».
        if self.section == Section::History && self.stack.is_empty() {
            uris.extend(
                self.history_covers()
                    .into_iter()
                    .map(|uri| (Grade::Small, uri)),
            );
        }
        // Строки панели «Очередь».
        uris.extend(
            self.queue_covers()
                .into_iter()
                .map(|uri| (Grade::Small, uri)),
        );
        let columns = self.grid_columns();
        let cards = |range: std::ops::Range<usize>| (range.start * columns)..(range.end * columns);
        if let Some(entry) = self.stack.last() {
            match &entry.page {
                Page::Album { load, .. } => {
                    if let Some(album) = load.ready() {
                        uris.extend(medium(self.album_cover(&album.card)));
                        uris.extend(self.small(&album.tracks, first..last));
                    }
                }
                Page::Playlist { load, .. } => {
                    if let Some(playlist) = load.ready() {
                        uris.extend(medium(playlist.card.cover_uri.as_deref()));
                        uris.extend(self.small(&playlist.tracks, first..last));
                    }
                }
                Page::Artist { load, .. } => {
                    if let Some(artist) = load.ready() {
                        uris.extend(medium(artist.card.cover_uri.as_deref()));
                        uris.extend(self.small(&artist.popular, 0..POPULAR));
                        uris.extend(cards(first..last).filter_map(|index| {
                            artist
                                .albums
                                .get(index)
                                .and_then(|album| medium(self.album_cover(album)))
                        }));
                    }
                }
                Page::ArtistTracks { load, .. } => {
                    if let Some(paged) = load.ready() {
                        uris.extend(self.small(&paged.items, first..last));
                    }
                }
                Page::TopArtists { load } => {
                    if let Some(top) = load.ready() {
                        uris.extend(self.small(&top.tracks, 0..top.tracks.len()));
                        uris.extend(cards(first..last).filter_map(|index| {
                            top.artists
                                .get(index)
                                .and_then(|artist| medium(artist.card.cover_uri.as_deref()))
                        }));
                    }
                }
            }
            return uris;
        }
        match self.section {
            Section::Liked => {
                let tracks = self.tracks();
                uris.extend(
                    (first..last)
                        .filter_map(|row| self.shown_at(row))
                        .filter_map(|index| tracks.get(index))
                        .filter_map(|track| self.art_track(track).cover_uri.as_deref())
                        .map(|uri| (Grade::Small, uri)),
                );
            }
            Section::Downloaded => {
                let tracks = self.off.downloaded();
                uris.extend(
                    (first..last)
                        .filter_map(|row| self.downloaded_at(row))
                        .filter_map(|index| tracks.get(index))
                        .filter_map(|track| self.art_track(track).cover_uri.as_deref())
                        .map(|uri| (Grade::Small, uri)),
                );
            }
            Section::Search => match self.search.tab {
                SearchKind::All => {
                    if let Some(all) = self.search.all.as_ref().and_then(Load::ready) {
                        let counts = all_counts(all, columns);
                        uris.extend(match &all.best {
                            Some(Best::Track(track)) => {
                                medium(self.art_track(track).cover_uri.as_deref())
                            }
                            Some(Best::Album(card)) => medium(self.album_cover(card)),
                            Some(Best::Artist(card)) => medium(card.cover_uri.as_deref()),
                            Some(Best::Playlist(card)) => medium(card.cover_uri.as_deref()),
                            None => None,
                        });
                        uris.extend(self.small(&all.tracks, 0..counts.tracks));
                        uris.extend(
                            all.albums
                                .iter()
                                .take(counts.albums)
                                .filter_map(|card| medium(self.album_cover(card))),
                        );
                        uris.extend(
                            all.artists
                                .iter()
                                .take(counts.artists)
                                .filter_map(|card| medium(card.cover_uri.as_deref())),
                        );
                        uris.extend(
                            all.playlists
                                .iter()
                                .take(counts.playlists)
                                .filter_map(|card| medium(card.cover_uri.as_deref())),
                        );
                    }
                }
                SearchKind::Tracks => {
                    if let Some(paged) = ready_paged(self.search.tracks.as_ref()) {
                        uris.extend(self.small(&paged.items, first..last));
                    }
                }
                SearchKind::Albums => {
                    if let Some(paged) = ready_paged(self.search.albums.as_ref()) {
                        uris.extend(cards(first..last).filter_map(|index| {
                            paged
                                .items
                                .get(index)
                                .and_then(|card| medium(self.album_cover(card)))
                        }));
                    }
                }
                SearchKind::Artists => {
                    if let Some(paged) = ready_paged(self.search.artists.as_ref()) {
                        uris.extend(cards(first..last).filter_map(|index| {
                            paged
                                .items
                                .get(index)
                                .and_then(|card| medium(card.cover_uri.as_deref()))
                        }));
                    }
                }
                SearchKind::Playlists => {
                    if let Some(paged) = ready_paged(self.search.playlists.as_ref()) {
                        uris.extend(cards(first..last).filter_map(|index| {
                            paged
                                .items
                                .get(index)
                                .and_then(|card| medium(card.cover_uri.as_deref()))
                        }));
                    }
                }
            },
            Section::Playlists | Section::Albums | Section::Artists => {
                uris.extend(self.shelf_covers());
                let first_card = first.saturating_mul(columns);
                let shown = (last - first).saturating_mul(columns);
                match self.section {
                    Section::Artists => {
                        if let Some(all) = ready_arc(self.collections.artists.as_ref()) {
                            uris.extend(
                                all.liked
                                    .iter()
                                    .skip(first_card)
                                    .take(shown)
                                    .filter_map(|card| medium(card.cover_uri.as_deref())),
                            );
                        }
                    }
                    Section::Albums => {
                        if let Some(all) = ready_arc(self.collections.albums.as_ref()) {
                            uris.extend(
                                all.liked
                                    .iter()
                                    .skip(first_card)
                                    .take(shown)
                                    .filter_map(|card| medium(self.album_cover(card))),
                            );
                        }
                    }
                    _ => {
                        let items = self.collections.playlist_list().unwrap_or_default();
                        uris.extend(
                            items
                                .iter()
                                .skip(first_card)
                                .take(shown)
                                .filter_map(|card| medium(card.cover_uri.as_deref())),
                        );
                    }
                }
            }
            _ => {}
        }
        uris
    }

    /// Маленькие обложки строк `range` списка `tracks`, как их показывают.
    fn small<'a>(
        &'a self,
        tracks: &'a [Track],
        range: std::ops::Range<usize>,
    ) -> Vec<(Grade, &'a str)> {
        range
            .filter_map(|index| tracks.get(index))
            .filter_map(|track| self.art_track(track).cover_uri.as_deref())
            .map(|uri| (Grade::Small, uri))
            .collect()
    }

    /// Треки в видимых строках и в плеере.
    pub(super) fn visible_tracks(&self) -> Vec<&Track> {
        let (first, last) = self.visible_range();
        let rows = last.saturating_sub(first);
        let mut out: Vec<&Track> = self.current().into_iter().collect();
        if let Some(entry) = self.stack.last() {
            match &entry.page {
                Page::Album { load, .. } => {
                    if let Some(album) = load.ready() {
                        out.extend(album.tracks.iter().skip(first).take(rows));
                    }
                }
                Page::Playlist { load, .. } => {
                    if let Some(playlist) = load.ready() {
                        out.extend(playlist.tracks.iter().skip(first).take(rows));
                    }
                }
                Page::Artist { load, .. } => {
                    if let Some(artist) = load.ready() {
                        out.extend(artist.popular.iter().take(POPULAR));
                    }
                }
                Page::ArtistTracks { load, .. } => {
                    if let Some(paged) = load.ready() {
                        out.extend(paged.items.iter().skip(first).take(rows));
                    }
                }
                Page::TopArtists { load } => {
                    if let Some(top) = load.ready() {
                        out.extend(top.tracks.iter());
                    }
                }
            }
            return out;
        }
        match self.section {
            Section::Search if self.net_off => {
                out.extend(self.down.found.iter().skip(first).take(rows));
            }
            Section::Liked => {
                let tracks = self.tracks();
                out.extend(
                    (first..last)
                        .filter_map(|row| self.shown_at(row))
                        .filter_map(|index| tracks.get(index)),
                );
            }
            Section::Downloaded => {
                let tracks = self.off.downloaded();
                out.extend(
                    (first..last)
                        .filter_map(|row| self.downloaded_at(row))
                        .filter_map(|index| tracks.get(index)),
                );
            }
            Section::Search if self.search.tab == SearchKind::Tracks => {
                if let Some(paged) = ready_paged(self.search.tracks.as_ref()) {
                    out.extend(paged.items.iter().skip(first).take(rows));
                }
            }
            Section::Search if self.search.tab == SearchKind::All => {
                if let Some(all) = self.search.all.as_ref().and_then(Load::ready) {
                    if let Some(Best::Track(track)) = &all.best {
                        out.push(track);
                    }
                    out.extend(all.tracks.iter().take(ALL_TRACKS));
                }
            }
            _ => {}
        }
        out
    }

    // ---------------------------------------------------------- общий список

    /// Прокручиваемый список: блок `top` сверху и видимые строки `row(i)`,
    /// выше и ниже — пустое место нужной высоты. Колесо прокручивает плавно,
    /// полоса прокрутки своя.
    pub(super) fn scroller<'a>(
        &'a self,
        body: Body,
        top: Option<Element<'a, App>>,
        row: impl Fn(usize) -> Option<Element<'a, App>>,
    ) -> Element<'a, App> {
        let (first, last) = self.visible_range();
        let mut list = column![Space::new().height(LIST_TOP)];
        if let Some(top) = top {
            list = list.push(container(top).height(body.top).clip(true));
        }
        list = list.push(Space::new().height(span_of(first, body.row)));
        for index in first..last {
            if let Some(element) = row(index) {
                list = list.push(container(element).height(body.row));
            }
        }
        list = list.push(
            Space::new().height(span_of(body.rows.saturating_sub(last), body.row) + LIST_BOTTOM),
        );
        super::scrolling(self, list.into(), body.content())
    }

    // ---------------------------------------------------------- строки

    /// Строка трека `index` списка `key`, с номером `number`.
    pub(super) fn track_row<'a>(
        &'a self,
        key: &ListKey,
        index: usize,
        number: usize,
        track: &'a Track,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let current = self.is_current(key, index, track);
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|(selected, at)| selected == key && *at == index);
        let liked = self.liked.contains(&track.id);
        // Играющий из памяти трек без сети остаётся управляемым.
        let playable = self.track_playable(track) || (self.net_off && current);
        let no_net = self.net_off && !playable;
        let downloaded = self.is_offline(track);
        let link = self.link(track);
        let art = self.art_track(track);
        let ai = self.ai_track(track);
        let replaced = self.replaced(track);
        let menu_open = self.menu_on_row(key, index);
        let shown = self.shown(track);
        let layout = super::TrackLayout::for_width(self.panel_width);
        let make = |hovered: bool| -> Element<'a, App> {
            container(track_cells(
                key,
                index,
                number,
                shown,
                track,
                covers,
                Flags {
                    width: self.panel_width,
                    art,
                    current,
                    playing: self.player.playing,
                    buffering: self.player.buffering,
                    hovered,
                    liked,
                    playable,
                    link,
                    ai,
                    replaced,
                    menu_open,
                    downloaded,
                    no_net,
                },
            ))
            .height(ROW)
            .padding(layout.padding())
            .center_y(ROW)
            .into()
        };
        let mut content = anim::swap(make(false), make(true));
        if current {
            // Дорожка: сколько этой песни уже сыграно.
            let line = container(rail::thin(self.played()))
                .height(ROW)
                .align_y(Alignment::End)
                .padding(Padding {
                    top: 0.0,
                    right: layout.padding().right,
                    bottom: 2.0,
                    left: layout.text_left(),
                });
            content = iced::widget::stack![content, line].into();
        }
        // Фон строки проявляется плавно; играющая и выбранная подсвечены
        // всегда, а выбранную отличает обводка.
        let idle = if selected || current {
            theme::surface_2()
        } else {
            theme::clear(theme::surface_2())
        };
        let mut area = mouse_area(
            anim::hover_fill(content, idle, theme::surface_2(), super::NAV_RADIUS)
                .pressed(theme::surface_3())
                .outline(selected.then(theme::surface_4)),
        )
        .on_press(Lib(Message::Select(key.clone(), index)));
        // Без сети нескачанное не включается.
        if !no_net {
            area = area.on_double_click(Lib(Message::PlayFrom(key.clone(), index)));
        }
        area.on_right_press(Lib(Message::TrackMenu(TrackMenuMsg::Open(
            key.clone(),
            index,
        ))))
        .into()
    }

    /// Строка в конце списка с догрузкой: спиннер или ошибка с кнопкой.
    fn tail_row<'a>(&self, error: Option<&'a str>, retry: Message, turn: f32) -> Element<'a, App> {
        let content: Element<'a, App> = match error {
            _ if self.net_off => theme::line(
                "Нет сети: дальше список загрузится после подключения",
                Style::Secondary,
                theme::text_secondary(),
            )
            .into(),
            Some(error) => row![
                icon(Icon::Error, 18.0, theme::error()),
                theme::line(
                    sentence(&format!("Не удалось догрузить: {error}")),
                    Style::Secondary,
                    theme::text_secondary()
                ),
                widgets::action(
                    Kind::Secondary,
                    Some(Icon::Retry),
                    "Повторить",
                    Some(Lib(retry))
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            None => widgets::waiting("Загружаем ещё…".to_owned(), turn),
        };
        container(content)
            .center_x(Length::Fill)
            .center_y(ROW)
            .into()
    }

    // ---------------------------------------------------------- страницы

    /// Страница из стопки.
    pub(super) fn page_view<'a>(
        &'a self,
        entry: &'a Entry,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
    ) -> Element<'a, App> {
        // Без сети незагруженную страницу не ждём и не повторяем.
        if self.net_off
            && entry.serial == self.stack.last().map_or(0, |top| top.serial)
            && self.page_unready()
            && !matches!(&entry.page, Page::ArtistTracks { load, .. } if load.ready().is_some())
        {
            return column![
                self.back_alone(),
                self.nonet_block("Эта страница откроется, когда вернётся интернет."),
            ]
            .into();
        }
        match &entry.page {
            Page::Album { load, .. } => match load {
                Load::Ready(album) => self.album_page(entry.serial, album, covers),
                Load::Loading(since) => self.loading_page(*since, now, turn),
                Load::Failed(failure) => self.failed_page("Не удалось открыть альбом", failure),
            },
            Page::Playlist { load, .. } => match load {
                Load::Ready(playlist) => self.playlist_page(entry.serial, playlist, covers),
                Load::Loading(since) => self.loading_page(*since, now, turn),
                Load::Failed(failure) => self.failed_page("Не удалось открыть плейлист", failure),
            },
            Page::Artist { load, .. } => match load {
                Load::Ready(artist) => self.artist_page(entry.serial, artist, covers),
                Load::Loading(since) => self.loading_page(*since, now, turn),
                Load::Failed(failure) => {
                    self.failed_page("Не удалось открыть исполнителя", failure)
                }
            },
            Page::ArtistTracks { id, name, load } => match load {
                Load::Ready(paged) => {
                    self.artist_tracks_page(entry.serial, id, name, paged, covers, turn)
                }
                Load::Loading(since) => self.loading_page(*since, now, turn),
                Load::Failed(failure) => self.failed_page("Не удалось загрузить треки", failure),
            },
            Page::TopArtists { load } => match load {
                Load::Ready(top) => self.top_page(entry.serial, top, covers),
                Load::Loading(since) => self.loading_page(*since, now, turn),
                Load::Failed(failure) => self.failed_page("Не удалось собрать топ", failure),
            },
        }
    }

    /// Топ месяца: треки (играют списком), ниже — сетка исполнителей.
    fn top_page<'a>(
        &'a self,
        serial: u64,
        top: &'a MonthTop,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let key = ListKey::TopTracks(serial);
        let header = column![
            theme::line("Топ месяца", Style::Display, theme::text_primary()),
            theme::line(
                "Исполнители и треки, которые вы слушали больше всего за месяц",
                Style::Body,
                theme::text_secondary(),
            ),
        ]
        .spacing(6);
        let mut head = column![
            back_row(),
            inset(header).height(COLLECTION_HEADER),
            Space::new().height(HEADER_GAP),
        ];
        let tracks = top.tracks.len();
        if tracks > 0 {
            head = head
                .push(inset(section_title("Треки месяца", None)))
                .push(Space::new().height(TITLE_GAP));
            for (index, track) in top.tracks.iter().enumerate() {
                head = head.push(inset(self.track_row(&key, index, index + 1, track, covers)));
            }
        }
        if !top.artists.is_empty() {
            if tracks > 0 {
                head = head.push(Space::new().height(SECTION_GAP));
            }
            head = head
                .push(inset(section_title("Исполнители", None)))
                .push(Space::new().height(TITLE_GAP));
        }
        if tracks == 0 && top.artists.is_empty() {
            head = head.push(
                inset(theme::line(
                    "Послушайте музыку — здесь появится ваш топ за месяц.",
                    Style::Body,
                    theme::text_secondary(),
                ))
                .height(EMPTY_NOTE),
            );
        }
        let (columns, side) = grid(self.panel_width);
        self.scroller(self.body(), Some(head.into()), move |index| {
            Some(cards_row(index, columns, side, &top.artists, |artist| {
                top_artist_card(covers, artist, side)
            }))
        })
    }

    fn album_page<'a>(
        &'a self,
        serial: u64,
        album: &'a AlbumView,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let key = ListKey::Album(serial);
        let card = &album.card;
        let mut caption = card.kind.title().to_owned();
        if let Some(year) = card.year {
            caption.push_str(&format!(" · {year}"));
        }
        let head = self.head(true);
        let playable = self.any_playable(&album.tracks);
        let header = detail_header(
            head,
            header_cover(covers, self.album_cover(card), &card.id, false, head.cover),
            caption,
            self.album_title(card),
            Some(artist_links(
                self.album_artists(card),
                Style::BodyStrong,
                theme::text_primary(),
            )),
            list_stats(&album.tracks),
            self.list_actions(&key, playable, true),
        );
        self.track_page(key, header, &album.tracks, covers, "В альбоме нет треков")
    }

    fn playlist_page<'a>(
        &'a self,
        serial: u64,
        playlist: &'a PlaylistView,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let key = ListKey::Playlist(serial);
        let card = &playlist.card;
        let byline: Element<'a, App> = theme::line(
            card.owner_name.clone().unwrap_or_default(),
            Style::BodyStrong,
            theme::text_primary(),
        )
        .into();
        let mut stats = list_stats(&playlist.tracks);
        if let Some(description) = &playlist.description {
            stats = format!("{stats} · {description}");
        }
        let head = self.head(true);
        let playable = self.any_playable(&playlist.tracks);
        let header = detail_header(
            head,
            header_cover(
                covers,
                card.cover_uri.as_deref(),
                &format!("{}:{}", card.owner, card.kind),
                false,
                head.cover,
            ),
            "Плейлист".to_owned(),
            card.title.clone(),
            Some(byline),
            stats,
            self.list_actions(&key, playable, true),
        );
        self.track_page(
            key,
            header,
            &playlist.tracks,
            covers,
            "В плейлисте нет треков",
        )
    }

    /// Страница со списком треков: шапка и строки под ней.
    fn track_page<'a>(
        &'a self,
        key: ListKey,
        header: Element<'a, App>,
        tracks: &'a [Track],
        covers: &'a Covers,
        empty: &'a str,
    ) -> Element<'a, App> {
        let top = column![
            back_row(),
            inset(header),
            Space::new().height(HEADER_GAP),
            inset(list_header(self.panel_width)),
        ];
        if tracks.is_empty() {
            return column![
                Space::new().height(LIST_TOP),
                container(top).padding([0.0, page_side(self.panel_width) - CARD_PAD]),
                state_block(
                    widgets::badge(Icon::Empty, theme::text_secondary(), theme::surface_2()),
                    empty,
                    "Здесь появятся треки, когда их добавят.".to_owned(),
                    Space::new().into(),
                ),
            ]
            .into();
        }
        self.scroller(self.body(), Some(top.into()), move |index| {
            let track = tracks.get(index)?;
            Some(inset(self.track_row(&key, index, index + 1, track, covers)).into())
        })
    }

    fn artist_page<'a>(
        &'a self,
        serial: u64,
        artist: &'a ArtistView,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let key = ListKey::ArtistPopular(serial);
        let card = &artist.card;
        let mut stats = Vec::new();
        if let Some(tracks) = card.tracks {
            stats.push(format!("{tracks} {}", texts::tracks_word(count(tracks))));
        }
        if let Some(albums) = card.albums {
            stats.push(format!(
                "{albums} {}",
                plural(count(albums), ["альбом", "альбома", "альбомов"])
            ));
        }
        if let Some(listeners) = artist.listeners {
            stats.push(format!(
                "{} {} в месяц",
                api::compact_number(listeners),
                if listeners < 10_000 {
                    plural(
                        usize::try_from(listeners).unwrap_or(usize::MAX),
                        ["слушатель", "слушателя", "слушателей"],
                    )
                } else {
                    "слушателей"
                }
            ));
        }
        // Slopless: ИИ-исполнитель помечен в подписи.
        let caption = if self.ai_artist(&card.id) {
            "Исполнитель · ИИ по данным slopless.art".to_owned()
        } else {
            "Исполнитель".to_owned()
        };
        let playable = self.any_playable(&artist.popular);
        let mut actions = row![self.list_actions(&key, playable, false)]
            .spacing(ACTION_GAP)
            .align_y(Alignment::Center);
        // Сердце: пока неизвестно, нравится ли исполнитель (список грузится
        // или не загрузился), его не показываем, чтобы не соврать.
        if let Some(liked) = self.artist_liked(&card.id) {
            let (icon, tip) = if liked {
                (Icon::HeartFilled, "Убрать из «Вам понравились»")
            } else {
                (Icon::Heart, "Поставить «Нравится»")
            };
            actions = actions.push(widgets::with_tooltip(
                widgets::icon_button(
                    icon,
                    Size::M,
                    liked,
                    Some(Lib(Message::ToggleArtistLike(card.clone()))),
                ),
                tip,
                tooltip::Position::Top,
            ));
        }
        let head = self.head(false);
        let header = detail_header(
            head,
            header_cover(
                covers,
                card.cover_uri.as_deref(),
                &card.id,
                true,
                head.cover,
            ),
            caption,
            card.name.clone(),
            None,
            stats.join(" · "),
            actions.into(),
        );
        let mut top = column![back_row(), inset(header)];
        let popular = artist.popular.len().min(POPULAR);
        if popular > 0 {
            let all = Lib(Message::Open(Target::ArtistTracks {
                id: card.id.clone(),
                name: card.name.clone(),
            }));
            top = top
                .push(Space::new().height(SECTION_GAP))
                .push(inset(section_title(
                    "Популярные треки",
                    Some(("Все треки", all)),
                )))
                .push(Space::new().height(TITLE_GAP));
            for (index, track) in artist.popular.iter().enumerate().take(POPULAR) {
                top = top.push(inset(self.track_row(&key, index, index + 1, track, covers)));
            }
        }
        if !artist.albums.is_empty() {
            top = top
                .push(Space::new().height(SECTION_GAP))
                .push(inset(section_title("Альбомы", None)))
                .push(Space::new().height(TITLE_GAP));
        }
        let (columns, side) = grid(self.panel_width);
        let albums = &artist.albums;
        self.scroller(self.body(), Some(top.into()), move |row| {
            Some(cards_row(row, columns, side, albums, |album| {
                album_card(self, covers, album, side)
            }))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn artist_tracks_page<'a>(
        &'a self,
        serial: u64,
        id: &'a str,
        name: &'a str,
        paged: &'a Paged<Track>,
        covers: &'a Covers,
        turn: f32,
    ) -> Element<'a, App> {
        let key = ListKey::ArtistTracks(serial);
        let header = column![
            widgets::link(
                name.to_owned(),
                Style::Body,
                Lib(Message::Open(Target::Artist(id.to_owned())))
            ),
            theme::line("Все треки", Style::Display, theme::text_primary()),
            theme::line(
                format!("{} {}", paged.total, texts::tracks_word(paged.total)),
                Style::Body,
                theme::text_secondary()
            ),
            Space::new().height(8),
            self.list_actions(&key, self.any_playable(&paged.items), false),
        ]
        .spacing(4);
        let top = column![
            back_row(),
            inset(header).height(TRACKS_HEADER),
            Space::new().height(HEADER_GAP),
            inset(list_header(self.panel_width)),
        ];
        let tracks = &paged.items;
        let error = paged.error.as_deref();
        self.scroller(self.body(), Some(top.into()), move |index| {
            match tracks.get(index) {
                Some(track) => {
                    Some(inset(self.track_row(&key, index, index + 1, track, covers)).into())
                }
                None => Some(self.tail_row(error, Message::RetryPage, turn)),
            }
        })
    }

    // ---------------------------------------------------------- коллекция

    /// Полки раздела коллекции, которые есть что показать: топ месяца,
    /// «Встречали в Моей волне», новые релизы, «Собираем для вас».
    pub(super) fn shelves<'a>(&'a self) -> Vec<Shelf<'a>> {
        let columns = self.grid_columns();
        let mut shelves = Vec::new();
        // Полка в `rows` рядов. Не влезла — «Показать все»; раскрытая —
        // все ряды и «Свернуть». У топа месяца вместо этого «Весь топ».
        let mut push = |id: ShelfId, title: &'static str, rows: usize, items: ShelfItems<'a>| {
            let all = grid_rows(items.len(), columns);
            if all == 0 {
                return;
            }
            let expanded = self.collections.is_expanded(id);
            let toggle = |caption| Some((caption, Lib(Message::ToggleShelf(id))));
            let (rows, link) = match id {
                ShelfId::Top => (
                    rows.min(all),
                    Some(("Весь топ", Lib(Message::Open(Target::TopArtists)))),
                ),
                _ if expanded => (all, toggle("Свернуть")),
                _ if all > rows => (rows, toggle("Показать все")),
                _ => (all, None),
            };
            shelves.push(Shelf {
                title,
                rows,
                items,
                link,
            });
        };
        match self.section {
            Section::Artists => {
                if let Some(artists) = ready_arc(self.collections.artists.as_ref()) {
                    push(
                        ShelfId::Top,
                        "Ваш топ месяца",
                        1,
                        ShelfItems::Top(&artists.top),
                    );
                    push(
                        ShelfId::Met,
                        "Встречали в Моей волне",
                        1,
                        ShelfItems::Artists(&artists.met),
                    );
                }
            }
            Section::Albums => {
                if let Some(albums) = ready_arc(self.collections.albums.as_ref()) {
                    push(
                        ShelfId::Releases,
                        "Новые релизы",
                        RELEASE_ROWS,
                        ShelfItems::Albums(&albums.releases),
                    );
                }
            }
            Section::Playlists => {
                if let Some(playlists) = ready_arc(self.collections.playlists.as_ref()) {
                    push(
                        ShelfId::Personal,
                        "Собираем для вас",
                        1,
                        ShelfItems::Playlists(&playlists.personal),
                    );
                }
            }
            _ => {}
        }
        shelves
    }

    /// Сколько карточек в основном списке раздела (сетка под полками).
    fn collection_len(&self) -> usize {
        match self.section {
            Section::Artists => {
                ready_arc(self.collections.artists.as_ref()).map_or(0, |all| all.liked.len())
            }
            Section::Albums => {
                ready_arc(self.collections.albums.as_ref()).map_or(0, |all| all.liked.len())
            }
            Section::Playlists => self.collections.playlist_list().map_or(0, <[_]>::len),
            _ => 0,
        }
    }

    /// В разделе вообще ничего: ни полок, ни своего списка.
    fn collection_empty(&self) -> bool {
        let lists_empty = match self.section {
            Section::Playlists => ready_arc(self.collections.playlists.as_ref())
                .is_some_and(|all| all.own.is_empty() && all.liked.is_empty()),
            _ => self.collection_len() == 0,
        };
        lists_empty && self.shelves().is_empty()
    }

    /// Высота блока над сеткой раздела коллекции.
    fn collection_top(&self) -> f32 {
        let row = self.grid_body(0.0, 0).row;
        let shelves: f32 = self
            .shelves()
            .iter()
            .map(|shelf| shelf_height(shelf.rows, row + shelf.extra()))
            .sum();
        let note = if self.collection_len() == 0 {
            EMPTY_NOTE
        } else {
            0.0
        };
        COLLECTION_TOP + shelves + SECTION_TITLE + TITLE_GAP + note
    }

    /// Обложки полок: они в блоке сверху и все на виду, пока он виден.
    fn shelf_covers(&self) -> Vec<(Grade, &str)> {
        if self.scroll_y > self.collection_top() {
            return Vec::new();
        }
        let columns = self.grid_columns();
        let mut uris = Vec::new();
        for shelf in self.shelves() {
            let shown = shelf.rows.saturating_mul(columns);
            match shelf.items {
                ShelfItems::Top(items) => uris.extend(
                    items
                        .iter()
                        .take(shown)
                        .filter_map(|top| medium(top.card.cover_uri.as_deref())),
                ),
                ShelfItems::Artists(items) => uris.extend(
                    items
                        .iter()
                        .take(shown)
                        .filter_map(|card| medium(card.cover_uri.as_deref())),
                ),
                ShelfItems::Albums(items) => uris.extend(
                    items
                        .iter()
                        .take(shown)
                        .filter_map(|card| medium(self.album_cover(card))),
                ),
                ShelfItems::Playlists(items) => uris.extend(
                    items
                        .iter()
                        .take(shown)
                        .filter_map(|card| medium(card.cover_uri.as_deref())),
                ),
            }
        }
        uris
    }

    pub(super) fn collection_view<'a>(
        &'a self,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
    ) -> Element<'a, App> {
        let (title, forms, empty) = match self.section {
            Section::Playlists => (
                "Плейлисты",
                ["плейлист", "плейлиста", "плейлистов"],
                "Здесь появятся ваши плейлисты, понравившиеся и те, что сервис собирает для вас.",
            ),
            Section::Albums => (
                "Альбомы",
                ["альбом", "альбома", "альбомов"],
                "Отмечайте альбомы сердцем — они появятся здесь.",
            ),
            _ => (
                "Исполнители",
                ["исполнитель", "исполнителя", "исполнителей"],
                "Слушайте музыку и отмечайте исполнителей сердцем — они появятся здесь.",
            ),
        };
        let failure = match self.section {
            Section::Playlists => state_of(self.collections.playlists.as_ref()),
            Section::Albums => state_of(self.collections.albums.as_ref()),
            _ => state_of(self.collections.artists.as_ref()),
        };
        if self.net_off && !matches!(failure, State::Ready) {
            return self.nonet_block(&format!("Раздел «{title}» откроется с интернетом."));
        }
        match failure {
            State::Missing => return Space::new().into(),
            State::Loading(since) => return loading_grid(since, now, turn),
            State::Failed(failure) => {
                return failure_block(
                    &format!("Не удалось загрузить «{title}»"),
                    failure,
                    Some(Lib(Message::RetryCollection)),
                );
            }
            State::Ready => {}
        }
        let count = match self.section {
            Section::Playlists => ready_arc(self.collections.playlists.as_ref())
                .map_or(0, |all| all.own.len() + all.liked.len()),
            _ => self.collection_len(),
        };
        let subtitle = match self.section {
            Section::Artists if count > 0 => format!(
                "{count} {} в коллекции",
                plural(count, ["исполнитель", "исполнителя", "исполнителей"])
            ),
            _ => format!("{count} {}", plural(count, forms)),
        };
        let header = column![
            theme::line(title, Style::Display, theme::text_primary()),
            theme::line(subtitle, Style::Body, theme::text_secondary()),
        ]
        .spacing(6);
        let head = column![
            Space::new().height(TOP_PAD),
            inset(header).height(COLLECTION_HEADER),
            Space::new().height(HEADER_GAP),
        ];
        if self.collection_empty() {
            return column![
                Space::new().height(LIST_TOP),
                container(head).padding([0.0, page_side(self.panel_width) - CARD_PAD]),
                state_block(
                    widgets::badge(Icon::Heart, theme::text_secondary(), theme::surface_2()),
                    "Здесь пока пусто",
                    empty.to_owned(),
                    widgets::action(
                        Kind::Secondary,
                        Some(Icon::Search),
                        "Найти музыку",
                        Some(Lib(Message::Nav(Section::Search))),
                    ),
                ),
            ]
            .into();
        }
        let (columns, side) = grid(self.panel_width);
        let row_height = self.grid_body(0.0, 0).row;
        let mut top = head;
        for shelf in self.shelves() {
            top = top.push(self.shelf_view(&shelf, covers, columns, side, row_height));
        }
        top = top.push(inset(self.collection_list_title()));
        top = top.push(Space::new().height(TITLE_GAP));
        if self.collection_len() == 0 {
            let note = match (self.section, self.collections.playlist_tab) {
                (Section::Playlists, PlaylistTab::Own) => {
                    "Своих плейлистов пока нет — создайте их в приложении сервиса."
                }
                (Section::Playlists, PlaylistTab::Liked) => {
                    "Отмечайте чужие плейлисты сердцем — они появятся здесь."
                }
                (Section::Albums, _) => "Отмечайте альбомы сердцем — они появятся здесь.",
                _ => "Отмечайте исполнителей сердцем — они появятся здесь.",
            };
            top = top.push(
                inset(theme::line(note, Style::Body, theme::text_secondary())).height(EMPTY_NOTE),
            );
        }
        self.scroller(self.body(), Some(top.into()), move |index| {
            Some(match self.section {
                Section::Artists => {
                    let items = ready_arc(self.collections.artists.as_ref())
                        .map_or(&[][..], |all| all.liked.as_slice());
                    cards_row(index, columns, side, items, |card| {
                        artist_card(covers, card, side)
                    })
                }
                Section::Albums => {
                    let items = ready_arc(self.collections.albums.as_ref())
                        .map_or(&[][..], |all| all.liked.as_slice());
                    cards_row(index, columns, side, items, |card| {
                        album_card(self, covers, card, side)
                    })
                }
                _ => {
                    let items = self.collections.playlist_list().unwrap_or_default();
                    cards_row(index, columns, side, items, |card| {
                        playlist_card(covers, card, side)
                    })
                }
            })
        })
    }

    /// Заголовок сетки под полками; у плейлистов — вкладки.
    fn collection_list_title(&self) -> Element<'_, App> {
        if self.section != Section::Playlists {
            return section_title("Вам понравились", None);
        }
        let (own, liked) = ready_arc(self.collections.playlists.as_ref())
            .map_or((0, 0), |all| (all.own.len(), all.liked.len()));
        let tab = |tab: PlaylistTab| Some(Lib(Message::PlaylistTab(tab)));
        let tabs = widgets::segmented(
            [
                (format!("Вы собрали · {own}"), tab(PlaylistTab::Own)),
                (
                    format!("Вам понравились · {liked}"),
                    tab(PlaylistTab::Liked),
                ),
            ],
            usize::from(self.collections.playlist_tab == PlaylistTab::Liked),
            false,
        );
        container(tabs)
            .height(SECTION_TITLE)
            .center_y(SECTION_TITLE)
            .into()
    }

    /// Полка: заголовок и `rows` рядов карточек.
    fn shelf_view<'a>(
        &self,
        shelf: &Shelf<'a>,
        covers: &'a Covers,
        columns: usize,
        side: f32,
        row_height: f32,
    ) -> Element<'a, App> {
        let mut block = column![
            inset(section_title(shelf.title, shelf.link.clone())),
            Space::new().height(TITLE_GAP)
        ];
        for index in 0..shelf.rows {
            let cards = match shelf.items {
                ShelfItems::Top(items) => cards_row(index, columns, side, items, |top| {
                    top_artist_card(covers, top, side)
                }),
                ShelfItems::Artists(items) => cards_row(index, columns, side, items, |card| {
                    artist_card(covers, card, side)
                }),
                ShelfItems::Albums(items) => cards_row(index, columns, side, items, |card| {
                    album_card(self, covers, card, side)
                }),
                ShelfItems::Playlists(items) => cards_row(index, columns, side, items, |card| {
                    personal_card(covers, card, side)
                }),
            };
            block = block.push(container(cards).height(row_height + shelf.extra()));
        }
        block.push(Space::new().height(SHELF_AFTER)).into()
    }

    // ---------------------------------------------------------- поиск

    pub(super) fn search_view<'a>(
        &'a self,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
    ) -> Element<'a, App> {
        if self.net_off {
            return self.nonet_search(covers);
        }
        let search = &self.search;
        let field = super::search_field(
            super::SearchField {
                id: super::pages::CATALOG_SEARCH_ID,
                placeholder: "Трек, альбом, исполнитель или плейлист",
                height: SEARCH_FIELD,
            },
            &search.input,
            |text| Lib(Message::SearchInput(text)),
            Some(Lib(Message::SearchSubmit)),
            Lib(Message::ClearCatalogSearch),
        );
        let tabs = widgets::segmented(
            SearchKind::ALL
                .map(|kind| (kind.title().to_owned(), Some(Lib(Message::SearchTab(kind))))),
            SearchKind::ALL
                .iter()
                .position(|kind| *kind == search.tab)
                .unwrap_or_default(),
            false,
        );
        let side = page_side(self.panel_width);
        let head = column![container(field).max_width(SEARCH_FIELD_WIDTH), tabs]
            .spacing(12)
            .padding(Padding {
                top: PAGE_TOP,
                right: side,
                bottom: 8.0,
                left: side,
            });
        let body: Element<'a, App> = if search.query.is_empty() {
            state_block(
                widgets::badge(Icon::Search, theme::text_secondary(), theme::surface_2()),
                "Поиск",
                "Найдите треки, альбомы, исполнителей и плейлисты.".to_owned(),
                Space::new().into(),
            )
        } else {
            self.search_results(covers, turn, now)
        };
        column![head, body].into()
    }

    fn search_results<'a>(
        &'a self,
        covers: &'a Covers,
        turn: f32,
        now: Instant,
    ) -> Element<'a, App> {
        let search = &self.search;
        let note: Option<Element<'a, App>> = search.corrected.as_ref().map(|corrected| {
            inset(theme::line(
                format!("Показаны результаты по запросу «{corrected}»"),
                Style::Secondary,
                theme::text_secondary(),
            ))
            .height(SEARCH_NOTE)
            .center_y(SEARCH_NOTE)
            .into()
        });
        let (columns, side) = grid(self.panel_width);
        let retry = Message::RetrySearch;
        match search.tab {
            SearchKind::All => {
                let all =
                    match self.search_state(search.all.as_ref(), now, turn, AllFound::is_empty) {
                        Ok(all) => all,
                        Err(element) => return element,
                    };
                self.all_results(all, note, covers)
            }
            SearchKind::Tracks => {
                let paged = match self.search_state(search.tracks.as_ref(), now, turn, |paged| {
                    paged.items.is_empty()
                }) {
                    Ok(paged) => paged,
                    Err(element) => return element,
                };
                let key = ListKey::SearchTracks(search.generation);
                let top = column![]
                    .extend(note)
                    .push(inset(list_header(self.panel_width)));
                let tracks = &paged.items;
                let error = paged.error.as_deref();
                self.scroller(self.body(), Some(top.into()), move |index| {
                    match tracks.get(index) {
                        Some(track) => Some(
                            inset(self.track_row(&key, index, index + 1, track, covers)).into(),
                        ),
                        None => Some(self.tail_row(error, retry.clone(), turn)),
                    }
                })
            }
            SearchKind::Albums => {
                let paged = match self.search_state(search.albums.as_ref(), now, turn, |paged| {
                    paged.items.is_empty()
                }) {
                    Ok(paged) => paged,
                    Err(element) => return element,
                };
                let items = &paged.items;
                let error = paged.error.as_deref();
                self.scroller(self.body(), note, move |row| {
                    Some(
                        paged_cards_row(row, columns, side, items, |card| {
                            album_card(self, covers, card, side)
                        })
                        .unwrap_or_else(|| self.tail_row(error, retry.clone(), turn)),
                    )
                })
            }
            SearchKind::Artists => {
                let paged = match self.search_state(search.artists.as_ref(), now, turn, |paged| {
                    paged.items.is_empty()
                }) {
                    Ok(paged) => paged,
                    Err(element) => return element,
                };
                let items = &paged.items;
                let error = paged.error.as_deref();
                self.scroller(self.body(), note, move |row| {
                    Some(
                        paged_cards_row(row, columns, side, items, |card| {
                            artist_card(covers, card, side)
                        })
                        .unwrap_or_else(|| self.tail_row(error, retry.clone(), turn)),
                    )
                })
            }
            SearchKind::Playlists => {
                let paged = match self.search_state(search.playlists.as_ref(), now, turn, |paged| {
                    paged.items.is_empty()
                }) {
                    Ok(paged) => paged,
                    Err(element) => return element,
                };
                let items = &paged.items;
                let error = paged.error.as_deref();
                self.scroller(self.body(), note, move |row| {
                    Some(
                        paged_cards_row(row, columns, side, items, |card| {
                            playlist_card(covers, card, side)
                        })
                        .unwrap_or_else(|| self.tail_row(error, retry.clone(), turn)),
                    )
                })
            }
        }
    }

    /// Вкладка «Всё»: лучший результат, до пяти треков и по одному ряду
    /// карточек альбомов, исполнителей и плейлистов. Заголовок раздела
    /// ведёт на его вкладку. Высота блока считается в [`all_top`].
    fn all_results<'a>(
        &'a self,
        all: &'a AllFound,
        note: Option<Element<'a, App>>,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let (columns, side) = grid(self.panel_width);
        let counts = all_counts(all, columns);
        let card_row = side + CARD_TEXT;
        let more = |kind: SearchKind| Some(("Все", Lib(Message::SearchTab(kind))));
        let mut top = column![].extend(note);
        let mut first = true;
        if let Some(best) = &all.best {
            first = false;
            top = top
                .push(inset(section_title("Лучший результат", None)))
                .push(Space::new().height(TITLE_GAP))
                .push(inset(self.best_card(best, covers)));
        }
        if counts.tracks > 0 {
            if !first {
                top = top.push(Space::new().height(SECTION_GAP));
            }
            first = false;
            top = top
                .push(inset(section_title("Треки", more(SearchKind::Tracks))))
                .push(Space::new().height(TITLE_GAP));
            let key = ListKey::SearchAll(self.search.generation);
            for (index, track) in all.tracks.iter().enumerate().take(counts.tracks) {
                top = top.push(inset(self.track_row(&key, index, index + 1, track, covers)));
            }
        }
        let rows: [(&str, SearchKind, usize, Element<'a, App>); 3] = [
            (
                "Альбомы",
                SearchKind::Albums,
                counts.albums,
                cards_row(0, columns, side, &all.albums, |card| {
                    album_card(self, covers, card, side)
                }),
            ),
            (
                "Исполнители",
                SearchKind::Artists,
                counts.artists,
                cards_row(0, columns, side, &all.artists, |card| {
                    artist_card(covers, card, side)
                }),
            ),
            (
                "Плейлисты",
                SearchKind::Playlists,
                counts.playlists,
                cards_row(0, columns, side, &all.playlists, |card| {
                    playlist_card(covers, card, side)
                }),
            ),
        ];
        for (title, kind, shown, cards) in rows {
            if shown == 0 {
                continue;
            }
            if !first {
                top = top.push(Space::new().height(SECTION_GAP));
            }
            first = false;
            top = top
                .push(inset(section_title(title, more(kind))))
                .push(Space::new().height(TITLE_GAP))
                .push(container(cards).height(card_row).clip(true));
        }
        self.scroller(self.body(), Some(top.into()), |_| None)
    }

    /// Карточка «Лучший результат»: обложка, название, вид и кнопка Play.
    /// Нажатие: трек включается, остальное открывается; Play включает.
    fn best_card<'a>(&'a self, best: &'a Best, covers: &'a Covers) -> Element<'a, App> {
        let generation = self.search.generation;
        let (cover, title, kind, open, play, enabled) = match best {
            Best::Track(track) => {
                let playable = self.track_playable(track);
                let shown = self.shown(track);
                let uri = self.art_track(track).cover_uri.as_deref();
                let start = Lib(Message::PlayFrom(ListKey::SearchBest(generation), 0));
                (
                    widgets::cover(
                        art(covers, Grade::Medium, uri, &track.id),
                        BEST_COVER,
                        CARD_RADIUS,
                    ),
                    shown.display_title(),
                    format!("Трек · {}", shown.artists_text()),
                    start.clone(),
                    start,
                    playable,
                )
            }
            Best::Album(card) => {
                let target = Target::Album(card.id.clone());
                let artists = self.album_artists(card);
                let kind = if artists.is_empty() {
                    "Альбом".to_owned()
                } else {
                    format!("Альбом · {}", api::artists_text(artists))
                };
                (
                    widgets::cover(
                        art(covers, Grade::Medium, self.album_cover(card), &card.id),
                        BEST_COVER,
                        CARD_RADIUS,
                    ),
                    self.album_title(card),
                    kind,
                    Lib(Message::Open(target.clone())),
                    Lib(Message::PlayCard(target)),
                    true,
                )
            }
            Best::Artist(card) => {
                let target = Target::Artist(card.id.clone());
                (
                    widgets::cover(
                        art(covers, Grade::Medium, card.cover_uri.as_deref(), &card.id),
                        BEST_COVER,
                        BEST_COVER / 2.0,
                    ),
                    card.name.clone(),
                    "Исполнитель".to_owned(),
                    Lib(Message::Open(target.clone())),
                    Lib(Message::PlayCard(target)),
                    true,
                )
            }
            Best::Playlist(card) => {
                let target = Target::Playlist {
                    owner: card.owner.clone(),
                    kind: card.kind.clone(),
                };
                let seed = format!("{}:{}", card.owner, card.kind);
                (
                    widgets::cover(
                        art(covers, Grade::Medium, card.cover_uri.as_deref(), &seed),
                        BEST_COVER,
                        CARD_RADIUS,
                    ),
                    card.title.clone(),
                    "Плейлист".to_owned(),
                    Lib(Message::Open(target.clone())),
                    Lib(Message::PlayCard(target)),
                    true,
                )
            }
        };
        let (title_color, kind_color) = if enabled {
            (theme::text_primary(), theme::text_secondary())
        } else {
            (theme::text_disabled(), theme::text_disabled())
        };
        let text = column![
            theme::line(title, Style::Headline, title_color),
            theme::line(kind, Style::Secondary, kind_color),
        ]
        .spacing(2)
        .width(Length::Fill)
        .clip(true);
        let content = row![cover, text, play_fab(44.0, enabled.then_some(play))]
            .spacing(14)
            .align_y(Alignment::Center);
        let card = anim::hover_fill(
            container(content)
                .padding(12)
                .height(BEST_CARD)
                .width(Length::Fill),
            theme::surface_2(),
            theme::surface_3(),
            HEADER_RADIUS,
        );
        // Недоступный трек тоже нажимается, как строка списка: плеер ищет
        // копию, иначе показывает «Трек недоступен…». Play у него выключена.
        mouse_area(card)
            .interaction(mouse::Interaction::Pointer)
            .on_press(open)
            .into()
    }

    /// Вкладка поиска: готовые результаты или то, что показать вместо них.
    fn search_state<'a, T>(
        &self,
        load: Option<&'a Load<T>>,
        now: Instant,
        turn: f32,
        is_empty: impl Fn(&T) -> bool,
    ) -> Result<&'a T, Element<'a, App>> {
        match load {
            None => Err(Space::new().into()),
            Some(Load::Loading(since)) => Err(if elapsed(*since, now) >= SKELETON_AFTER {
                center(widgets::waiting("Ищем…".to_owned(), turn)).into()
            } else {
                Space::new().into()
            }),
            Some(Load::Failed(failure)) => Err(failure_block(
                "Поиск не удался",
                failure,
                Some(Lib(Message::RetrySearch)),
            )),
            Some(Load::Ready(found)) if is_empty(found) => Err(state_block(
                widgets::badge(Icon::Search, theme::text_secondary(), theme::surface_2()),
                "Ничего не нашлось",
                empty_search_text(&self.search.query, self.search.tab),
                Space::new().into(),
            )),
            Some(Load::Ready(found)) => Ok(found),
        }
    }
}

// ------------------------------------------------------------- помощники

fn ready_paged<T>(load: Option<&Load<Paged<T>>>) -> Option<&Paged<T>> {
    load.and_then(Load::ready)
}

fn ready_arc<T>(load: Option<&Load<std::sync::Arc<T>>>) -> Option<&T> {
    load?.ready().map(std::sync::Arc::as_ref)
}

/// Что с данными раздела: ещё не просили, грузятся, не пришли, есть.
enum State<'a> {
    Missing,
    Loading(Instant),
    Failed(&'a Failure),
    Ready,
}

fn state_of<T>(load: Option<&Load<T>>) -> State<'_> {
    match load {
        None => State::Missing,
        Some(Load::Loading(since)) => State::Loading(*since),
        Some(Load::Failed(failure)) => State::Failed(failure),
        Some(Load::Ready(_)) => State::Ready,
    }
}

fn loading<T>(load: Option<&Load<T>>) -> bool {
    load.is_some_and(Load::is_loading)
}

fn medium(uri: Option<&str>) -> Option<(Grade, &str)> {
    uri.map(|uri| (Grade::Medium, uri))
}

fn count(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn elapsed(since: Instant, now: Instant) -> f32 {
    now.saturating_duration_since(since).as_secs_f32()
}

/// Обложка размера `grade` или заглушка, цвет которой задаёт `seed`.
fn art<'a>(covers: &'a Covers, grade: Grade, uri: Option<&str>, seed: &str) -> CoverArt<'a> {
    match covers.art_of(grade, uri) {
        Art::Ready(handle, opacity) => CoverArt::Image(handle, opacity),
        Art::Loading => CoverArt::Loading,
        Art::Missing => CoverArt::Placeholder(theme::cover_placeholder(seed)),
    }
}

fn header_cover<'a>(
    covers: &'a Covers,
    uri: Option<&str>,
    seed: &str,
    round: bool,
    side: f32,
) -> Element<'a, App> {
    let radius = if round { side / 2.0 } else { HEADER_RADIUS };
    widgets::cover(art(covers, Grade::Medium, uri, seed), side, radius)
}

/// Исполнители через запятую, каждый с идентификатором — ссылка на его
/// страницу.
pub(super) fn artist_links<'a>(
    artists: &'a [ArtistRef],
    style: Style,
    color: Color,
) -> Element<'a, App> {
    if artists.is_empty() {
        return theme::line("Неизвестный исполнитель", style, color).into();
    }
    let mut parts: Vec<(Cow<'a, str>, Option<App>)> = Vec::with_capacity(artists.len() * 2);
    for (index, artist) in artists.iter().enumerate() {
        if index > 0 {
            parts.push((Cow::Borrowed(", "), None));
        }
        let link = artist
            .id
            .as_ref()
            .map(|id| Lib(Message::Open(Target::Artist(id.clone()))));
        parts.push((Cow::Borrowed(artist.name.as_str()), link));
    }
    linked(parts, style, color)
}

/// Исполнители-ссылки для полноэкранного плеера: длинный список
/// переносится на следующие строки, а не обрезается.
pub(super) fn artist_lines<'a>(
    artists: &'a [ArtistRef],
    style: Style,
    color: Color,
) -> Element<'a, App> {
    let mut spans: Vec<Span<'a, App, iced::Font>> = Vec::with_capacity(artists.len() * 2);
    for (index, artist) in artists.iter().enumerate() {
        if index > 0 {
            spans.push(span(", ").color(color));
        }
        let name = span(artist.name.as_str()).color(color);
        spans.push(match &artist.id {
            Some(id) => name.link(Lib(Message::Open(Target::Artist(id.clone())))),
            None => name,
        });
    }
    text_with_links(spans, style, Wrapping::WordOrGlyph)
}

/// Текст со ссылками в стиле `style`, одной строкой: длинный обрезается
/// с «…».
fn linked<'a>(
    parts: Vec<(Cow<'a, str>, Option<App>)>,
    style: Style,
    color: Color,
) -> Element<'a, App> {
    let (size, line, font) = style.metrics();
    Links::new(parts, size, line, font, color).into()
}

fn text_with_links<'a>(
    spans: Vec<Span<'a, App, iced::Font>>,
    style: Style,
    wrapping: Wrapping,
) -> Element<'a, App> {
    let (size, line, font) = style.metrics();
    rich_text(spans)
        .size(size)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(line)))
        .font(font)
        .wrapping(wrapping)
        .on_link_click(|message| message)
        .into()
}

/// Название альбома — ссылка на его страницу.
fn album_link<'a>(track: &'a Track, color: Color) -> Element<'a, App> {
    let title = track.album_title.as_deref().unwrap_or_default();
    let link = track
        .album_id
        .as_ref()
        .map(|id| Lib(Message::Open(Target::Album(id.clone()))));
    linked(vec![(Cow::Borrowed(title), link)], Style::Secondary, color)
}

/// Состояние строки трека.
#[derive(Clone, Copy)]
struct Flags<'a> {
    width: f32,
    /// Трек, чья обложка в строке.
    art: &'a Track,
    current: bool,
    playing: bool,
    buffering: bool,
    hovered: bool,
    liked: bool,
    /// Можно включить: доступен сам или есть замена FckCensor.
    playable: bool,
    /// Копия из другого релиза или «Недоступен».
    link: Link<'a>,
    /// ИИ-трек по Slopless.
    ai: bool,
    /// Ручная замена FckCensor.
    replaced: bool,
    /// У этой строки открыто меню трека: кнопка «…» остаётся на месте.
    menu_open: bool,
    /// Есть копия на устройстве.
    downloaded: bool,
    /// Без сети и без копии.
    no_net: bool,
}

fn track_cells<'a>(
    key: &ListKey,
    index: usize,
    number: usize,
    track: &'a Track,
    original: &'a Track,
    covers: &'a Covers,
    flags: Flags<'a>,
) -> Element<'a, App> {
    let available = flags.playable;
    let (title_color, other_color) = match (available, flags.current) {
        (false, _) => (theme::text_disabled(), theme::text_disabled()),
        (true, true) => (theme::accent_text(), theme::text_secondary()),
        (true, false) => (theme::text_primary(), theme::text_secondary()),
    };
    let play = Message::PlayFrom(key.clone(), index);
    // Играющий: столбики, при наведении — пауза; на паузе — play акцентом.
    let index_cell: Element<'a, App> =
        match (available, flags.current, flags.playing, flags.hovered) {
            (true, true, true, true) => super::play_cell(
                Icon::PauseFilled,
                theme::text_primary(),
                Message::TogglePlay,
            ),
            (true, true, true, false) => anim::equalizer(theme::accent_text(), !flags.buffering),
            (true, true, false, _) => {
                super::play_cell(Icon::PlayFilled, theme::accent_text(), Message::TogglePlay)
            }
            (true, false, _, true) => {
                super::play_cell(Icon::PlayFilled, theme::text_primary(), play)
            }
            _ => theme::line(number.to_string(), Style::Secondary, theme::text_tertiary()).into(),
        };
    // Без сети обложка остаётся, но приглушена.
    let cover = if available || flags.no_net {
        let _ink = theme::Ink::enter(if flags.no_net { DIM_COVER } else { 1.0 });
        widgets::cover(
            super::cover_art(covers, flags.art),
            super::ROW_COVER,
            widgets::RADIUS_S,
        )
    } else {
        widgets::block(
            super::ROW_COVER,
            super::ROW_COVER,
            theme::surface_3(),
            widgets::RADIUS_S,
        )
    };
    // Метки плагинов — перед названием: длинное название их не вытеснит.
    let mut name = row![].spacing(6).align_y(Alignment::Center);
    if let Some(tag) = super::copies::tag(flags.link) {
        name = name.push(tag);
    }
    if flags.ai {
        name = name.push(widgets::with_tooltip(
            super::plugins::tag("ИИ", theme::error()),
            "ИИ-трек по данным slopless.art",
            tooltip::Position::Top,
        ));
    }
    if flags.replaced {
        name = name.push(widgets::with_tooltip(
            super::plugins::tag("Замена", theme::accent_text()),
            "Звук заменён (FckCensor)",
            tooltip::Position::Top,
        ));
    }
    let name = name.push(theme::line(
        track.display_title(),
        Style::BodyMedium,
        title_color,
    ));
    // «E» стоит перед исполнителями.
    let mut artists = row![].spacing(6).align_y(Alignment::Center);
    if flags.downloaded {
        artists = artists.push(saved_mark());
    }
    if super::plugins::is_explicit(track) {
        artists = artists.push(super::plugins::explicit_badge());
    }
    let artists = artists.push(artist_links(&track.artists, Style::Secondary, other_color));
    let title = column![name, artists].spacing(1);
    // Сердце: у лайкнутого трека видно всегда, но в цвет акцента — только в
    // играющей строке и под мышью, иначе в «Мне нравится» целый столбец
    // акцента. У остальных — при наведении на строку. Лайк ставится
    // настоящему треку, а не подмене FckCensor.
    let like: Element<'a, App> = if flags.liked && !flags.hovered && !flags.current {
        icon(Icon::HeartFilled, 18.0, theme::text_tertiary()).into()
    } else if flags.liked || flags.hovered {
        let icon = if flags.liked {
            Icon::HeartFilled
        } else {
            Icon::Heart
        };
        let tip = if flags.liked {
            "Убрать из «Мне нравится»"
        } else {
            "Поставить «Нравится»"
        };
        widgets::with_tooltip(
            widgets::icon_button(
                icon,
                Size::S,
                flags.liked,
                Some(Lib(Message::ToggleLike(original.clone()))),
            ),
            tip,
            tooltip::Position::Top,
        )
    } else {
        Space::new().into()
    };
    let duration = theme::line(
        track.duration_text(),
        Style::Secondary,
        theme::text_tertiary(),
    );
    // «…» видна при наведении и пока открыто меню этой строки; место под
    // неё занято всегда, поэтому вёрстка не сдвигается.
    let more: Element<'a, App> = if flags.hovered || flags.menu_open {
        super::track_menu::more_button(key, index)
    } else {
        Space::new().into()
    };
    let cells = super::columns(
        flags.width,
        index_cell,
        cover,
        title.into(),
        album_link(track, other_color),
        like,
        (duration.into(), more),
    );
    if available {
        cells
    } else {
        let why = if flags.no_net {
            "Нет сети: трек не скачан"
        } else {
            "Трек недоступен: его убрали из каталога или он недоступен в вашем регионе"
        };
        widgets::with_tooltip(cells, why, tooltip::Position::FollowCursor)
    }
}

/// Яркость обложки трека, который без сети не включить.
pub(super) const DIM_COVER: f32 = 0.4;

/// Значок «скачано» перед исполнителями.
pub(super) fn saved_mark<'a>() -> Element<'a, App> {
    widgets::with_tooltip(
        icon(Icon::Download, 13.0, theme::text_tertiary()),
        "Скачано",
        tooltip::Position::Top,
    )
}

/// Шапка страницы: обложка слева, справа подпись, название, автор,
/// сведения и кнопки.
pub(super) fn detail_header<'a>(
    head: Head,
    cover: Element<'a, App>,
    caption: String,
    title: String,
    byline: Option<Element<'a, App>>,
    stats: String,
    actions: Element<'a, App>,
) -> Element<'a, App> {
    let style = head.title_style(&title);
    let mut about = column![].extend(byline).spacing(2);
    about = about.push(theme::line(stats, Style::Body, theme::text_secondary()));
    let info = column![
        theme::line(caption, Style::Secondary, theme::text_secondary()),
        Space::new().height(4),
        theme::line(title, style, theme::text_primary()),
        Space::new().height(head.under_title),
        about,
        Space::new().height(head.over_actions),
        actions,
    ]
    .width(Length::Fill);
    // Текст стоит на нижнем крае обложки, а где она заметно ниже текста —
    // посередине.
    let align = if head.height > head.cover + 12.0 {
        Alignment::Center
    } else {
        Alignment::End
    };
    row![cover, container(info).width(Length::Fill).clip(true)]
        .spacing(head.gap)
        .align_y(align)
        .height(head.height)
        .into()
}

/// «21 трек · 51 мин».
pub(super) fn list_stats(tracks: &[Track]) -> String {
    let count = tracks.len();
    let mut text = format!("{count} {}", texts::tracks_word(count));
    if count > 0 {
        text.push_str(&format!(
            " · {}",
            texts::total_duration(api::total_duration(tracks))
        ));
    }
    text
}

/// Промежуток между кнопками шапки.
const ACTION_GAP: f32 = 8.0;

impl Library {
    /// «Слушать», «Перемешать» и, если `download`, «Скачать всё». Нет
    /// доступных треков — кнопки недоступны. Где тесно, подпись остаётся
    /// только у «Слушать», у других — значки с подсказками.
    pub(super) fn list_actions<'a>(
        &self,
        key: &ListKey,
        playable: bool,
        download: bool,
    ) -> Element<'a, App> {
        let short = self.head(false).short();
        let listen = widgets::action(
            Kind::Primary,
            Some(Icon::PlayFilled),
            "Слушать",
            playable.then(|| Lib(Message::PlayList(key.clone()))),
        );
        let message = playable.then(|| Lib(Message::ShuffleList(key.clone())));
        let shuffle = if short {
            widgets::with_tooltip(
                widgets::icon_button(Icon::Shuffle, Size::M, false, message),
                "Перемешать",
                tooltip::Position::Top,
            )
        } else {
            widgets::action(Kind::Secondary, Some(Icon::Shuffle), "Перемешать", message)
        };
        let mut actions = row![listen, shuffle]
            .spacing(ACTION_GAP)
            .align_y(Alignment::Center);
        if download && self.can_download() {
            actions = actions.push(super::downloads::download_all(key, playable, short));
        }
        actions.into()
    }

    /// Страница загружается: кнопка «Назад» сразу, скелетон — если ответ
    /// задерживается.
    fn loading_page<'a>(&self, since: Instant, now: Instant, turn: f32) -> Element<'a, App> {
        if elapsed(since, now) < SKELETON_AFTER {
            return self.back_alone().into();
        }
        column![
            self.back_alone(),
            super::skeleton(self.head(true), self.panel_width, turn)
        ]
        .into()
    }

    fn failed_page<'a>(&self, title: &'a str, failure: &Failure) -> Element<'a, App> {
        column![
            self.back_alone(),
            failure_block(title, failure, Some(Lib(Message::RetryPage))),
        ]
        .into()
    }

    /// Кнопка «Назад» там же, где она стоит на готовой странице.
    fn back_alone<'a>(&self) -> iced::widget::Container<'a, App> {
        container(back_row()).padding(Padding {
            top: LIST_TOP,
            left: page_side(self.panel_width) - CARD_PAD,
            ..Padding::ZERO
        })
    }
}

/// Кнопка «Назад» с отступами, высотой [`BACK`].
fn back_row<'a>() -> Element<'a, App> {
    container(widgets::with_tooltip(
        widgets::icon_button(Icon::Back, Size::M, false, Some(Lib(Message::Back))),
        "Назад",
        tooltip::Position::Right,
    ))
    .height(BACK)
    .padding(Padding::default().top(TOP_PAD - BACK_LIFT))
    .into()
}

/// Заголовок блока и ссылка справа («Все треки»).
fn section_title<'a>(title: &'a str, link: Option<(&'a str, App)>) -> Element<'a, App> {
    let mut line = row![
        theme::line(title, Style::Title, theme::text_primary()),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);
    if let Some((caption, message)) = link {
        line = line.push(widgets::more_link(caption, message));
    }
    container(line)
        .height(SECTION_TITLE)
        .center_y(SECTION_TITLE)
        .into()
}

/// Круглая кнопка Play стороной `side`; без сообщения — недоступна.
fn play_fab<'a>(side: f32, message: Option<App>) -> Element<'a, App> {
    let enabled = message.is_some();
    let color = if enabled {
        theme::on_accent()
    } else {
        theme::text_disabled()
    };
    let play = button(center(icon(Icon::PlayFilled, side * 0.5, color)))
        .width(side)
        .height(side)
        .padding(0)
        .style(|_, status| button::Style {
            background: Some(
                match status {
                    button::Status::Hovered => theme::accent_hover(),
                    button::Status::Pressed => theme::accent_pressed(),
                    button::Status::Disabled => theme::surface_3(),
                    button::Status::Active => theme::accent_fill(),
                }
                .into(),
            ),
            border: Border::default().rounded(widgets::ROUND),
            ..button::Style::default()
        })
        .on_press_maybe(message);
    widgets::with_tooltip(play, "Слушать", tooltip::Position::Top)
}

/// Что написать, когда поиск ничего не нашёл.
pub(super) fn empty_search_text(query: &str, tab: SearchKind) -> String {
    match tab {
        SearchKind::All => format!("По запросу «{query}» ничего не найдено."),
        _ => format!("По запросу «{query}» нет: {}.", tab.title().to_lowercase()),
    }
}

/// Ряд `row` сетки: карточки `columns` штук шириной `side`.
fn cards_row<'a, T>(
    row: usize,
    columns: usize,
    side: f32,
    items: &'a [T],
    card: impl Fn(&'a T) -> Element<'a, App>,
) -> Element<'a, App> {
    let start = row.saturating_mul(columns);
    let cards = items
        .iter()
        .skip(start)
        .take(columns)
        .map(card)
        .collect::<Vec<_>>();
    let _ = side;
    iced::widget::Row::with_children(cards)
        .spacing(GRID_GAP)
        .into()
}

/// Ряд сетки с догрузкой: `None` — ряд за последней карточкой (место для
/// строки «Загружаем ещё»).
fn paged_cards_row<'a, T>(
    row: usize,
    columns: usize,
    side: f32,
    items: &'a [T],
    card: impl Fn(&'a T) -> Element<'a, App>,
) -> Option<Element<'a, App>> {
    (row.saturating_mul(columns) < items.len()).then(|| cards_row(row, columns, side, items, card))
}

/// Форма обложки в карточке: у исполнителя круг.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Square,
    Round,
}

/// Карточка шириной `side` вместе с полями: обложка `art`, название, подпись.
/// Щелчок открывает страницу, кнопка Play при наведении — сразу включает.
fn card<'a>(
    art: CoverArt<'_>,
    shape: Shape,
    side: f32,
    title: String,
    subtitle: impl Into<Element<'a, App>>,
    open: Target,
) -> Element<'a, App> {
    let side = (side - 2.0 * CARD_PAD).max(1.0);
    let radius = match shape {
        Shape::Square => CARD_RADIUS,
        Shape::Round => side / 2.0,
    };
    let base = column![
        widgets::cover(art, side, radius),
        Space::new().height(10),
        theme::line(title, Style::BodyStrong, theme::text_primary()),
        subtitle.into(),
    ]
    .width(side)
    .clip(true);
    // На круглой обложке угла нет: кнопка посередине.
    let align = match shape {
        Shape::Square => Alignment::End,
        Shape::Round => Alignment::Center,
    };
    let overlay = container(play_fab(36.0, Some(Lib(Message::PlayCard(open.clone())))))
        .width(side)
        .height(side)
        .padding(8)
        .align_x(align)
        .align_y(align);
    let plate = anim::hover_fill(
        container(anim::hover_reveal(base, column![overlay].width(side))).padding(CARD_PAD),
        theme::clear(theme::surface_2()),
        theme::surface_2(),
        HEADER_RADIUS,
    )
    .pressed(theme::surface_3());
    mouse_area(plate)
        .interaction(mouse::Interaction::Pointer)
        .on_press(Lib(Message::Open(open)))
        .into()
}

/// Подпись альбома: вид (кроме обычного), год и исполнители.
pub(super) fn album_note(album: &AlbumCard, artists: &[ArtistRef]) -> String {
    let mut parts = Vec::new();
    if album.kind != AlbumKind::Album {
        parts.push(album.kind.title().to_owned());
    }
    if let Some(year) = album.year {
        parts.push(year.to_string());
    }
    if !artists.is_empty() {
        parts.push(api::artists_text(artists));
    }
    parts.join(" · ")
}

fn album_card<'a>(
    library: &Library,
    covers: &'a Covers,
    album: &AlbumCard,
    side: f32,
) -> Element<'a, App> {
    let note = album_note(album, library.album_artists(album));
    card(
        art(covers, Grade::Medium, library.album_cover(album), &album.id),
        Shape::Square,
        side,
        library.album_title(album),
        caption(note),
        Target::Album(album.id.clone()),
    )
}

fn artist_card<'a>(covers: &'a Covers, artist: &'a ArtistCard, side: f32) -> Element<'a, App> {
    card(
        art(
            covers,
            Grade::Medium,
            artist.cover_uri.as_deref(),
            &artist.id,
        ),
        Shape::Round,
        side,
        artist.name.clone(),
        caption(artist_note(artist)),
        Target::Artist(artist.id.clone()),
    )
}

/// Подпись исполнителя: сколько у него треков, если сервис прислал.
pub(super) fn artist_note(artist: &ArtistCard) -> String {
    match artist.tracks {
        Some(tracks) if tracks > 0 => {
            let tracks = usize::try_from(tracks).unwrap_or(usize::MAX);
            format!("{tracks} {}", texts::tracks_word(tracks))
        }
        _ => "Исполнитель".to_owned(),
    }
}

/// Исполнитель из топа месяца: место, сдвиг и сколько слушали
/// («1 ▲ · 3,5 часа»).
fn top_artist_card<'a>(covers: &'a Covers, top: &'a TopArtist, side: f32) -> Element<'a, App> {
    let mut line = row![].spacing(4).align_y(Alignment::Center);
    if let Some(position) = top.position {
        line = line.push(theme::line(
            position.to_string(),
            Style::CaptionStrong,
            theme::text_primary(),
        ));
    }
    let (mark, color, hint) = match top.trend {
        Some(Trend::Up) => (Icon::TrendUp, theme::growth(), "Поднялся в топе"),
        Some(Trend::Down) => (Icon::TrendDown, theme::error(), "Опустился в топе"),
        Some(Trend::New) => (Icon::TrendNew, theme::accent_text(), "Новый в топе"),
        Some(Trend::Same) | None => (
            Icon::TrendSame,
            theme::text_tertiary(),
            "Место не изменилось",
        ),
    };
    if top.trend.is_some() {
        line = line.push(widgets::with_tooltip(
            icon(mark, 10.0, color),
            hint,
            tooltip::Position::Top,
        ));
    }
    if let Some(listened) = texts::listened(top.listened) {
        let time = theme::line(
            format!("· {listened}"),
            Style::Secondary,
            theme::text_secondary(),
        );
        line = line.push(time);
    }
    let artist = &top.card;
    card(
        art(
            covers,
            Grade::Medium,
            artist.cover_uri.as_deref(),
            &artist.id,
        ),
        Shape::Round,
        side,
        artist.name.clone(),
        container(line).height(18).center_y(18),
        Target::Artist(artist.id.clone()),
    )
}

/// Плейлист «Собираем для вас»: описание в две строки вместо автора.
fn personal_card<'a>(
    covers: &'a Covers,
    playlist: &'a PlaylistCard,
    side: f32,
) -> Element<'a, App> {
    let Some(note) = &playlist.note else {
        return playlist_card(covers, playlist, side);
    };
    let seed = format!("{}:{}", playlist.owner, playlist.kind);
    card(
        art(covers, Grade::Medium, playlist.cover_uri.as_deref(), &seed),
        Shape::Square,
        side,
        playlist.title.clone(),
        container(theme::label(
            note.clone(),
            Style::Secondary,
            theme::text_secondary(),
        ))
        .height(18.0 + NOTE_LINE)
        .clip(true),
        Target::Playlist {
            owner: playlist.owner.clone(),
            kind: playlist.kind.clone(),
        },
    )
}

/// Обычная подпись под карточкой.
fn caption<'a>(text: String) -> Element<'a, App> {
    theme::line(text, Style::Secondary, theme::text_secondary()).into()
}

/// Подпись плейлиста: описание или владелец, затем число треков.
pub(super) fn playlist_note(playlist: &PlaylistCard) -> String {
    let mut parts = Vec::new();
    if let Some(note) = &playlist.note {
        parts.push(note.clone());
    }
    if let Some(owner) = playlist.owner_name.as_ref().filter(|_| parts.is_empty()) {
        parts.push(owner.clone());
    }
    if let Some(count) = playlist.track_count {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        parts.push(format!("{count} {}", texts::tracks_word(count)));
    }
    parts.join(" · ")
}

fn playlist_card<'a>(
    covers: &'a Covers,
    playlist: &'a PlaylistCard,
    side: f32,
) -> Element<'a, App> {
    let seed = format!("{}:{}", playlist.owner, playlist.kind);
    card(
        art(covers, Grade::Medium, playlist.cover_uri.as_deref(), &seed),
        Shape::Square,
        side,
        playlist.title.clone(),
        caption(playlist_note(playlist)),
        Target::Playlist {
            owner: playlist.owner.clone(),
            kind: playlist.kind.clone(),
        },
    )
}

fn loading_grid<'a>(since: Instant, now: Instant, turn: f32) -> Element<'a, App> {
    if elapsed(since, now) < SKELETON_AFTER {
        return Space::new().into();
    }
    center(widgets::waiting("Загружаем…".to_owned(), turn)).into()
}

/// Блок ошибки: без сети — свой значок и текст, «не найдено» — без
/// повтора.
fn failure_block<'a>(title: &str, failure: &Failure, retry: Option<App>) -> Element<'a, App> {
    let (badge, text) = if failure.kind == FailureKind::Offline {
        (
            Icon::Offline,
            "Нет соединения с сервером. Проверьте интернет или прокси и попробуйте ещё раз."
                .to_owned(),
        )
    } else {
        (Icon::Error, sentence(&failure.text))
    };
    let gone = failure.text.starts_with("не найдено") || failure.text.starts_with("нет доступа");
    let action = match retry.filter(|_| !gone) {
        Some(retry) => widgets::action(Kind::Primary, Some(Icon::Retry), "Повторить", Some(retry)),
        None => widgets::action(
            Kind::Secondary,
            Some(Icon::Back),
            "Назад",
            Some(Lib(Message::Back)),
        ),
    };
    super::state_block(
        widgets::badge(badge, theme::error(), theme::error_soft()),
        title.to_owned(),
        text,
        action,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_ignore_nonsense() {
        assert_eq!(rows_at(f32::NAN, ROW), 0);
        assert_eq!(rows_at(-100.0, ROW), 0);
        assert_eq!(rows_at(100.0, 0.0), 0);
        assert_eq!(rows_at(ROW * 3.5, ROW), 3);
    }

    fn all_sample(tracks: usize, albums: usize, best: bool) -> AllFound {
        let track = |index: usize| Track {
            id: index.to_string(),
            title: None,
            version: None,
            artists: Vec::new(),
            album_id: None,
            album_title: None,
            duration: None,
            available: true,
            cover_uri: None,
            warning: api::Warning::None,
            loudness: None,
            lyrics: None,
        };
        let album = |index: usize| AlbumCard {
            id: index.to_string(),
            title: "Альбом".to_owned(),
            version: None,
            year: None,
            kind: AlbumKind::Album,
            artists: Vec::new(),
            cover_uri: None,
            track_count: None,
            available: true,
        };
        AllFound {
            best: best.then(|| {
                Best::Artist(ArtistCard {
                    id: "1".to_owned(),
                    name: "Исполнитель".to_owned(),
                    cover_uri: None,
                    tracks: None,
                    albums: None,
                })
            }),
            tracks: std::sync::Arc::new((0..tracks).map(track).collect()),
            albums: (0..albums).map(album).collect(),
            ..AllFound::default()
        }
    }

    #[test]
    fn all_shows_five_tracks_and_one_row_of_cards() {
        let all = all_sample(20, 10, true);
        let counts = all_counts(&all, 5);
        assert_eq!(counts.tracks, ALL_TRACKS);
        assert_eq!(counts.albums, 5, "один ряд сетки");
        assert_eq!(counts.artists, 0);
        assert!(counts.best);
        // Мало данных — показываем сколько есть.
        let few = all_counts(&all_sample(2, 3, false), 5);
        assert_eq!((few.tracks, few.albums, few.best), (2, 3, false));
    }

    #[test]
    fn all_top_adds_up_blocks_and_gaps() {
        let counts = all_counts(&all_sample(20, 10, true), 5);
        let card_row = 200.0;
        let best = SECTION_TITLE + TITLE_GAP + BEST_CARD;
        let tracks = SECTION_TITLE + TITLE_GAP + span_of(ALL_TRACKS, ROW);
        let albums = SECTION_TITLE + TITLE_GAP + card_row;
        let expected = best + tracks + albums + 2.0 * SECTION_GAP;
        assert!((all_top(counts, false, card_row) - expected).abs() < 0.01);
        assert!(
            (all_top(counts, true, card_row) - expected - SEARCH_NOTE).abs() < 0.01,
            "подпись об исправлении добавляет свою высоту"
        );
        // Один блок — без промежутков; пусто — ноль.
        let only = all_counts(&all_sample(0, 0, true), 5);
        assert!((all_top(only, false, card_row) - best).abs() < 0.01);
        let nothing = all_counts(&all_sample(0, 0, false), 5);
        assert_eq!(all_top(nothing, false, card_row), 0.0);
    }

    #[test]
    fn empty_search_text_names_the_tab() {
        assert_eq!(
            empty_search_text("тест", SearchKind::All),
            "По запросу «тест» ничего не найдено."
        );
        assert_eq!(
            empty_search_text("тест", SearchKind::Albums),
            "По запросу «тест» нет: альбомы."
        );
    }

    #[test]
    fn grid_fits_any_width() {
        for width in [0.0, 1.0, 400.0, 728.0, 1048.0, 4000.0, f32::NAN] {
            let (columns, side) = grid(width);
            assert!((2..=MAX_COLUMNS).contains(&columns), "{width}: {columns}");
            assert!(side >= 1.0 || side.is_nan(), "{width}: {side}");
        }
        // Окно 1280 с развёрнутым меню: шесть колонок, как на макете.
        assert_eq!(grid(1280.0 - super::super::SIDEBAR - 1.0).0, 6);
        assert_eq!(grid_rows(11, 5), 3);
        assert_eq!(grid_rows(3, 0), 3);
    }

    #[test]
    fn head_shrinks_with_the_page() {
        let wide = Head::at(1040.0, 668.0, false);
        assert_eq!((wide.cover, wide.title), (184.0, Style::Hero));
        assert!(!wide.short());
        // Низкое окно, открытая очередь, самая узкая страница.
        let low = Head::at(720.0, 468.0, false);
        let queue = Head::at(600.0, 468.0, false);
        let tight = Head::at(340.0, 468.0, false);
        assert!(wide.height > low.height);
        assert!(low.height >= queue.height && queue.height > tight.height);
        assert!(queue.short() && tight.short());
        // Строка с автором добавляет высоту, но обложку не меняет.
        let byline = Head::at(1040.0, 668.0, true);
        assert!(byline.height >= wide.height);
        assert_eq!(byline.cover, wide.cover);
        // Длинное название набираем мельче, короткое — крупно.
        assert_eq!(wide.title_style("Депо"), Style::Hero);
        assert_eq!(
            wide.title_style("Письмо, которое мы так и не отправили"),
            Style::Display
        );
    }
}
