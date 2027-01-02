//! Тексты песен в окне: панель 360 px справа и место в полноэкранном плеере.
//! Загрузка ленивая: текст запрашивается, только пока открыта панель или
//! полноэкранный плеер. Ответ про другой трек (или с другим переключателем
//! LRCLib) игнорируется. Сам поиск и кэш — модуль `crate::lyrics`.

use std::hash::{Hash, Hasher};

use iced::animation::Animation;
use iced::time::Instant;
use iced::widget::{Space, center, column, container, row};
use iced::{Alignment, Color, Element, Length, Padding, Task};

use super::super::anim;
use super::super::covers::Covers;
use super::super::icons::{Icon, icon, spinner};
use super::super::lyrics_view::{Anchor, Colors, lyrics_view};
use super::super::theme::{self, Style};
use super::super::widgets::{self, Kind, Size};
use super::{App, Effect, Lib, Library, Message};
use crate::api::Track;
use crate::lyrics::{self, Lyrics, LyricsError, Outcome, Request};

/// Ширина панели.
pub const PANEL_WIDTH: f32 = 360.0;
/// Через сколько после открытия панели очереди её уже можно прокручивать.
const QUEUE_SCROLL_AFTER: std::time::Duration = std::time::Duration::from_millis(120);
/// Боковой отступ текста в панели и поля под подписью источника.
const PAD: f32 = 20.0;
const FOOT: f32 = 16.0;
/// Насколько видны строки рядом со звучащей, через одну, через две и дальше, и
/// все строки, пока текст листают. На светлой панели бледный текст
/// теряется быстрее, поэтому там доли больше.
const PANEL: ([f32; 4], f32) = ([0.66, 0.54, 0.42, 0.42], 0.7);
const PANEL_LIGHT: ([f32; 4], f32) = ([0.74, 0.62, 0.5, 0.5], 0.7);
const FULLSCREEN: ([f32; 4], f32) = ([0.66, 0.54, 0.43, 0.37], 0.72);

/// Для какого трека и с какими настройками загружен текст.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    /// Настоящий трек очереди (по нему текст Яндекса и кэш).
    track: String,
    /// Показанный трек: у замены FckCensor другие название и исполнитель
    /// (по ним ищет LRCLib).
    shown: String,
    lrclib: bool,
    /// Genius включён и токен задан.
    genius: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    Idle,
    Loading(Key),
    Ready(Key, Outcome),
    Failed(Key, String),
}

impl Load {
    fn key(&self) -> Option<&Key> {
        match self {
            Self::Idle => None,
            Self::Loading(key) | Self::Ready(key, _) | Self::Failed(key, _) => Some(key),
        }
    }
}

/// Что показывает боковая панель справа: она одна, поэтому текст и очередь
/// не бывают открыты вместе.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Lyrics,
    Queue,
}

/// Кнопка в плеере: панель открыта или нет и что в ней. Кнопка той же
/// панели закрывает её, кнопка другой переключает содержимое (панель остаётся
/// открытой).
pub fn next_side(open: bool, current: Side, requested: Side) -> (bool, Side) {
    if open && current == requested {
        (false, current)
    } else {
        (true, requested)
    }
}

/// Сообщения боковой панели: текст песни и очередь.
#[derive(Clone)]
pub enum Msg {
    /// Кнопка «Текст» в плеере: открыть или закрыть панель текста.
    Toggle,
    /// Кнопка «Очередь» в плеере: открыть или закрыть панель очереди.
    ToggleQueue,
    Close,
    /// «Повторить» после ошибки.
    Retry,
    Loaded(Key, Result<Outcome, LyricsError>),
}

/// Состояние текстов.
pub struct State {
    /// Панель справа: открыта или закрыта (плавно).
    pub panel: Animation<bool>,
    /// Что в панели: текст песни или очередь.
    pub side: Side,
    load: Load,
    /// Искать в LRCLib, если у Яндекса текста нет или он без меток времени
    /// (настройка).
    lrclib: bool,
    /// Genius — последний источник (настройка).
    genius: bool,
    /// Токен Genius (из настроек или встроенный). Не выводится: у `State` нет
    /// `Debug`, в `Key` его нет.
    genius_token: String,
    /// Панель «Очередь» открыли в этот момент: когда она появится на экране,
    /// её надо прокрутить к «Сейчас играет».
    queue_scroll: Option<Instant>,
}

