//! Меню трека: правый щелчок по строке, кнопка «…» в строке и в плеере.
//!
//! Состав меню собирает чистая функция по фактам о треке ([`main_entries`]),
//! поэтому видимость пунктов проверяется тестами. Положение и высоту карточки
//! считает [`frame`]: меню целиком помещается в окно, а если не влезает — его
//! пункты прокручиваются внутри карточки.
//!
//! Из меню открываются диалоги: «Добавить в плейлист», «Текст песни» (трек не
//! играет), «О треке». Запись в аккаунт (плейлисты, «Не нравится») — только
//! по нажатию пользователя. Очередь меняют «Играть следующим» и «В конец
//! очереди» (логика вставки — в `ui::queue`).

use std::collections::HashSet;
use std::sync::Arc;

use iced::animation::Animation;
use iced::time::Instant;
use iced::widget::{
    Space, button, column, container, mouse_area, opaque, row, scrollable, text_input,
};
use iced::{Alignment, Border, Element, Length, Padding, Point, Size, Task};

use super::lyrics as lyrics_panel;
use super::pages::{Load, Page as ScreenPage, Target};
use super::{
    App, Effect, Lib, Library, Message, PluginMsg, Section, WaveMsg, downloads, offline, plugins,
};
use crate::api::{self, Added, PlaylistCard, Track, TrackDetails};
use crate::lyrics::{LyricsError, Outcome};
use crate::plugins::copy_name;
use crate::plugins::restored::own_track;
use crate::texts::{plural, sentence};
use crate::ui::covers::{Art, Covers, Grade};
use crate::ui::icons::{Icon, icon, spinner};
use crate::ui::queue::{ListKey, Queue};
use crate::ui::theme::{self, Style};
use crate::ui::widgets::{self, CoverArt, Kind, Size as ButtonSize};
use crate::ui::{Failure, FailureKind, anim, scroll};

/// Карточка меню: ширина, высота пункта, поля, строка с названием трека,
/// разделитель (отступы 6 + линия 1 + 6).
pub(super) const MENU_WIDTH: f32 = 288.0;
const MENU_ITEM: f32 = 34.0;
const MENU_PAD: f32 = 8.0;
const MENU_TITLE: f32 = 60.0;
const MENU_SEPARATOR: f32 = 13.0;
/// Скругление пункта.
const MENU_ITEM_RADIUS: f32 = 9.0;
/// Отступ меню и диалогов от края окна.
const EDGE: f32 = 8.0;
/// Ширина диалогов.
const DIALOG_WIDTH: f32 = 520.0;
/// Высота строки плейлиста в диалоге и сколько строк показываем сразу.
const PLAYLIST_ROW: f32 = 52.0;
const PLAYLIST_ROWS: f32 = 6.0;
/// Всё в диалоге, кроме списка или текста, по высоте (поля, заголовок, поле
/// ввода, кнопки) — по ним список ужимается в низком окне.
const PLAYLIST_CHROME: f32 = 190.0;
const LYRICS_CHROME: f32 = 170.0;
const ABOUT_CHROME: f32 = 230.0;
/// Самое большое окно со списком или текстом по высоте.
const LYRICS_MAX: f32 = 420.0;
const ABOUT_MAX: f32 = 300.0;
/// Высота строки в окне «О треке» с промежутком.
const ABOUT_ROW: f32 = 30.0;
/// Название нового плейлиста: самое длинное, знаков.
const PLAYLIST_NAME_MAX: usize = 100;
const NAME_ID: &str = "new-playlist-name";
/// Страница для сообщений о проблемах.
const REPORT_URL: &str = "https://github.com/welcomeforalone/plastinka-yamusic-rust/issues/new";
/// Сообщение ведомому «Слушать вместе».
const FOLLOWER_TOAST: &str = "Очередью управляет ведущее устройство";

// ---------------------------------------------------------------- состояние

/// Страница меню: основная или «Поделиться».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Main,
    Share,
}

/// Открытое меню трека.
pub(super) struct Menu {
    pub track: Track,
    at: Point,
    reveal: Animation<bool>,
    /// Строка списка, из которой открыли (у кнопки в плеере — `None`): у
    /// строки видна кнопка «…», пока меню открыто.
    origin: Option<(ListKey, usize)>,
    page: Page,
}

/// Что показано в диалоге.
pub(super) enum Dialog {
    Playlist(Box<PlaylistDialog>),
    Lyrics(LyricsDialog),
    About(AboutDialog),
}

pub(super) struct PlaylistDialog {
    track: Track,
    serial: u64,
    load: PlaylistLoad,
    /// Поле «Новый плейлист».
    name: String,
    /// Идёт запись в плейлист: его `kind` или «new».
    busy: Option<String>,
}

enum PlaylistLoad {
    Loading,
    Ready(Vec<PlaylistCard>),
    Failed(String),
}

pub(super) struct LyricsDialog {
    track: Track,
    serial: u64,
    load: LyricsLoad,
}

enum LyricsLoad {
    Loading,
    Ready(Outcome),
    Failed(String),
}

pub(super) struct AboutDialog {
    track: Track,
    serial: u64,
    details: DetailsLoad,
}

enum DetailsLoad {
    Loading,
    Ready(TrackDetails),
    Failed(String),
}

/// Загружен ли список «Не нравится» аккаунта.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dislikes {
    Idle,
    Loading,
    Ready,
}

/// Что окно помнит про меню трека, кроме самого меню.
pub(super) struct State {
    pub(super) dialog: Option<Dialog>,
    /// Номер диалога: ответы прежних диалогов отбрасываются.
    serial: u64,
    dislikes: Dislikes,
    /// Треки из «Не нравится» (номера без `:альбом`): подпись пункта.
    disliked: HashSet<String>,
    /// Треки, которые за этот сеанс поставили в очередь вручную: Slopless их
    /// не пропускает, как и включённые вручную.
    pub(super) queued: HashSet<String>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            dialog: None,
            serial: 0,
            dislikes: Dislikes::Idle,
            disliked: HashSet::new(),
            queued: HashSet::new(),
        }
    }
}

/// Пункты меню, которые обрабатывает это окно.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Like,
    Wave,
    /// «Скачать» в офлайн.
    Download,
    /// «Удалить из скачанного».
    Undownload,
    /// «Сохранить файлом».
    SaveFile,
    PlayNext,
    Enqueue,
    Dislike,
    AddToPlaylist,
    Lyrics,
    About,
    Report,
    CopyLink,
    CopyName,
    OpenLink,
}

#[derive(Clone)]
pub enum Msg {
    /// Меню у курсора для строки `index` списка `key`.
    Open(ListKey, usize),
    /// То же для играющего трека (кнопка «…» в плеере).
    OpenPlayer,
    Close,
    Page(Page),
    Do(Action),
    CloseDialog,
    PlaylistsLoaded(u64, Result<Vec<PlaylistCard>, Failure>),
    PlaylistsRetry,
    NewName(String),
    PlaylistAdd(PlaylistCard),
    PlaylistCreate,
    /// Запись в плейлист закончилась: номер диалога, трек, создан ли
    /// плейлист только что, карточка и итог вставки.
    PlaylistDone(u64, Box<Track>, bool, PlaylistOutcome),
    LyricsLoaded(u64, Result<Outcome, LyricsError>),
    LyricsRetry,
    DetailsLoaded(u64, Result<TrackDetails, Failure>),
    DislikesLoaded(Result<HashSet<String>, Failure>),
    /// Ответ на «Не нравится» (`true`) или снятие отметки (`false`).
    DislikeDone(String, bool, Result<(), Failure>),
}

/// Итог записи в плейлист: карточка и вставка или ошибка до карточки.
pub type PlaylistOutcome = Result<(PlaylistCard, Result<Added, Failure>), Failure>;

fn tm(msg: Msg) -> App {
    Lib(Message::TrackMenu(msg))
}

// ------------------------------------------------------------ состав меню

/// Пункты меню.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Slot {
    Like {
        on: bool,
    },
    Wave,
    Download,
    Undownload,
    SaveFile,
    PlayNext,
    Enqueue,
    Dislike {
        on: bool,
    },
    AddToPlaylist,
    Lyrics,
    Share,
    Album,
    Artist,
    About,
    Replace,
    PickFile,
    ClearReplacement,
    Report,
    /// Страница «Поделиться».
    Back,
    CopyLink,
    CopyName,
    OpenLink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Slot(Slot),
    Separator,
}

/// Что известно о треке и окне: по этому строится состав меню.
#[derive(Debug, Clone, Default)]
pub(super) struct Facts {
    pub liked: bool,
    pub disliked: bool,
    /// Трек есть в каталоге (иначе волна и ссылки бессмысленны).
    pub available: bool,
    /// Его можно включить (сам или заменой).
    pub playable: bool,
    /// Можно сохранить файлом.
    pub can_download: bool,
    /// Можно скачать в офлайн.
    pub can_offline: bool,
    /// Уже скачан.
    pub downloaded: bool,
    /// Без сети: пункты, которым нужен сервис, скрыты.
    pub no_net: bool,
    /// Копия только из «прослушанного».
    pub played_only: bool,
    pub album: bool,
    pub artist: bool,
    /// Номер трека настоящий (не загруженный файл): плейлисты, «Не нравится».
    pub numeric: bool,
    /// У трека есть ссылка на сайт музыки.
    pub link: bool,
    pub censor: bool,
    pub replaced: bool,
}

/// Состав основной страницы меню.
pub(super) fn main_entries(f: &Facts) -> Vec<Entry> {
    let mut slots = vec![Slot::Like { on: f.liked }];
    let mut add = |show: bool, slot: Slot| {
        if show {
            slots.push(slot);
        }
    };
    add(f.available && f.numeric, Slot::Wave);
    add(f.downloaded, Slot::Undownload);
    add(
        (!f.downloaded || f.played_only) && f.can_offline && f.playable,
        Slot::Download,
    );
    add(f.can_download, Slot::SaveFile);
    add(f.playable, Slot::PlayNext);
    add(f.playable, Slot::Enqueue);
    add(f.numeric, Slot::Dislike { on: f.disliked });
    add(f.numeric, Slot::AddToPlaylist);
    add(f.available, Slot::Lyrics);
    add(true, Slot::Share);
    add(f.album, Slot::Album);
    add(f.artist, Slot::Artist);
    add(true, Slot::About);
    if f.no_net {
        slots.retain(|slot| {
            !matches!(
                slot,
                Slot::Wave
                    | Slot::Dislike { .. }
                    | Slot::AddToPlaylist
                    | Slot::Lyrics
                    | Slot::About
            )
        });
    }
    let mut entries: Vec<Entry> = slots.into_iter().map(Entry::Slot).collect();
    // Замена ищется в каталоге: без сети её не подобрать.
    if f.censor && !f.no_net {
        entries.push(Entry::Separator);
        entries.push(Entry::Slot(Slot::Replace));
        entries.push(Entry::Slot(Slot::PickFile));
        if f.replaced {
            entries.push(Entry::Slot(Slot::ClearReplacement));
        }
    }
    entries.push(Entry::Separator);
    entries.push(Entry::Slot(Slot::Report));
    entries
}

/// Состав страницы «Поделиться».
pub(super) fn share_entries(f: &Facts) -> Vec<Entry> {
    let mut entries = vec![Entry::Slot(Slot::Back), Entry::Separator];
    if f.link {
        entries.push(Entry::Slot(Slot::CopyLink));
    }
    entries.push(Entry::Slot(Slot::CopyName));
    if f.link {
        entries.push(Entry::Slot(Slot::OpenLink));
    }
    entries
}

/// Высота пунктов подряд.
pub(super) fn entries_height(entries: &[Entry]) -> f32 {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Slot(_) => MENU_ITEM,
            Entry::Separator => MENU_SEPARATOR,
        })
        .sum()
}

/// Где стоит карточка меню и какой она высоты.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub x: f32,
    pub y: f32,
    pub height: f32,
}

impl Frame {
    /// Кнопка плеера остаётся видна даже в низком окне. Высота списка
    /// ограничена сверху, а нижняя кромка не прыгает при смене страницы.
    fn above_player(at: Point, content: f32, window: Size) -> Self {
        let bottom = window.height - super::PLAYER_HEIGHT - EDGE;
        let height = content.min((bottom - EDGE).max(MENU_TITLE + MENU_ITEM + 2.0 * MENU_PAD));
        let x = (at.x - MENU_WIDTH / 2.0)
            .min(window.width - MENU_WIDTH - EDGE)
            .max(EDGE);
        Self {
            x,
            y: (bottom - height).max(EDGE),
            height,
        }
    }

    fn slide(self, at: Point, motion: f32) -> f32 {
        let distance = 7.0 * (1.0 - motion);
        if at.y >= self.y + self.height / 2.0 {
            distance
        } else {
            -distance
        }
    }
}

/// Положение и высота карточки высотой `content` у курсора `at` в окне
/// `window`: у края окна меню отодвигается внутрь, у нижнего раскрывается
/// вверх; если не помещается ни вниз, ни вверх, прижимается к нижнему краю,
/// а если выше окна — высота ужимается и пункты прокручиваются.
pub(super) fn frame(at: Point, content: f32, window: Size) -> Frame {
    let room = (window.height - 2.0 * EDGE).max(MENU_ITEM);
    let height = content.min(room);
    let x = at.x.min(window.width - MENU_WIDTH - EDGE).max(EDGE);
    let below = window.height - at.y - EDGE;
    let y = if height <= below {
        at.y
    } else if height <= at.y - EDGE {
        at.y - height
    } else {
        window.height - EDGE - height
    };
    let y = y.clamp(EDGE, (window.height - EDGE - height).max(EDGE));
    Frame { x, y, height }
}

/// Высота прокручиваемой части диалога: окно без `chrome`, не больше `max`
/// и не меньше удобного минимума.
pub(super) fn body_height(window: f32, chrome: f32, max: f32) -> f32 {
    (window - chrome - 2.0 * EDGE).clamp(96.0, max)
}

/// Название нового плейлиста: без управляющих знаков и пробелов по краям, не
/// длиннее [`PLAYLIST_NAME_MAX`] знаков.
pub(super) fn playlist_name(text: &str) -> String {
    let clean: String = text.chars().filter(|ch| !ch.is_control()).collect();
    clean.trim().chars().take(PLAYLIST_NAME_MAX).collect()
}

/// Номер трека без `:альбом`.
fn base_id(track: &Track) -> &str {
    track.id.split(':').next().unwrap_or(&track.id)
}

/// Строки окна «О треке»: подпись и значение; чего нет — не показываем.
pub(super) fn about_rows(
    track: &Track,
    details: Option<&TrackDetails>,
) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(album) = &track.album_title {
        rows.push(("Альбом", album.clone()));
    }
    if let Some(year) = details.and_then(|details| details.year) {
        rows.push(("Год выхода", year.to_string()));
    }
    if let Some(genre) = details.and_then(|details| details.genre.clone()) {
        rows.push(("Жанр", genre));
    }
    if let Some(label) = details.and_then(|details| details.label.clone()) {
        rows.push(("Лейбл", label));
    }
    if let Some(number) = details.and_then(|details| details.number) {
        rows.push(("Номер в альбоме", number.to_string()));
    }
    if track.duration.is_some() {
        rows.push(("Длительность", track.duration_text()));
    }
    match track.warning {
        api::Warning::Explicit => {
            rows.push(("Содержание", "Есть ненормативная лексика".to_owned()))
        }
        api::Warning::Clean => rows.push(("Содержание", "Цензурная версия".to_owned())),
        api::Warning::None => {}
    }
    rows
}

// ------------------------------------------------------------ окно

impl Library {
    fn menu_facts(&self, track: &Track) -> Facts {
        let shown = self.shown(track);
        // Трека из списка FckCensor в Яндексе нет: в плейлист его не добавить,
        // ссылка на сайт никуда не ведёт.
        let listed = own_track(base_id(track));
        let numeric = !listed && api::plausible_id(base_id(track));
        Facts {
            liked: self.liked.contains(&track.id),
            disliked: self.is_disliked(track),
            available: track.available,
            playable: self.track_playable(track),
            can_download: self.can_download(),
            can_offline: self.can_offline(),
            downloaded: self.is_offline(track),
            no_net: self.net_off,
            played_only: self.is_played_only(track),
            album: shown.album_id.is_some(),
            artist: shown.artists.iter().any(|artist| artist.id.is_some()),
            numeric,
            link: !listed && track.share_url().is_some(),
            censor: self.plugins.fckcensor,
            replaced: self.censor.replacements.tracks.contains_key(&track.id),
        }
    }