impl State {
    pub fn new() -> Self {
        Self {
            panel: anim::settled(false, anim::PANEL),
            side: Side::Lyrics,
            queue_scroll: None,
            load: Load::Idle,
            lrclib: true,
            genius: false,
            genius_token: String::new(),
        }
    }

    /// Нужно ли начинать загрузку для `key`: текст кому-то виден и он ещё не
    /// запрошен (идёт, готов или упал с этой же настройкой).
    fn needs_load(&self, wanted: bool, key: Option<&Key>) -> bool {
        wanted && key.is_some_and(|key| self.load.key() != Some(key))
    }

    /// Принимает ответ, только если ждали именно его: ответ про другой трек
    /// или со старой настройкой устарел. `true` — принят.
    fn accept(&mut self, key: &Key, result: Result<Outcome, LyricsError>) -> bool {
        if !matches!(&self.load, Load::Loading(waiting) if waiting == key) {
            return false;
        }
        self.load = match result {
            Ok(outcome) => Load::Ready(key.clone(), outcome),
            Err(error) => Load::Failed(key.clone(), error.to_string()),
        };
        true
    }

    /// Состояние для `key`; другой ключ — как «ещё грузится».
    fn view_for(&self, key: &Key) -> Option<&Load> {
        self.load.key().filter(|loaded| *loaded == key)?;
        Some(&self.load)
    }
}

impl Library {
    /// Настройка «искать в LRCLib» из `config.toml`.
    pub fn set_lyrics_lrclib(&mut self, on: bool) {
        self.lyrics.lrclib = on;
    }

    /// Настройка «искать в Genius» и токен приложения. Без токена Genius не
    /// вызывается, как бы ни стоял переключатель.
    pub fn set_lyrics_genius(&mut self, on: bool, token: String) {
        self.lyrics.genius = on && !token.trim().is_empty();
        self.lyrics.genius_token = token;
    }

    /// Панель текста открыта (или открывается).
    pub fn lyrics_open(&self) -> bool {
        self.lyrics.panel.value() && self.lyrics.side == Side::Lyrics
    }

    /// Панель очереди открыта (или открывается).
    pub fn queue_open(&self) -> bool {
        self.lyrics.panel.value() && self.lyrics.side == Side::Queue
    }

    /// Esc: закрыть боковую панель. `false` — она и не была открыта.
    pub fn close_lyrics(&mut self) -> bool {
        let open = self.lyrics.panel.value();
        if open {
            self.lyrics.panel.go_mut(false, Instant::now());
        }
        open
    }

    /// Идёт ли движение панели: ей нужны кадры.
    pub fn lyrics_transitioning(&self, now: Instant) -> bool {
        self.lyrics.panel.is_animating(now)
    }

    /// Крутится спиннер загрузки текста.
    pub fn lyrics_loading(&self) -> bool {
        !self.net_off
            && (self.lyrics_open() || self.fullscreen.value())
            && match self.lyrics_key() {
                Some(key) => !matches!(
                    self.lyrics.view_for(&key),
                    Some(Load::Ready(..) | Load::Failed(..))
                ),
                None => false,
            }
    }

    fn lyrics_key(&self) -> Option<Key> {
        let current = self.current()?;
        let shown = self.current_shown()?;
        // У недоступного трека с копией текст Яндекса — копии.
        let (track, _) = self.lyrics_source(current);
        Some(Key {
            track,
            shown: shown.id.clone(),
            lrclib: self.lyrics.lrclib,
            genius: self.lyrics.genius,
        })
    }

    fn lyrics_request(&self) -> Option<Request> {
        let current = self.current()?;
        let shown = self.current_shown()?;
        let (track_id, hint) = self.lyrics_source(current);
        Some(Request {
            track_id,
            title: shown.title.clone().unwrap_or_default(),
            // LRCLib сверяет одного исполнителя: берём первого.
            artist: shown
                .artists
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or_default(),
            album: shown.album_title.clone(),
            duration: shown.duration,
            hint,
        })
    }