    /// Обложки диалогов, пока они открыты: для загрузки.
    pub(super) fn menu_covers(&self) -> Vec<(Grade, &str)> {
        match &self.tm.dialog {
            Some(Dialog::Playlist(dialog)) => match &dialog.load {
                PlaylistLoad::Ready(cards) => cards
                    .iter()
                    .filter_map(|card| card.cover_uri.as_deref())
                    .map(|uri| (Grade::Small, uri))
                    .collect(),
                _ => Vec::new(),
            },
            Some(Dialog::About(dialog)) => self
                .shown(&dialog.track)
                .cover_uri
                .as_deref()
                .map(|uri| (Grade::Medium, uri))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Диалог ждёт загрузки: нужны кадры спиннера.
    pub(super) fn menu_loading(&self) -> bool {
        match &self.tm.dialog {
            Some(Dialog::Playlist(dialog)) => {
                matches!(dialog.load, PlaylistLoad::Loading) || dialog.busy.is_some()
            }
            Some(Dialog::Lyrics(dialog)) => matches!(dialog.load, LyricsLoad::Loading),
            Some(Dialog::About(dialog)) => matches!(dialog.details, DetailsLoad::Loading),
            None => false,
        }
    }

    /// Номер трека в списке «Не нравится»: пометка пункта.
    fn is_disliked(&self, track: &Track) -> bool {
        self.tm.disliked.contains(base_id(track))
    }

    /// Строка списка открыта в меню (кнопка «…» остаётся видна).
    pub(super) fn menu_on_row(&self, key: &ListKey, index: usize) -> bool {
        self.menu
            .as_ref()
            .and_then(|menu| menu.origin.as_ref())
            .is_some_and(|(open, at)| open == key && *at == index)
    }

    pub(super) fn close_track_menu(&mut self) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        if menu.reveal.value() {
            menu.reveal.go_mut(false, Instant::now());
        }
        true
    }

    pub(super) fn menu_transitioning(&self, now: Instant) -> bool {
        // Последний кадр нужен и при паузе, чтобы убрать закрытое меню.
        self.leaving.is_some()
            || self
                .menu
                .as_ref()
                .is_some_and(|menu| !menu.reveal.value() || menu.reveal.is_animating(now))
    }

    pub(super) fn finish_menu_transition(&mut self, now: Instant) {
        if self
            .leaving
            .as_ref()
            .is_some_and(|leaving| leaving.over(now))
        {
            self.leaving = None;
        }
        if self
            .menu
            .as_ref()
            .is_some_and(|menu| !menu.reveal.value() && !menu.reveal.is_animating(now))
        {
            self.menu = None;
        }
    }

    fn open_menu(&mut self, track: Track, origin: Option<(ListKey, usize)>) -> Task<Message> {
        self.menu = Some(Menu {
            track,
            at: self.pointer,
            reveal: anim::popover(false).go(true, Instant::now()),
            origin,
            page: Page::Main,
        });
        self.load_dislikes()
    }

    /// Список «Не нравится» грузится один раз за сеанс, при первом меню.
    fn load_dislikes(&mut self) -> Task<Message> {
        if self.tm.dislikes != Dislikes::Idle {
            return Task::none();
        }
        let Some(http) = self.http.clone() else {
            return Task::none();
        };
        self.tm.dislikes = Dislikes::Loading;
        let token = self.token.clone();
        let uid = self.status.account().uid;
        Task::perform(
            async move {
                api::fetch_disliked_ids(&http, &token.access_token, uid)
                    .await
                    .map(|liked| {
                        liked
                            .ids
                            .into_iter()
                            .map(|id| id.split(':').next().unwrap_or(&id).to_owned())
                            .collect()
                    })
                    .map_err(Failure::from)
            },
            |result| Message::TrackMenu(Msg::DislikesLoaded(result)),
        )
    }

    pub(super) fn track_menu_update(&mut self, msg: Msg) -> (Task<Message>, Option<Effect>) {
        match msg {
            Msg::Open(key, index) => {
                // Повторное нажатие «…» той же строки закрывает меню.
                if self.menu_on_row(&key, index) {
                    self.close_track_menu();
                    return (Task::none(), None);
                }
                let track = self
                    .list_tracks(&key)
                    .and_then(|tracks| tracks.get(index).cloned());
                let Some(track) = track else {
                    return (Task::none(), None);
                };
                self.selected = Some((key.clone(), index));
                (self.open_menu(track, Some((key, index))), None)
            }
            Msg::OpenPlayer => match self.current().cloned() {
                Some(track) => (self.open_menu(track, None), None),
                None => (Task::none(), None),
            },
            Msg::Close => {
                self.close_track_menu();
                (Task::none(), None)
            }
            Msg::Page(page) => {
                if let Some(menu) = &mut self.menu {
                    menu.page = page;
                }
                (Task::none(), None)
            }
            Msg::Do(action) => {
                let Some(menu) = self.menu.take() else {
                    return (Task::none(), None);
                };
                self.menu_action(action, menu.track)
            }
            Msg::CloseDialog => {
                self.close_menu_dialog();
                (Task::none(), None)
            }
            Msg::PlaylistsLoaded(serial, result) => {
                if let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog
                    && dialog.serial == serial
                {
                    match result {
                        Ok(cards) => dialog.load = PlaylistLoad::Ready(cards),
                        Err(failure) if failure.kind == FailureKind::Unauthorized => {
                            return (Task::none(), Some(Effect::Relogin));
                        }
                        Err(failure) => {
                            dialog.load = PlaylistLoad::Failed(sentence(&failure.text));
                        }
                    }
                }
                (Task::none(), None)
            }
            Msg::PlaylistsRetry => {
                let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog else {
                    return (Task::none(), None);
                };
                dialog.load = PlaylistLoad::Loading;
                let serial = dialog.serial;
                (self.playlists_task(serial), None)
            }
            Msg::NewName(text) => {
                if let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog {
                    dialog.name = text.chars().take(PLAYLIST_NAME_MAX).collect();
                }
                (Task::none(), None)
            }
            Msg::PlaylistAdd(card) => self.playlist_add(card),
            Msg::PlaylistCreate => self.playlist_create(),
            Msg::PlaylistDone(serial, track, created, outcome) => {
                self.playlist_done(serial, &track, created, outcome)
            }
            Msg::LyricsLoaded(serial, result) => {
                if let Some(Dialog::Lyrics(dialog)) = &mut self.tm.dialog
                    && dialog.serial == serial
                {
                    match result {
                        Ok(outcome) => dialog.load = LyricsLoad::Ready(outcome),
                        Err(LyricsError::Unauthorized) => {
                            return (Task::none(), Some(Effect::Relogin));
                        }
                        Err(error) => dialog.load = LyricsLoad::Failed(error.to_string()),
                    }
                }
                (Task::none(), None)
            }
            Msg::LyricsRetry => {
                let Some(Dialog::Lyrics(dialog)) = &mut self.tm.dialog else {
                    return (Task::none(), None);
                };
                dialog.load = LyricsLoad::Loading;
                let (track, serial) = (dialog.track.clone(), dialog.serial);
                (self.lyrics_dialog_task(&track, serial), None)
            }
            Msg::DetailsLoaded(serial, result) => {
                if let Some(Dialog::About(dialog)) = &mut self.tm.dialog
                    && dialog.serial == serial
                {
                    match result {
                        Ok(details) => dialog.details = DetailsLoad::Ready(details),
                        Err(failure) if failure.kind == FailureKind::Unauthorized => {
                            return (Task::none(), Some(Effect::Relogin));
                        }
                        // Строки из данных трека остаются; о сбое — одна строка.
                        Err(failure) => dialog.details = DetailsLoad::Failed(failure.text),
                    }
                }
                (Task::none(), None)
            }
            Msg::DislikesLoaded(result) => {
                match result {
                    Ok(ids) => {
                        self.tm.disliked.extend(ids);
                        self.tm.dislikes = Dislikes::Ready;
                    }
                    // Не вышло: при следующем меню попробуем ещё раз.
                    Err(_) => self.tm.dislikes = Dislikes::Idle,
                }
                (Task::none(), None)
            }
            Msg::DislikeDone(id, added, result) => {
                let effect = match result {
                    Ok(()) => None,
                    Err(failure) => {
                        // Сервер не принял: пометка возвращается как была.
                        if added {
                            self.tm.disliked.remove(&id);
                        } else {
                            self.tm.disliked.insert(id);
                        }
                        if failure.kind == FailureKind::Unauthorized {
                            Some(Effect::Relogin)
                        } else {
                            let what = if added {
                                "поставить «Не нравится»"
                            } else {
                                "снять «Не нравится»"
                            };
                            Some(Effect::Toast(sentence(&format!(
                                "Не удалось {what}: {}",
                                failure.text
                            ))))
                        }
                    }
                };
                (Task::none(), effect)
            }
        }
    }

    /// Пункт меню выбран; меню уже закрыто.
    fn menu_action(&mut self, action: Action, track: Track) -> (Task<Message>, Option<Effect>) {
        match action {
            Action::Like => self.toggle_like(track),
            Action::Download => self.offline_update(offline::Msg::Download(track)),
            Action::Undownload => self.offline_update(offline::Msg::Remove(track)),
            Action::SaveFile => self.download_update(downloads::Msg::Track(track)),
            Action::Wave => {
                if self.together_follower() {
                    return (Task::none(), Some(Effect::Toast(FOLLOWER_TOAST.to_owned())));
                }
                let (task, effect) = self.wave_start_track(&track);
                if effect.is_some() {
                    return (task, effect);
                }
                // Волна показывается на своём экране.
                (
                    Task::batch([task, Task::done(Message::Nav(Section::Wave))]),
                    None,
                )
            }
            Action::PlayNext => self.menu_enqueue(track, true),
            Action::Enqueue => self.menu_enqueue(track, false),
            Action::Dislike => self.menu_dislike(track),
            Action::AddToPlaylist => {
                self.tm.serial = self.tm.serial.wrapping_add(1);
                let serial = self.tm.serial;
                self.tm.dialog = Some(Dialog::Playlist(Box::new(PlaylistDialog {
                    track,
                    serial,
                    load: PlaylistLoad::Loading,
                    name: String::new(),
                    busy: None,
                })));
                (self.playlists_task(serial), None)
            }
            Action::Lyrics => self.menu_lyrics(track),
            Action::About => {
                self.tm.serial = self.tm.serial.wrapping_add(1);
                let serial = self.tm.serial;
                let id = track.id.clone();
                let mut details = DetailsLoad::Loading;
                let task = match self.http.clone() {
                    Some(http) => {
                        let token = self.token.clone();
                        Task::perform(
                            async move {
                                api::fetch_track_details(&http, &token.access_token, &id)
                                    .await
                                    .map_err(Failure::from)
                            },
                            move |result| Message::TrackMenu(Msg::DetailsLoaded(serial, result)),
                        )
                    }
                    None => {
                        details = DetailsLoad::Failed("Нет сетевого соединения".to_owned());
                        Task::none()
                    }
                };
                self.tm.dialog = Some(Dialog::About(AboutDialog {
                    track,
                    serial,
                    details,
                }));
                (task, None)
            }
            Action::Report => (Task::none(), open_in_browser(REPORT_URL)),
            Action::CopyLink => match track.share_url() {
                Some(url) => (
                    iced::clipboard::write(url),
                    Some(Effect::Toast("Ссылка скопирована".to_owned())),
                ),
                None => (Task::none(), None),
            },
            Action::CopyName => {
                let shown = self.shown(&track);
                // Плагин CopyTrackName задаёт формат; без него — «Исполнитель — Название».
                let format = if self.plugins.copy_name {
                    self.plugins.copy_format.as_str()
                } else {
                    copy_name::DEFAULT_FORMAT
                };
                let text = copy_name::format(format, shown);
                (
                    iced::clipboard::write(text.clone()),
                    Some(Effect::Toast(format!("Скопировано: {text}"))),
                )
            }
            Action::OpenLink => match track.share_url() {
                Some(url) => (Task::none(), open_in_browser(&url)),
                None => (Task::none(), None),
            },
        }
    }

    // ------------------------------------------------------ очередь

    /// «Играть следующим» (`next`) и «Добавить в конец очереди». Текущий
    /// трек не перезапускается. Очередь пуста или всё доиграно — трек
    /// включается. Ведомый «Слушать вместе» очередью не управляет.
    pub(super) fn menu_enqueue(
        &mut self,
        track: Track,
        next: bool,
    ) -> (Task<Message>, Option<Effect>) {
        if self.together_follower() {
            return (Task::none(), Some(Effect::Toast(FOLLOWER_TOAST.to_owned())));
        }
        if !self.track_playable(&track) {
            let toast = "Этот трек сейчас нельзя включить".to_owned();
            return (Task::none(), Some(Effect::Toast(toast)));
        }
        let toast = if next {
            "Играет следующим"
        } else {
            "Добавлено в конец очереди"
        };
        if self.queue.is_none() {
            // Очереди нет: трек просто включается, очередь — из него одного.
            self.queue = Some(Queue::new(
                ListKey::Detached,
                Arc::new(vec![track.clone()]),
                0,
            ));
            self.wave.source = "Очередь".to_owned();
            self.play_context = api::HistoryContext::Other("Очередь".to_owned());
            self.chosen = Some(track.id.clone());
            self.player.skipped = 0;
            return (Task::none(), self.start(0, 0.0));
        }
        self.tm.queued.insert(track.id.clone());
        let in_wave = self.in_wave();
        // В волне нет ни перемешивания, ни повтора списка.
        let shuffle = self.player.shuffle && !in_wave;
        let censor = self.plugins.fckcensor.then_some(&self.censor);
        let relinks = &self.relinks;
        let playable = |candidate: &Track| plugins::playable(censor, relinks, candidate);
        let Some(queue) = self.queue.as_mut() else {
            return (Task::none(), None);
        };
        let at = if next {
            queue.insert_next(track.clone(), shuffle, &mut self.rng, &playable)
        } else {
            queue.insert_last(track.clone(), shuffle, &mut self.rng, &playable)
        };
        queue.key = queue.key.after_insert();
        if in_wave {
            self.wave_inserted(at, &track);
        }
        // Всё доиграно и ничего не звучит: вставленный трек запускается.
        let idle = !self.player.loaded && !self.player.restored && !self.player.playing;
        if idle {
            // Включён вручную: Slopless его не пропустит.
            self.chosen = Some(track.id.clone());
            self.player.skipped = 0;
            return (Task::none(), self.start(at, 0.0));
        }
        (Task::none(), Some(Effect::Toast(toast.to_owned())))
    }

    // ------------------------------------------------------ «Не нравится»

    /// «Не нравится» или снятие отметки. В «Моей волне» для играющего трека —
    /// кнопка волны (пропуск, запись, следующий трек). Иначе: запись в
    /// аккаунт, снятие «Нравится» и пропуск, если трек играет. Запись в
    /// аккаунт — по явному нажатию пользователя.
    pub(super) fn menu_dislike(&mut self, track: Track) -> (Task<Message>, Option<Effect>) {
        let id = base_id(&track).to_owned();
        if own_track(&id) {
            let toast = Effect::Toast(sentence("этого трека нет в Яндекс Музыке"));
            return (Task::none(), Some(toast));
        }
        let Some(http) = self.http.clone() else {
            let toast = Effect::Toast(sentence("не удалось подготовить сетевое соединение"));
            return (Task::none(), Some(toast));
        };
        let token = self.token.clone();
        let uid = self.status.account().uid;
        let ids = vec![id.clone()];
        if self.tm.disliked.contains(&id) {
            self.tm.disliked.remove(&id);
            let done = id.clone();
            let task = Task::perform(
                async move {
                    api::remove_disliked_tracks(&http, &token.access_token, uid, &ids)
                        .await
                        .map_err(Failure::from)
                },
                move |result| Message::TrackMenu(Msg::DislikeDone(done.clone(), false, result)),
            );
            let toast = Effect::Toast("Отметка «Не нравится» снята".to_owned());
            return (task, Some(toast));
        }
        let is_current = self.current().is_some_and(|current| current.id == track.id);
        self.tm.disliked.insert(id.clone());
        if is_current && self.in_wave() {
            // Кнопка волны делает всё сама, ведомому она уходит ведущему.
            return (Task::done(Message::Wave(WaveMsg::Dislike)), None);
        }
        // Сервер сам снимает «Нравится» при «Не нравится».
        if self.liked.contains(&track.id) {
            self.set_liked(&track, false);
        }
        let done = id;
        let task = Task::perform(
            async move {
                api::add_disliked_tracks(&http, &token.access_token, uid, &ids)
                    .await
                    .map_err(Failure::from)
            },
            move |result| Message::TrackMenu(Msg::DislikeDone(done.clone(), true, result)),
        );
        // Играющему треку включается следующий; у ведомого очередь чужая.
        let effect = if is_current && !self.together_follower() {
            let index = self.queue.as_ref().map_or(0, |queue| queue.current);
            self.player.skipped = 0;
            self.step(index, true)
        } else {
            None
        };
        let toast = Effect::Toast("Отмечено «Не нравится»".to_owned());
        (task, effect.or(Some(toast)))
    }

    // ------------------------------------------------------ текст песни

    fn menu_lyrics(&mut self, track: Track) -> (Task<Message>, Option<Effect>) {
        let playing = self.current().is_some_and(|current| current.id == track.id);
        if playing {
            // Играет сейчас: открываем боковую панель. В полноэкранном
            // плеере текст и так на виду.
            if !self.lyrics_open() && !self.fullscreen.value() {
                return self.lyrics_msg(lyrics_panel::Msg::Toggle);
            }
            return (Task::none(), None);
        }
        self.tm.serial = self.tm.serial.wrapping_add(1);
        let serial = self.tm.serial;
        let task = self.lyrics_dialog_task(&track, serial);
        self.tm.dialog = Some(Dialog::Lyrics(LyricsDialog {
            track,
            serial,
            load: LyricsLoad::Loading,
        }));
        (task, None)
    }

    fn lyrics_dialog_task(&mut self, track: &Track, serial: u64) -> Task<Message> {
        let task = self.lyrics_task_for(track, move |result| {
            Message::TrackMenu(Msg::LyricsLoaded(serial, result))
        });
        match task {
            Some(task) => task,
            None => {
                if let Some(Dialog::Lyrics(dialog)) = &mut self.tm.dialog {
                    dialog.load = LyricsLoad::Failed("Нет сетевого соединения".to_owned());
                }
                Task::none()
            }
        }
    }

    // ------------------------------------------------------ плейлисты

    fn playlists_task(&mut self, serial: u64) -> Task<Message> {
        let Some(http) = self.http.clone() else {
            if let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog {
                dialog.load = PlaylistLoad::Failed("Нет сетевого соединения".to_owned());
            }
            return Task::none();
        };
        let token = self.token.clone();
        let uid = self.status.account().uid;
        Task::perform(
            async move {
                api::fetch_own_playlists(&http, &token.access_token, uid)
                    .await
                    .map_err(Failure::from)
            },
            move |result| Message::TrackMenu(Msg::PlaylistsLoaded(serial, result)),
        )
    }

    /// Вставка трека в существующий плейлист.
    fn playlist_add(&mut self, card: PlaylistCard) -> (Task<Message>, Option<Effect>) {
        let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog else {
            return (Task::none(), None);
        };
        if dialog.busy.is_some() {
            return (Task::none(), None);
        }
        let Some(http) = self.http.clone() else {
            let toast = Effect::Toast(sentence("не удалось подготовить сетевое соединение"));
            return (Task::none(), Some(toast));
        };
        dialog.busy = Some(card.kind.clone());
        let (track, serial) = (dialog.track.clone(), dialog.serial);
        let added = track.clone();
        let token = self.token.clone();
        let uid = self.status.account().uid;
        let task = Task::perform(
            async move {
                let result =
                    api::add_to_playlist(&http, &token.access_token, uid, &card.kind, &track)
                        .await
                        .map_err(Failure::from);
                Ok((card, result))
            },
            move |outcome| {
                let added = Box::new(added.clone());
                Message::TrackMenu(Msg::PlaylistDone(serial, added, false, outcome))
            },
        );
        (task, None)
    }

    /// Новый плейлист с названием из поля и вставка в него трека.
    fn playlist_create(&mut self) -> (Task<Message>, Option<Effect>) {
        let Some(Dialog::Playlist(dialog)) = &mut self.tm.dialog else {
            return (Task::none(), None);
        };
        let name = playlist_name(&dialog.name);
        if dialog.busy.is_some() || name.is_empty() {
            return (Task::none(), None);
        }
        let Some(http) = self.http.clone() else {
            let toast = Effect::Toast(sentence("не удалось подготовить сетевое соединение"));
            return (Task::none(), Some(toast));
        };
        dialog.busy = Some("new".to_owned());
        let (track, serial) = (dialog.track.clone(), dialog.serial);
        let added = track.clone();
        let token = self.token.clone();
        let uid = self.status.account().uid;
        let task = Task::perform(
            async move {
                let card = api::create_playlist(&http, &token.access_token, uid, &name)
                    .await
                    .map_err(Failure::from)?;
                let result =
                    api::add_to_playlist(&http, &token.access_token, uid, &card.kind, &track)
                        .await
                        .map_err(Failure::from);
                Ok((card, result))
            },
            move |outcome| {
                let added = Box::new(added.clone());
                Message::TrackMenu(Msg::PlaylistDone(serial, added, true, outcome))
            },
        );
        (task, None)
    }

    /// Итог записи. Диалог могли закрыть, не дождавшись: запись в аккаунт всё
    /// равно случилась, поэтому сообщение и обновление страниц остаются.
    fn playlist_done(
        &mut self,
        serial: u64,
        track: &Track,
        created: bool,
        outcome: PlaylistOutcome,
    ) -> (Task<Message>, Option<Effect>) {
        let (card, result) = match outcome {
            Ok(done) => done,
            Err(failure) => {
                self.playlist_idle(serial);
                return (Task::none(), Some(self.playlist_error(&failure, None)));
            }
        };
        if created {
            // Новый плейлист появляется в коллекции, даже если вставка не
            // удалась: он уже создан.
            self.collection_playlist_added(&card);
        }
        let effect = match result {
            Ok(Added::Inserted { track_count }) => {
                self.playlist_close(serial);
                self.playlist_inserted(&card, track, track_count);
                Effect::Toast(format!("Добавлено в «{}»", card.title))
            }
            Ok(Added::Duplicate) => {
                self.playlist_close(serial);
                Effect::Toast(format!("Трек уже в плейлисте «{}»", card.title))
            }
            Err(failure) => {
                if created {
                    self.playlist_close(serial);
                } else {
                    self.playlist_idle(serial);
                }
                self.playlist_error(&failure, created.then_some(card.title.as_str()))
            }
        };
        (Task::none(), Some(effect))
    }

    /// Открыт ли ещё диалог плейлистов с номером `serial`.
    fn playlist_dialog(&mut self, serial: u64) -> Option<&mut PlaylistDialog> {
        match &mut self.tm.dialog {
            Some(Dialog::Playlist(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    fn playlist_idle(&mut self, serial: u64) {
        if let Some(dialog) = self.playlist_dialog(serial) {
            dialog.busy = None;
        }
    }

    fn playlist_close(&mut self, serial: u64) {
        if self.playlist_dialog(serial).is_some() {
            self.close_menu_dialog();
        }
    }

    /// Закрывает диалог меню. `false` — его не было.
    pub(super) fn close_menu_dialog(&mut self) -> bool {
        let dialog = self.tm.dialog.take();
        let open = dialog.is_some();
        if let Some(dialog) = dialog {
            self.leaving = Some(Leaving::now(Closed::Menu(dialog)));
        }
        open
    }

    /// Ошибка записи для показа. `created` — название только что созданного
    /// плейлиста: он есть, а трека в нём нет.
    fn playlist_error(&self, failure: &Failure, created: Option<&str>) -> Effect {
        if failure.kind == FailureKind::Unauthorized {
            return Effect::Relogin;
        }
        Effect::Toast(match created {
            Some(title) => sentence(&format!(
                "Плейлист «{title}» создан, но трек не добавлен: {}",
                failure.text
            )),
            None => sentence(&format!("Не удалось добавить в плейлист: {}", failure.text)),
        })
    }

    /// Новый плейлист встаёт в начало «своих» в разделе «Плейлисты».
    fn collection_playlist_added(&mut self, card: &PlaylistCard) {
        if let Some(Load::Ready(lists)) = &mut self.collections.playlists {
            let lists = Arc::make_mut(lists);
            if !lists
                .own
                .iter()
                .any(|own| own.owner == card.owner && own.kind == card.kind)
            {
                lists.own.insert(0, card.clone());
            }
        }
    }

    /// Трек вставлен в начало плейлиста: открытая страница плейлиста и число
    /// треков в коллекции обновляются без запроса. Играющая очередь этой
    /// страницы отвязывается: номера в ней сдвинулись.
    fn playlist_inserted(&mut self, card: &PlaylistCard, track: &Track, count: Option<u32>) {
        let more = |old: Option<u32>| count.or_else(|| old.map(|old| old.saturating_add(1)));
        let mut detached = Vec::new();
        for entry in &mut self.stack {
            if let ScreenPage::Playlist {
                owner,
                kind,
                load: Load::Ready(view),
            } = &mut entry.page
                && *owner == card.owner
                && *kind == card.kind
            {
                Arc::make_mut(&mut view.tracks).insert(0, track.clone());
                view.card.track_count = more(view.card.track_count);
                detached.push(ListKey::Playlist(entry.serial));
            }
        }
        if let Some(queue) = &mut self.queue
            && detached.contains(&queue.key)
        {
            queue.key = ListKey::Detached;
        }
        if let Some(selected) = &self.selected
            && detached.contains(&selected.0)
        {
            self.selected = None;
        }
        if let Some(Load::Ready(lists)) = &mut self.collections.playlists {
            let lists = Arc::make_mut(lists);
            for own in &mut lists.own {
                if own.owner == card.owner && own.kind == card.kind {
                    own.track_count = more(own.track_count);
                }
            }
        }
    }

    // ------------------------------------------------------------ вид

    /// Меню или диалог поверх окна. `None` — ничего не открыто.
    pub(super) fn track_menu_overlay<'a>(
        &'a self,
        now: Instant,
        window: Size,
        covers: &'a Covers,
        turn: f32,
    ) -> Option<Element<'a, App>> {
        if let Some(dialog) = &self.tm.dialog {
            return Some(self.menu_dialog_view(dialog, true, window, covers, turn));
        }
        self.menu
            .as_ref()
            .map(|menu| self.menu_view(menu, window, now, covers))
    }

    /// Диалог меню. `open: false` — уже закрыт и тает.
    pub(super) fn menu_dialog_view<'a>(
        &'a self,
        dialog: &'a Dialog,
        open: bool,
        window: Size,
        covers: &'a Covers,
        turn: f32,
    ) -> Element<'a, App> {
        dialog_shell(
            match dialog {
                Dialog::Playlist(dialog) => self.playlist_view(dialog, window, covers, turn),
                Dialog::Lyrics(dialog) => self.lyrics_view(dialog, window, turn),
                Dialog::About(dialog) => self.about_view(dialog, window, covers, turn),
            },
            open,
        )
    }

    fn menu_view<'a>(
        &'a self,
        menu: &'a Menu,
        window: Size,
        now: Instant,
        covers: &'a Covers,
    ) -> Element<'a, App> {
        let track = &menu.track;
        let shown = self.shown(track);
        let facts = self.menu_facts(track);
        let entries = match menu.page {
            Page::Main => main_entries(&facts),
            Page::Share => share_entries(&facts),
        };
        let content = MENU_TITLE + entries_height(&entries) + 2.0 * MENU_PAD;
        let frame = if menu.origin.is_none() {
            Frame::above_player(menu.at, content, window)
        } else {
            frame(menu.at, content, window)
        };
        let items: Vec<Element<'a, App>> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Slot(slot) => self.slot_view(menu, slot),
                Entry::Separator => container(widgets::divider())
                    .padding([6, 10])
                    .width(Length::Fill)
                    .into(),
            })
            .collect();
        let art = if menu.origin.is_none() {
            super::player_art(covers, shown)
        } else {
            super::cover_art(covers, self.art_track(track))
        };
        let title = column![
            container(
                row![
                    widgets::cover(art, 40.0, widgets::RADIUS_S),
                    container(column![
                        theme::line(
                            shown.display_title(),
                            Style::BodyStrong,
                            theme::text_primary()
                        ),
                        theme::line(
                            shown.artists_text(),
                            Style::Secondary,
                            theme::text_secondary()
                        ),
                    ])
                    .width(Length::Fill)
                    .clip(true)
                ]
                .spacing(10)
                .align_y(Alignment::Center)
            )
            .padding([0, 8])
            .center_y(MENU_TITLE - 6.0)
            .width(Length::Fill),
            // Список под шапкой прокручивается: линия показывает, где он обрезан.
            container(if frame.height < content {
                widgets::divider()
            } else {
                Space::new().into()
            })
            .padding([0, 8])
            .height(6),
        ];
        let list = scroll::smooth(
            scrollable(column(items).width(Length::Fill))
                .height(Length::Fill)
                .direction(scroll::bar(2.0))
                .style(scroll::thin),
        );
        let motion = anim::Popover::at(&menu.reveal, now);
        let content = column![title, list].width(Length::Fill);
        let card = container(content)
            .width(MENU_WIDTH)
            .height(frame.height)
            .padding(MENU_PAD)
            .style(|_| widgets::menu_card());
        let card = anim::motion(card)
            .fade(motion.fade)
            .offset(0.0, frame.slide(menu.at, motion.motion));
        let placed = container(opaque(card))
            .padding(Padding {
                top: frame.y,
                left: frame.x,
                ..Padding::ZERO
            })
            .width(Length::Fill)
            .height(Length::Fill);
        // Уходящая карточка уже не должна принимать команды трека.
        if !menu.reveal.value() {
            return iced::widget::stack![
                placed,
                opaque(Space::new().width(Length::Fill).height(Length::Fill))
            ]
            .into();
        }
        opaque(
            mouse_area(placed)
                .on_press(tm(Msg::Close))
                .on_right_press(tm(Msg::Close)),
        )
    }

    /// Один пункт: значок, подпись и сообщение.
    fn slot_view<'a>(&'a self, menu: &'a Menu, slot: &Slot) -> Element<'a, App> {
        let track = &menu.track;
        let shown = self.shown(track);
        let act = |action: Action| tm(Msg::Do(action));
        match slot {
            Slot::Like { on } => item(
                if *on { Icon::HeartFilled } else { Icon::Heart },
                if *on {
                    "Убрать из «Мне нравится»".to_owned()
                } else {
                    "Нравится".to_owned()
                },
                act(Action::Like),
                false,
            ),
            Slot::Wave => item(
                Icon::Radio,
                "Моя волна по треку".to_owned(),
                act(Action::Wave),
                false,
            ),
            Slot::Download => item(
                Icon::Download,
                "Скачать".to_owned(),
                act(Action::Download),
                false,
            ),
            Slot::Undownload => item(
                Icon::Close,
                "Удалить из скачанного".to_owned(),
                act(Action::Undownload),
                false,
            ),
            Slot::SaveFile => item(
                Icon::ExternalLink,
                "Сохранить файлом".to_owned(),
                act(Action::SaveFile),
                false,
            ),
            Slot::PlayNext => item(
                Icon::ListStart,
                "Играть следующим".to_owned(),
                act(Action::PlayNext),
                false,
            ),
            Slot::Enqueue => item(
                Icon::ListEnd,
                "Добавить в конец очереди".to_owned(),
                act(Action::Enqueue),
                false,
            ),
            Slot::Dislike { on } => item(
                Icon::Dislike,
                if *on {
                    "Убрать «Не нравится»".to_owned()
                } else {
                    "Не нравится".to_owned()
                },
                act(Action::Dislike),
                false,
            ),
            Slot::AddToPlaylist => item(
                Icon::ListPlus,
                "Добавить в плейлист".to_owned(),
                act(Action::AddToPlaylist),
                true,
            ),
            Slot::Lyrics => item(
                Icon::Lyrics,
                "Показать текст песни".to_owned(),
                act(Action::Lyrics),
                false,
            ),
            Slot::Share => item(
                Icon::Share,
                "Поделиться".to_owned(),
                tm(Msg::Page(Page::Share)),
                true,
            ),
            Slot::Album => match &shown.album_id {
                Some(album) => item(
                    Icon::Album,
                    "Перейти к альбому".to_owned(),
                    Lib(Message::Open(Target::Album(album.clone()))),
                    false,
                ),
                None => Space::new().into(),
            },
            Slot::Artist => {
                let artists = shown
                    .artists
                    .iter()
                    .filter(|artist| artist.id.is_some())
                    .count();
                match shown
                    .artists
                    .iter()
                    .find_map(|artist| artist.id.as_ref().map(|id| (id, &artist.name)))
                {
                    Some((id, name)) => item(
                        Icon::Artist,
                        if artists > 1 {
                            format!("К исполнителю: {name}")
                        } else {
                            "Перейти к исполнителю".to_owned()
                        },
                        Lib(Message::Open(Target::Artist(id.clone()))),
                        false,
                    ),
                    None => Space::new().into(),
                }
            }
            Slot::About => item(Icon::Info, "О треке".to_owned(), act(Action::About), false),
            Slot::Replace => item(
                Icon::Search,
                "Заменить на…".to_owned(),
                Lib(Message::Plugin(PluginMsg::OpenReplace(track.clone()))),
                false,
            ),
            Slot::PickFile => item(
                Icon::Plus,
                "Свой файл…".to_owned(),
                Lib(Message::Plugin(PluginMsg::PickFile(track.clone()))),
                false,
            ),
            Slot::ClearReplacement => {
                let label = self
                    .censor
                    .replacements
                    .tracks
                    .get(&track.id)
                    .map(|replacement| replacement.label())
                    .unwrap_or_default();
                item(
                    Icon::Close,
                    format!("Убрать замену ({label})"),
                    Lib(Message::Plugin(PluginMsg::ClearReplacement(
                        track.id.clone(),
                    ))),
                    false,
                )
            }
            Slot::Report => item(
                Icon::Flag,
                "Сообщить о проблеме".to_owned(),
                act(Action::Report),
                false,
            ),
            Slot::Back => item(
                Icon::ChevronLeft,
                "Поделиться".to_owned(),
                tm(Msg::Page(Page::Main)),
                false,
            ),
            Slot::CopyLink => item(
                Icon::Copy,
                "Скопировать ссылку".to_owned(),
                act(Action::CopyLink),
                false,
            ),
            Slot::CopyName => item(
                Icon::Copy,
                "Скопировать название".to_owned(),
                act(Action::CopyName),
                false,
            ),
            Slot::OpenLink => item(
                Icon::ExternalLink,
                "Открыть в браузере".to_owned(),
                act(Action::OpenLink),
                false,
            ),
        }
    }

    // ------------------------------------------------------ диалоги

    fn playlist_view<'a>(
        &'a self,
        dialog: &'a PlaylistDialog,
        window: Size,
        covers: &'a Covers,
        turn: f32,
    ) -> Element<'a, App> {
        let shown = self.shown(&dialog.track);
        let busy = dialog.busy.is_some();
        let name = playlist_name(&dialog.name);
        let input = text_input("Название нового плейлиста", &dialog.name)
            .id(NAME_ID)
            .on_input(|text| tm(Msg::NewName(text)))
            .on_submit(tm(Msg::PlaylistCreate))
            .size(14)
            .padding([10, 14])
            .width(Length::Fill)
            .style(widgets::field_style);
        let create = widgets::action(
            Kind::Secondary,
            Some(Icon::Plus),
            "Создать",
            (!busy && !name.is_empty()).then(|| tm(Msg::PlaylistCreate)),
        );
        let list_height = body_height(window.height, PLAYLIST_CHROME, PLAYLIST_ROWS * PLAYLIST_ROW);
        let body: Element<'a, App> = match &dialog.load {
            PlaylistLoad::Loading => container(spinner(28.0, theme::text_secondary(), turn))
                .center(Length::Fill)
                .into(),
            PlaylistLoad::Failed(text) => column![
                plugins::note_owned(text.clone()),
                widgets::action(
                    Kind::Primary,
                    Some(Icon::Retry),
                    "Повторить",
                    Some(tm(Msg::PlaylistsRetry)),
                ),
            ]
            .spacing(8)
            .into(),
            PlaylistLoad::Ready(cards) if cards.is_empty() => {
                plugins::note("У вас пока нет плейлистов. Создайте первый: введите название выше.")
            }
            PlaylistLoad::Ready(cards) => {
                let rows = cards
                    .iter()
                    .map(|card| playlist_row(card, covers, dialog.busy.as_deref(), turn));
                scroll::smooth(
                    scrollable(column(rows).width(Length::Fill))
                        .width(Length::Fill)
                        .direction(scroll::bar(2.0))
                        .style(scroll::thin),
                )
            }
        };
        let content = column![
            theme::line("Добавить в плейлист", Style::Title, theme::text_primary()),
            theme::line(
                format!("{} — {}", shown.artists_text(), shown.display_title()),
                Style::Secondary,
                theme::text_tertiary(),
            ),
            row![input, create].spacing(8).align_y(Alignment::Center),
            container(body).height(list_height).width(Length::Fill),
            row![
                Space::new().width(Length::Fill),
                widgets::action(Kind::Secondary, None, "Отмена", Some(tm(Msg::CloseDialog))),
            ],
        ]
        .spacing(12);
        content.into()
    }

    fn lyrics_view<'a>(
        &'a self,
        dialog: &'a LyricsDialog,
        window: Size,
        turn: f32,
    ) -> Element<'a, App> {
        let shown = self.shown(&dialog.track);
        let height = body_height(window.height, LYRICS_CHROME, LYRICS_MAX);
        let body: Element<'a, App> = match &dialog.load {
            LyricsLoad::Loading => container(spinner(28.0, theme::text_secondary(), turn))
                .center(Length::Fill)
                .into(),
            LyricsLoad::Failed(text) => column![
                plugins::note_owned(sentence(text)),
                widgets::action(
                    Kind::Primary,
                    Some(Icon::Retry),
                    "Повторить",
                    Some(tm(Msg::LyricsRetry)),
                ),
            ]
            .spacing(8)
            .into(),
            LyricsLoad::Ready(Outcome::Instrumental) => {
                plugins::note("Инструментал: в этом треке нет слов.")
            }
            LyricsLoad::Ready(Outcome::Missing) => {
                plugins::note("Текста нет: для этого трека он не нашёлся.")
            }
            LyricsLoad::Ready(Outcome::Found(found)) => {
                let text = match &found.synced {
                    Some(lines) => lines
                        .iter()
                        .map(|line| line.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    None => found.plain.clone().unwrap_or_default(),
                };
                let source = format!("Источник: {}", found.source.title());
                column![
                    scroll::smooth(
                        scrollable(
                            container(theme::label(text, Style::Body, theme::text_primary()))
                                .width(Length::Fill)
                                .padding(Padding {
                                    right: 12.0,
                                    ..Padding::ZERO
                                }),
                        )
                        .height(Length::Fill)
                        .direction(scroll::bar(2.0))
                        .style(scroll::thin),
                    ),
                    theme::line(source, Style::Caption, theme::text_tertiary()),
                ]
                .spacing(8)
                .into()
            }
        };
        let content = column![
            theme::line("Текст песни", Style::Title, theme::text_primary()),
            theme::line(
                format!("{} — {}", shown.artists_text(), shown.display_title()),
                Style::Secondary,
                theme::text_tertiary(),
            ),
            container(body).height(height).width(Length::Fill),
            row![
                Space::new().width(Length::Fill),
                widgets::action(Kind::Secondary, None, "Закрыть", Some(tm(Msg::CloseDialog))),
            ],
        ]
        .spacing(12);
        content.into()
    }

    fn about_view<'a>(
        &'a self,
        dialog: &'a AboutDialog,
        window: Size,
        covers: &'a Covers,
        turn: f32,
    ) -> Element<'a, App> {
        let track = self.shown(&dialog.track);
        let details = match &dialog.details {
            DetailsLoad::Ready(details) => Some(details),
            _ => None,
        };
        let art = match covers.art_of(Grade::Medium, track.cover_uri.as_deref()) {
            Art::Ready(handle, opacity) => CoverArt::Image(handle, opacity),
            Art::Loading => CoverArt::Loading,
            Art::Missing => CoverArt::Placeholder(theme::cover_placeholder(&track.id)),
        };
        let head = row![
            widgets::cover(art, 96.0, widgets::RADIUS_CARD),
            column![
                theme::line(track.display_title(), Style::Title, theme::text_primary()),
                theme::line(track.artists_text(), Style::Body, theme::text_secondary()),
            ]
            .spacing(4)
            .width(Length::Fill),
        ]
        .spacing(16)
        .align_y(Alignment::Center);
        let facts = about_rows(&dialog.track, details);
        // Сколько займут строки: окно не выше них (но с запасом на перенос).
        let wanted = facts.len() as f32 * ABOUT_ROW;
        let rows = facts.into_iter().map(|(name, value)| {
            row![
                container(theme::line(name, Style::Secondary, theme::text_tertiary())).width(140),
                container(theme::label(value, Style::Body, theme::text_primary()))
                    .width(Length::Fill),
            ]
            .spacing(12)
            .into()
        });
        let height = body_height(window.height, ABOUT_CHROME, ABOUT_MAX).min(wanted.max(ABOUT_ROW));
        let status: Element<'a, App> = match &dialog.details {
            DetailsLoad::Loading => widgets::waiting("Загружаем подробности…".to_owned(), turn),
            DetailsLoad::Failed(text) => theme::label(
                sentence(&format!("Не удалось загрузить подробности: {text}")),
                Style::Caption,
                theme::text_tertiary(),
            )
            .into(),
            DetailsLoad::Ready(_) => Space::new().height(0).into(),
        };
        let table = scroll::smooth(
            scrollable(
                column(rows)
                    .spacing(10)
                    .width(Length::Fill)
                    .padding(Padding {
                        right: 12.0,
                        ..Padding::ZERO
                    }),
            )
            .height(Length::Fill)
            .direction(scroll::bar(2.0))
            .style(scroll::thin),
        );
        let content = column![
            head,
            container(table).height(height).width(Length::Fill),
            status,
            row![
                Space::new().width(Length::Fill),
                widgets::action(Kind::Secondary, None, "Закрыть", Some(tm(Msg::CloseDialog))),
            ],
        ]
        .spacing(14);
        content.into()
    }
}