    /// Загрузка текста для `track` без панели (диалог меню трека): источники
    /// и настройки те же, что у панели. `done` превращает ответ в сообщение.
    /// `None` — сетевого соединения нет.
    pub(super) fn lyrics_task_for(
        &self,
        track: &Track,
        done: impl Fn(Result<Outcome, LyricsError>) -> Message + Send + 'static,
    ) -> Option<Task<Message>> {
        let http = self.http.clone()?;
        let shown = self.shown(track);
        let (track_id, hint) = self.lyrics_source(track);
        let request = Request {
            track_id,
            title: shown.title.clone().unwrap_or_default(),
            artist: shown
                .artists
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or_default(),
            album: shown.album_title.clone(),
            duration: shown.duration,
            hint,
        };
        let token = self.token.clone();
        let lrclib = self.lyrics.lrclib;
        let genius = self.lyrics.genius.then(|| self.lyrics.genius_token.clone());
        Some(Task::perform(
            async move {
                lyrics::load(
                    &http,
                    &token.access_token,
                    &request,
                    lrclib,
                    genius.as_deref(),
                )
                .await
            },
            done,
        ))
    }

    /// Запускает загрузку текста, если он виден и ещё не запрошен. Зовётся
    /// после каждого сообщения: смена трека при открытой панели сама
    /// запрашивает новый текст.
    pub fn lyrics_sync(&mut self) -> Task<Message> {
        Task::batch([self.lyrics_load(), self.queue_scroll_task()])
    }

    /// Прокрутка очереди к «Сейчас играет»: когда панель уже построена (через
    /// пару кадров после открытия).
    fn queue_scroll_task(&mut self) -> Task<Message> {
        let Some(opened) = self.lyrics.queue_scroll else {
            return Task::none();
        };
        if !self.queue_open() {
            self.lyrics.queue_scroll = None;
            return Task::none();
        }
        if Instant::now().saturating_duration_since(opened) < QUEUE_SCROLL_AFTER {
            return Task::none();
        }
        self.lyrics.queue_scroll = None;
        self.queue_scroll_to_current()
    }

    fn lyrics_load(&mut self) -> Task<Message> {
        let wanted = !self.net_off && (self.lyrics_open() || self.fullscreen.value());
        let (Some(key), Some(request)) = (self.lyrics_key(), self.lyrics_request()) else {
            return Task::none();
        };
        if !self.lyrics.needs_load(wanted, Some(&key)) {
            return Task::none();
        }
        let Some(http) = self.http.clone() else {
            self.lyrics.load =
                Load::Failed(key, "Не удалось подготовить сетевое соединение".to_owned());
            return Task::none();
        };
        self.lyrics.load = Load::Loading(key.clone());
        let token = self.token.clone();
        let lrclib = key.lrclib;
        let genius = key.genius.then(|| self.lyrics.genius_token.clone());
        Task::perform(
            async move {
                lyrics::load(
                    &http,
                    &token.access_token,
                    &request,
                    lrclib,
                    genius.as_deref(),
                )
                .await
            },
            move |result| Message::Lyrics(Msg::Loaded(key.clone(), result)),
        )
    }

    /// Сеть вернулась: неудачную загрузку повторяем.
    pub(super) fn lyrics_retry(&mut self) {
        if matches!(self.lyrics.load, Load::Failed(..)) {
            self.lyrics.load = Load::Idle;
        }
    }

    pub(super) fn lyrics_msg(&mut self, msg: Msg) -> (Task<Message>, Option<Effect>) {
        match msg {
            Msg::Toggle => self.toggle_side(Side::Lyrics),
            Msg::ToggleQueue => self.toggle_side(Side::Queue),
            Msg::Close => {
                self.close_lyrics();
            }
            Msg::Retry => self.lyrics.load = Load::Idle,
            Msg::Loaded(key, result) => {
                let unauthorized = matches!(result, Err(LyricsError::Unauthorized));
                if self.lyrics.accept(&key, result) && unauthorized {
                    return (Task::none(), Some(Effect::Relogin));
                }
            }
        }
        (Task::none(), None)
    }

    /// Открывает, закрывает или переключает боковую панель.
    fn toggle_side(&mut self, requested: Side) {
        let (open, side) = next_side(self.lyrics.panel.value(), self.lyrics.side, requested);
        // Без трека открывать нечего.
        if !open || self.current().is_some() {
            self.lyrics.side = side;
            if open != self.lyrics.panel.value() {
                self.lyrics.panel.go_mut(open, Instant::now());
            }
            self.lyrics.queue_scroll = (open && side == Side::Queue).then(Instant::now);
        }
    }

    /// Последняя известная позиция для виджета текста: он сам ведёт её вперёд
    /// по часам. Пока ползунок тянут, позиция стоит.
    fn lyrics_anchor(&self) -> Anchor {
        let player = &self.player;
        let dragging = player.seeking.is_some();
        let seconds = player.seeking.unwrap_or(player.position).max(0.0);
        Anchor {
            position_ms: (seconds * 1000.0) as u64,
            at: if dragging {
                Instant::now()
            } else {
                player.position_at
            },
            playing: player.playing && player.loaded && !player.buffering && !dragging,
        }
    }

    /// Панель справа. `None` — закрыта.
    pub(super) fn lyrics_panel<'a>(
        &'a self,
        covers: &'a Covers,
        now: Instant,
        turn: f32,
    ) -> Option<Element<'a, App>> {
        let shown = anim::progress(&self.lyrics.panel, now);
        if shown <= 0.0 {
            return None;
        }
        let (title, body, footer) = match self.lyrics.side {
            Side::Lyrics => {
                let shades = match theme::current_tone() {
                    theme::Tone::Dark => PANEL,
                    theme::Tone::Light => PANEL_LIGHT,
                };
                let (body, footer) =
                    self.lyrics_content(Style::LyricsPanel, line_colors(shades), turn);
                let footer = footer.map(|footer| {
                    container(footer.view(theme::text_tertiary())).padding(Padding {
                        top: 12.0,
                        right: PAD,
                        bottom: FOOT,
                        left: PAD,
                    })
                });
                ("Текст песни", body, footer)
            }
            Side::Queue => ("Очередь", self.queue_content(covers), None),
        };
        let header = row![
            container(theme::line(title, Style::Headline, theme::text_primary()))
                .width(Length::Fill),
            widgets::icon_button(
                Icon::Close,
                Size::S,
                false,
                Some(Lib(Message::Lyrics(Msg::Close)))
            ),
        ]
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 14.0,
            right: 12.0,
            bottom: 6.0,
            left: PAD,
        });
        let inner = column![header, body]
            .push(footer)
            .width(PANEL_WIDTH)
            .height(Length::Fill);
        Some(
            row![
                Space::new().width(super::PAGE_GAP * shown),
                container(inner)
                    .width(Length::Fixed(PANEL_WIDTH * shown))
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(theme::surface_1().into()),
                        border: iced::Border::default().rounded(super::PAGE_RADIUS),
                        ..container::Style::default()
                    })
                    .clip(true),
            ]
            .height(Length::Fill)
            .into(),
        )
    }

    /// Текст для полноэкранного плеера; `style` — размер строк.
    pub(super) fn lyrics_fullscreen(&self, style: Style, turn: f32) -> Element<'_, App> {
        let (body, footer) = self.lyrics_content(style, line_colors(FULLSCREEN), turn);
        let footer = footer.map(|footer| {
            container(footer.view(line_colors(FULLSCREEN).free)).padding(Padding::default().top(12))
        });
        container(column![body].push(footer).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Содержимое по состоянию и подпись источника внизу. `style` и `colors` —
    /// размер и цвета строк текста.
    fn lyrics_content(
        &self,
        style: Style,
        colors: Colors,
        turn: f32,
    ) -> (Element<'_, App>, Option<Footer>) {
        let Some(key) = self.lyrics_key() else {
            return (
                note(Icon::Lyrics, "Ничего не играет", "Включите трек", None),
                None,
            );
        };
        match self.lyrics.view_for(&key) {
            Some(Load::Ready(_, Outcome::Found(found))) => {
                let footer = footer(found);
                (self.lyrics_lines(found, &key, style, colors), Some(footer))
            }
            Some(Load::Ready(_, Outcome::Instrumental)) => (
                note(Icon::Lyrics, "Инструментал", "В этом треке нет слов", None),
                None,
            ),
            Some(Load::Ready(_, Outcome::Missing)) => (
                note(
                    Icon::Lyrics,
                    "Текста нет",
                    "Для этого трека текст не нашёлся",
                    None,
                ),
                None,
            ),
            Some(Load::Failed(_, text)) if !self.net_off => (
                note(
                    Icon::Offline,
                    "Не удалось получить текст",
                    text,
                    Some(widgets::action(
                        Kind::Primary,
                        Some(Icon::Retry),
                        "Повторить",
                        Some(Lib(Message::Lyrics(Msg::Retry))),
                    )),
                ),
                None,
            ),
            _ if self.net_off => (
                note(
                    Icon::Offline,
                    "Нет сети",
                    "Текст загрузится с интернетом",
                    None,
                ),
                None,
            ),
            // Идёт загрузка (или ответ про прошлый трек): спиннер.
            _ => (
                center(spinner(28.0, theme::text_secondary(), turn)).into(),
                None,
            ),
        }
    }

    fn lyrics_lines<'a>(
        &'a self,
        found: &'a Lyrics,
        key: &Key,
        style: Style,
        colors: Colors,
    ) -> Element<'a, App> {
        // В полноэкранном плеере поля вокруг текста уже есть.
        let pad = if matches!(style, Style::LyricsPanel) {
            PAD
        } else {
            0.0
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        let id = hasher.finish();
        if let Some(lines) = &found.synced {
            let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
            let times: Vec<u64> = lines.iter().map(|line| line.time_ms).collect();
            let seek = times.clone();
            return container(
                lyrics_view(texts, times, Some(self.lyrics_anchor()), style, colors, id).on_press(
                    move |index| {
                        let ms = seek.get(index).copied().unwrap_or(0);
                        Lib(Message::SeekTo(ms as f32 / 1000.0))
                    },
                ),
            )
            .padding([0.0, pad])
            .into();
        }
        let plain = found.plain.as_deref().unwrap_or_default();
        let texts: Vec<&str> = plain.lines().map(str::trim).collect();
        container(lyrics_view(texts, Vec::new(), None, style, colors, id))
            .padding([0.0, pad])
            .into()
    }
}