/// Открывает адрес во внешнем браузере; не вышло — сообщение с адресом.
fn open_in_browser(url: &str) -> Option<Effect> {
    open::that_detached(url)
        .err()
        .map(|err| Effect::Toast(format!("Не удалось открыть браузер: {err}. Адрес: {url}")))
}

// ------------------------------------------------------------ виджеты

/// Пункт меню: значок слева, подпись, шеврон справа у пунктов-страниц.
fn item<'a>(name: Icon, caption: String, message: App, submenu: bool) -> Element<'a, App> {
    let glyph = match name {
        Icon::HeartFilled => theme::accent_text(),
        _ => theme::text_secondary(),
    };
    let mut content = row![
        icon(name, 18.0, glyph),
        container(theme::line(caption, Style::Body, theme::text_primary())).width(Length::Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if submenu {
        content = content.push(icon(Icon::ChevronRight, 16.0, theme::text_tertiary()));
    }
    // Длинная подпись обрезается краем пункта.
    let item = button(container(content).center_y(Length::Fill).clip(true))
        .width(Length::Fill)
        .height(MENU_ITEM)
        .padding([0, 10])
        .style(|_, status| button::Style {
            background: match status {
                button::Status::Pressed => Some(theme::surface_4().into()),
                _ => None,
            },
            border: Border::default().rounded(MENU_ITEM_RADIUS),
            ..button::Style::default()
        })
        .on_press(message);
    anim::hover_fill(
        item,
        theme::clear(theme::surface_3()),
        theme::surface_3(),
        MENU_ITEM_RADIUS,
    )
    .into()
}

/// Диалог, который закрыли, но он ещё тает.
pub(super) struct Leaving {
    pub(super) what: Closed,
    since: Instant,
}

pub(super) enum Closed {
    Menu(Dialog),
    Replace(super::plugins::Replace),
    Pairing(super::together::Pairing),
}

impl Leaving {
    pub(super) fn now(what: Closed) -> Self {
        Self {
            what,
            since: Instant::now(),
        }
    }

    fn over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= anim::POPOVER
    }
}

/// Карточка диалога по центру окна под вуалью; щелчок мимо закрывает.
fn dialog_shell<'a>(content: Element<'a, App>, open: bool) -> Element<'a, App> {
    let card = container(content)
        .width(Length::Fill)
        .max_width(DIALOG_WIDTH)
        .padding(24)
        .style(|_| widgets::popover_card(1.0, widgets::RADIUS_XL));
    let scrim = container(
        anim::appear(opaque(card))
            .open(open)
            .rise(anim::DIALOG_RISE),
    )
    .center(Length::Fill)
    .padding(EDGE)
    .style(|_| iced::widget::container::Style {
        background: Some(theme::scrim().into()),
        ..iced::widget::container::Style::default()
    });
    opaque(anim::appear(mouse_area(scrim).on_press(tm(Msg::CloseDialog))).open(open))
}

/// Строка плейлиста в диалоге: обложка, название, число треков.
fn playlist_row<'a>(
    card: &'a PlaylistCard,
    covers: &'a Covers,
    busy: Option<&str>,
    turn: f32,
) -> Element<'a, App> {
    let art = match covers.art_of(Grade::Small, card.cover_uri.as_deref()) {
        Art::Ready(handle, opacity) => CoverArt::Image(handle, opacity),
        Art::Loading => CoverArt::Loading,
        Art::Missing => CoverArt::Placeholder(theme::cover_placeholder(&card.kind)),
    };
    let count = card.track_count.map_or_else(String::new, |count| {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        format!("{count} {}", plural(count, ["трек", "трека", "треков"]))
    });
    let mine = busy == Some(card.kind.as_str());
    let trailing: Element<'a, App> = if mine {
        spinner(16.0, theme::accent_text(), turn).into()
    } else {
        Space::new().into()
    };
    let content = row![
        widgets::cover(art, 40.0, widgets::RADIUS_S),
        column![
            theme::line(
                card.title.as_str(),
                Style::BodyMedium,
                theme::text_primary()
            ),
            theme::line(count, Style::Secondary, theme::text_secondary()),
        ]
        .width(Length::Fill),
        trailing,
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    let usable = busy.is_none();
    let row = button(container(content).center_y(Length::Fill).clip(true))
        .width(Length::Fill)
        .height(PLAYLIST_ROW)
        .padding([0, 12])
        .style(|_, status| button::Style {
            background: match status {
                button::Status::Pressed => Some(theme::surface_4().into()),
                _ => None,
            },
            border: Border::default().rounded(widgets::RADIUS_M),
            ..button::Style::default()
        })
        .on_press_maybe(usable.then(|| tm(Msg::PlaylistAdd(card.clone()))));
    if usable {
        anim::hover_fill(
            row,
            theme::clear(theme::surface_3()),
            theme::surface_3(),
            widgets::RADIUS_M,
        )
        .into()
    } else {
        row.into()
    }
}