/// Цвета строк: основной текст, у каждой следующей доли бледнее. Прозрачность, а
/// не готовый цвет: в полноэкранном плеере под строками обложка.
fn line_colors((near, free): ([f32; 4], f32)) -> Colors {
    let text = theme::text_primary();
    // Своя прозрачность у текста тоже бывает: он проступает вместе с плеером.
    let shade = |share: f32| theme::alpha(text, text.a * share);
    Colors {
        active: text,
        near: near.map(shade),
        free: shade(free),
    }
}

/// Подпись источника внизу и, если есть, ссылка на страницу песни.
struct Footer {
    text: String,
    url: Option<String>,
}

impl Footer {
    fn view<'a>(self, color: Color) -> Element<'a, App> {
        let text = theme::line(self.text, Style::Caption, color);
        match self.url {
            Some(url) => row![
                text,
                widgets::link("Открыть".to_owned(), Style::Caption, App::OpenUrl(url)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            None => text.into(),
        }
    }
}

fn footer(found: &Lyrics) -> Footer {
    let kind = if found.synced.is_some() {
        "Синхронный текст"
    } else {
        "Текст"
    };
    Footer {
        text: format!("{kind} · {}", found.source.title()),
        // Ссылка только на страницу genius.com: адрес мог прийти из кэша.
        url: found
            .url
            .clone()
            .filter(|url| lyrics::genius::is_page_url(url)),
    }
}

/// Значок, заголовок, пояснение и, если нужно, кнопка — по центру.
pub(super) fn note<'a>(
    name: Icon,
    title: &'a str,
    text: impl iced::widget::text::IntoFragment<'a>,
    action: Option<Element<'a, App>>,
) -> Element<'a, App> {
    let mut content = column![
        icon(name, 40.0, theme::text_tertiary()),
        theme::line(title, Style::Title, theme::text_primary()),
        theme::label(text, Style::Secondary, theme::text_secondary())
            .center()
            .width(260),
    ]
    .spacing(12)
    .align_x(Alignment::Center);
    if let Some(action) = action {
        content = content.push(Space::new().height(4)).push(action);
    }
    center(content).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(track: &str, lrclib: bool) -> Key {
        Key {
            track: track.to_owned(),
            shown: track.to_owned(),
            lrclib,
            genius: false,
        }
    }