/// Кнопка «…» в строке трека; открывает то же меню, что правый щелчок.
pub(super) fn more_button<'a>(key: &ListKey, index: usize) -> Element<'a, App> {
    widgets::with_tooltip(
        widgets::icon_button(
            Icon::More,
            ButtonSize::S,
            false,
            Some(tm(Msg::Open(key.clone(), index))),
        ),
        "Меню трека",
        iced::widget::tooltip::Position::Top,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::library::tests::{plain_track, test_library};

    fn facts() -> Facts {
        Facts {
            available: true,
            playable: true,
            numeric: true,
            album: true,
            artist: true,
            link: true,
            ..Facts::default()
        }
    }

    fn slots(entries: &[Entry]) -> Vec<Slot> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Slot(slot) => Some(slot.clone()),
                Entry::Separator => None,
            })
            .collect()
    }

    #[test]
    fn full_menu_has_the_order_of_the_official_client() {
        let f = Facts {
            can_download: true,
            can_offline: true,
            ..facts()
        };
        assert_eq!(
            slots(&main_entries(&f)),
            vec![
                Slot::Like { on: false },
                Slot::Wave,
                Slot::Download,
                Slot::SaveFile,
                Slot::PlayNext,
                Slot::Enqueue,
                Slot::Dislike { on: false },
                Slot::AddToPlaylist,
                Slot::Lyrics,
                Slot::Share,
                Slot::Album,
                Slot::Artist,
                Slot::About,
                Slot::Report,
            ]
        );
    }

    #[test]
    fn without_network_service_entries_are_hidden() {
        let f = Facts {
            no_net: true,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        for slot in [Slot::AddToPlaylist, Slot::Lyrics, Slot::About] {
            assert!(!all.contains(&slot), "{slot:?}");
        }
        assert!(!all.contains(&Slot::Dislike { on: false }));
        assert!(all.contains(&Slot::PlayNext));
    }

    #[test]
    fn downloaded_track_offers_removal_instead_of_download() {
        let f = Facts {
            can_offline: true,
            downloaded: true,
            no_net: false,
            playable: false,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        assert!(all.contains(&Slot::Undownload));
        assert!(!all.contains(&Slot::Download));
        // Копию из «прослушанного» можно и закрепить, и удалить.
        let all = slots(&main_entries(&Facts {
            played_only: true,
            playable: true,
            ..f
        }));
        assert!(all.contains(&Slot::Undownload) && all.contains(&Slot::Download));
    }

    #[test]
    fn unavailable_track_loses_wave_queue_and_lyrics() {
        let f = Facts {
            available: false,
            playable: false,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        for hidden in [Slot::Wave, Slot::PlayNext, Slot::Enqueue, Slot::Lyrics] {
            assert!(!all.contains(&hidden), "{hidden:?}");
        }
        // Замена FckCensor делает недоступный трек играбельным: очередь есть,
        // волны по-прежнему нет.
        let replaced = Facts {
            available: false,
            playable: true,
            ..facts()
        };
        let all = slots(&main_entries(&replaced));
        assert!(all.contains(&Slot::PlayNext) && !all.contains(&Slot::Wave));
    }

    #[test]
    fn own_upload_has_no_account_actions() {
        let f = Facts {
            numeric: false,
            link: false,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        for hidden in [Slot::Wave, Slot::AddToPlaylist, Slot::Dislike { on: false }] {
            assert!(!all.contains(&hidden), "{hidden:?}");
        }
        assert_eq!(slots(&share_entries(&f)), vec![Slot::Back, Slot::CopyName]);
    }

    #[test]
    fn listed_track_has_no_account_actions_and_links() {
        let library = test_library();
        let menu = |id: &str| library.menu_facts(&plain_track(id));
        let f = menu("600000001000049");
        let all = slots(&main_entries(&f));
        assert!(!all.contains(&Slot::AddToPlaylist));
        assert!(!all.contains(&Slot::Dislike { on: false }));
        assert!(all.contains(&Slot::Like { on: false }));
        assert_eq!(slots(&share_entries(&f)), vec![Slot::Back, Slot::CopyName]);
        assert!(menu("77805330").numeric && menu("77805330").link);
    }

    #[test]
    fn album_and_artist_items_need_data() {
        let f = Facts {
            album: false,
            artist: false,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        assert!(!all.contains(&Slot::Album) && !all.contains(&Slot::Artist));
    }

    #[test]
    fn captions_follow_the_state() {
        let f = Facts {
            liked: true,
            disliked: true,
            ..facts()
        };
        let all = slots(&main_entries(&f));
        assert!(all.contains(&Slot::Like { on: true }));
        assert!(all.contains(&Slot::Dislike { on: true }));
    }

    #[test]
    fn censor_items_are_separated_and_conditional() {
        let f = Facts {
            censor: true,
            ..facts()
        };
        let entries = main_entries(&f);
        let replace = entries
            .iter()
            .position(|entry| *entry == Entry::Slot(Slot::Replace))
            .unwrap();
        assert_eq!(entries[replace - 1], Entry::Separator);
        assert!(!slots(&entries).contains(&Slot::ClearReplacement));
        let with_replacement = Facts {
            replaced: true,
            ..f
        };
        assert!(slots(&main_entries(&with_replacement)).contains(&Slot::ClearReplacement));
        // Без плагина — ни пунктов, ни лишнего разделителя.
        let plain = main_entries(&facts());
        let separators = plain
            .iter()
            .filter(|entry| **entry == Entry::Separator)
            .count();
        assert_eq!(separators, 1);
        assert_eq!(plain.last(), Some(&Entry::Slot(Slot::Report)));
    }

    #[test]
    fn share_page_hides_link_items_without_a_link() {
        assert_eq!(
            slots(&share_entries(&facts())),
            vec![Slot::Back, Slot::CopyLink, Slot::CopyName, Slot::OpenLink]
        );
    }

    #[test]
    fn heights_add_up() {
        let entries = main_entries(&facts());
        let items = slots(&entries).len() as f32;
        let separators = entries.len() as f32 - items;
        assert_eq!(
            entries_height(&entries),
            items * MENU_ITEM + separators * MENU_SEPARATOR
        );
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn menu_opens_below_the_cursor_when_it_fits() {
        let window = Size::new(1280.0, 800.0);
        let at = Point::new(100.0, 100.0);
        let frame = frame(at, 300.0, window);
        assert!(near(frame.x, 100.0) && near(frame.y, 100.0) && near(frame.height, 300.0));
    }

    #[test]
    fn player_menu_keeps_its_bottom_above_controls() {
        for window in [Size::new(1280.0, 800.0), Size::new(480.0, 300.0)] {
            let at = Point::new(window.width - 120.0, window.height - 45.0);
            let main = Frame::above_player(at, 610.0, window);
            let share = Frame::above_player(at, 188.0, window);
            assert_eq!(main.y + main.height, share.y + share.height);
            assert_eq!(main.x, share.x);
            assert!(main.y >= EDGE && main.x + MENU_WIDTH <= window.width - EDGE);
            assert!(
                main.y + main.height + main.slide(at, 0.0)
                    < window.height - super::super::PLAYER_HEIGHT
            );
            assert_eq!(main.slide(at, 1.0), 0.0);
        }
    }

    #[test]
    fn menu_opens_upward_near_the_bottom_edge() {
        let window = Size::new(1280.0, 800.0);
        let frame = frame(Point::new(100.0, 700.0), 300.0, window);
        assert!(near(frame.y, 400.0) && near(frame.height, 300.0));
    }

    #[test]
    fn tall_menu_shrinks_and_scrolls_in_a_small_window() {
        // 960×600 при 200 % — раскладка 480×300.
        let window = Size::new(480.0, 300.0);
        for y in [0.0, 150.0, 290.0] {
            let frame = frame(Point::new(400.0, y), 560.0, window);
            assert!(near(frame.height, 284.0), "{frame:?}");
            assert!(frame.y >= EDGE - 0.01);
            assert!(frame.y + frame.height <= window.height - EDGE + 0.01);
            // По горизонтали тоже внутри окна.
            assert!(frame.x + MENU_WIDTH <= window.width - EDGE + 0.01);
        }
    }

    #[test]
    fn menu_stays_inside_the_window_on_every_side() {
        let window = Size::new(960.0, 600.0);
        for (x, y) in [(-50.0, -50.0), (2000.0, 2000.0), (0.0, 600.0), (960.0, 0.0)] {
            let frame = frame(Point::new(x, y), 400.0, window);
            assert!(frame.x >= EDGE - 0.01 && frame.x + MENU_WIDTH <= 960.0 - EDGE + 0.01);
            assert!(frame.y >= EDGE - 0.01 && frame.y + frame.height <= 600.0 - EDGE + 0.01);
        }
    }

    #[test]
    fn dialog_body_has_limits() {
        assert!(near(body_height(1000.0, 190.0, 312.0), 312.0));
        assert!(near(body_height(300.0, 190.0, 312.0), 96.0));
        assert!(near(body_height(400.0, 190.0, 312.0), 194.0));
    }

    #[test]
    fn playlist_names_are_cleaned_and_limited() {
        assert_eq!(playlist_name("  Мой\tплейлист \n"), "Мойплейлист");
        assert_eq!(playlist_name("   "), "");
        assert_eq!(playlist_name(&"я".repeat(300)).chars().count(), 100);
    }

    #[test]
    fn about_shows_only_what_is_known() {
        let mut track = plain_track("1");
        assert!(about_rows(&track, None).is_empty());
        track.album_title = Some("Альбом".to_owned());
        track.duration = Some(std::time::Duration::from_secs(185));
        track.warning = api::Warning::Explicit;
        let details = TrackDetails {
            year: Some(2020),
            genre: Some("Рок".to_owned()),
            label: None,
            number: None,
        };
        let rows = about_rows(&track, Some(&details));
        let names: Vec<&str> = rows.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            ["Альбом", "Год выхода", "Жанр", "Длительность", "Содержание"]
        );
        assert_eq!(rows[3].1, "3:05");
    }

    // ---- очередь в окне

    fn list(count: usize) -> Arc<Vec<Track>> {
        Arc::new((0..count).map(|n| plain_track(&n.to_string())).collect())
    }

    fn ids(library: &Library) -> Vec<String> {
        library
            .queue
            .as_ref()
            .map(|queue| queue.tracks.iter().map(|track| track.id.clone()).collect())
            .unwrap_or_default()
    }

    fn toast_text(effect: Option<Effect>) -> Option<String> {
        match effect {
            Some(Effect::Toast(text)) => Some(text),
            _ => None,
        }
    }

    #[test]
    fn play_next_detaches_the_queue_and_keeps_the_current_track() {
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Album(1), list(3), 1));
        library.player.loaded = true;
        library.player.playing = true;
        let (_, effect) = library.menu_enqueue(plain_track("x"), true);
        assert_eq!(toast_text(effect).as_deref(), Some("Играет следующим"));
        assert_eq!(ids(&library), ["0", "1", "x", "2"]);
        let queue = library.queue.as_ref().unwrap();
        assert_eq!(queue.key, ListKey::Detached);
        assert_eq!(queue.current, 1);
        let (_, effect) = library.menu_enqueue(plain_track("y"), false);
        assert_eq!(
            toast_text(effect).as_deref(),
            Some("Добавлено в конец очереди")
        );
        assert_eq!(ids(&library), ["0", "1", "x", "2", "y"]);
    }

    #[test]
    fn enqueue_in_the_wave_keeps_data_parallel_and_silent() {
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Wave, list(3), 0));
        library.test_wave_items(3);
        library.player.loaded = true;
        library.player.playing = true;
        let _ = library.menu_enqueue(plain_track("x"), true);
        let _ = library.menu_enqueue(plain_track("y"), false);
        assert_eq!(ids(&library), ["0", "x", "1", "2", "y"]);
        assert_eq!(library.queue.as_ref().unwrap().key, ListKey::Wave);
        let (_, items, _, _) = library.test_wave_probe();
        assert_eq!(items, 5);
        // У вставленных треков пустая порция: волне о них не сообщаем.
        assert!(library.test_wave_silent(1));
        assert!(library.test_wave_silent(4));
        assert!(!library.test_wave_silent(0));
    }

    #[test]
    fn unplayable_track_is_not_queued() {
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Album(1), list(2), 0));
        let mut gone = plain_track("g");
        gone.available = false;
        let (_, effect) = library.menu_enqueue(gone, true);
        assert!(toast_text(effect).is_some());
        assert_eq!(ids(&library), ["0", "1"]);
    }

    #[test]
    fn dislike_without_a_connection_marks_nothing() {
        let mut library = test_library();
        let (_, effect) = library.menu_dislike(plain_track("5"));
        assert!(toast_text(effect).is_some());
        assert!(!library.is_disliked(&plain_track("5")));
    }
}