    #[test]
    fn side_panels_exclude_each_other() {
        // Закрыта: любая кнопка открывает свою панель.
        assert_eq!(
            next_side(false, Side::Lyrics, Side::Queue),
            (true, Side::Queue)
        );
        assert_eq!(
            next_side(false, Side::Queue, Side::Lyrics),
            (true, Side::Lyrics)
        );
        // Открыта своя: кнопка закрывает.
        assert_eq!(
            next_side(true, Side::Lyrics, Side::Lyrics),
            (false, Side::Lyrics)
        );
        assert_eq!(
            next_side(true, Side::Queue, Side::Queue),
            (false, Side::Queue)
        );
        // Открыта чужая: переключается на свою, остаётся открытой.
        assert_eq!(
            next_side(true, Side::Lyrics, Side::Queue),
            (true, Side::Queue)
        );
        assert_eq!(
            next_side(true, Side::Queue, Side::Lyrics),
            (true, Side::Lyrics)
        );
    }

    #[test]
    fn closed_panel_loads_nothing() {
        let state = State::new();
        assert!(!state.needs_load(false, Some(&key("1", true))));
        // Нет трека — грузить нечего.
        assert!(!state.needs_load(true, None));
        // Открыли — грузим.
        assert!(state.needs_load(true, Some(&key("1", true))));
    }

    #[test]
    fn same_key_is_not_loaded_twice() {
        let mut state = State::new();
        let one = key("1", true);
        state.load = Load::Loading(one.clone());
        assert!(!state.needs_load(true, Some(&one)));
        assert!(state.accept(&one, Ok(Outcome::Missing)));
        assert!(!state.needs_load(true, Some(&one)));
        // Упало — само не повторяется, только по «Повторить».
        state.load = Load::Failed(one.clone(), "x".to_owned());
        assert!(!state.needs_load(true, Some(&one)));
        state.load = Load::Idle;
        assert!(state.needs_load(true, Some(&one)));
    }

    #[test]
    fn track_or_setting_change_reloads() {
        let mut state = State::new();
        state.load = Load::Ready(key("1", true), Outcome::Missing);
        assert!(state.needs_load(true, Some(&key("2", true))));
        assert!(state.needs_load(true, Some(&key("1", false))));
    }

    #[test]
    fn stale_answer_is_ignored() {
        let mut state = State::new();
        let (old, new) = (key("1", true), key("2", true));
        state.load = Load::Loading(old.clone());
        // Трек сменился, пошла загрузка нового.
        state.load = Load::Loading(new.clone());
        assert!(!state.accept(&old, Ok(Outcome::Instrumental)));
        assert_eq!(state.load, Load::Loading(new.clone()));
        assert!(state.accept(&new, Err(LyricsError::Unavailable("нет сети".to_owned()))));
        assert_eq!(state.load, Load::Failed(new, "нет сети".to_owned()));
        // Ответ без запроса тоже не принимается.
        state.load = Load::Idle;
        assert!(!state.accept(&old, Ok(Outcome::Missing)));
        assert_eq!(state.load, Load::Idle);
    }

    #[test]
    fn view_for_other_key_is_loading() {
        let mut state = State::new();
        state.load = Load::Ready(key("1", true), Outcome::Missing);
        assert!(state.view_for(&key("1", true)).is_some());
        assert!(state.view_for(&key("2", true)).is_none());
    }

    #[test]
    fn footer_names_source_and_kind() {
        let found = Lyrics {
            source: lyrics::Source::LrcLib,
            synced: Some(vec![lyrics::Line {
                time_ms: 0,
                text: "a".to_owned(),
            }]),
            plain: None,
            url: None,
        };
        assert_eq!(footer(&found).text, "Синхронный текст · LRCLib");
        let plain = Lyrics {
            source: lyrics::Source::Yandex,
            synced: None,
            plain: Some("a".to_owned()),
            url: None,
        };
        assert_eq!(footer(&plain).text, "Текст · Яндекс");
        assert_eq!(footer(&plain).url, None);
        let genius = Lyrics {
            source: lyrics::Source::Genius,
            synced: None,
            plain: Some("a".to_owned()),
            url: Some("https://genius.com/a-lyrics".to_owned()),
        };
        let genius_footer = footer(&genius);
        assert_eq!(genius_footer.text, "Текст · Genius");
        assert_eq!(
            genius_footer.url.as_deref(),
            Some("https://genius.com/a-lyrics")
        );
        // Чужой адрес ссылкой не становится.
        let foreign = Lyrics {
            url: Some("https://evil.example/".to_owned()),
            ..genius
        };
        assert_eq!(footer(&foreign).url, None);
    }
}
