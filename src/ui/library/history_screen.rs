//! Вкладка «История»: что вы слушали, по данным сервера. Группы по дням,
//! внутри — контекст (альбом, плейлист, исполнитель, волна) и его треки.
//! Загружается при каждом открытии вкладки; показывается не больше
//! [`MAX_ROWS`] строк. Сервер показывает прослушивания с задержкой (а свои
//! отчёты `play-audio` он может и не учесть), поэтому всё, что зазвучало за
//! сеанс, сразу встаёт в начало своего дня ([`history::merge_days`]). Щелчок по треку играет с него в очереди из треков этой
//! группы, щелчок по контексту открывает его страницу, где она есть.

use std::sync::Arc;

use iced::widget::{Space, button, column, container, row};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Task};

use super::super::anim;
use super::super::covers::Covers;
use super::super::history::{self, LocalPlay};
use super::super::history_store;
use super::super::icons::{Icon, icon, spinner};
use super::super::queue::{ListKey, Queue};
use super::super::theme::{self, Style};
use super::super::widgets::{self, Kind};
use super::browse::{self, Body};
use super::copies::Link;
use super::pages::{Page, Target, no_network};
use super::{
    App, Effect, Failure, FailureKind, LIST_TOP, Lib, Library, Message, PAGE_TOP, Section,
    cover_art, state_block,
};
use crate::api::{self, HistoryContext, HistoryDay, Track};

/// Сколько строк показываем: длинная история окно не перегружает.
pub const MAX_ROWS: usize = 200;
/// Сторона обложки в строке.
const COVER: f32 = 44.0;
/// Высота любой строки списка: день, контекст, трек.
const HISTORY_ROW: f32 = 56.0;
/// Высота заголовка «История» над строками (с отступом сверху).
const HISTORY_TOP: f32 = PAGE_TOP - LIST_TOP + 44.0;
/// Высота тихой подписи про сервер под заголовком (когда она есть).
const NOTICE_HEIGHT: f32 = 40.0;
/// Поле строки слева: от него до края подсветки.
const ROW_PAD: f32 = 6.0;
/// Зазор под заголовком дня.
const DAY_GAP: f32 = 6.0;
/// Наибольшая ширина строк.
const HISTORY_WIDTH: f32 = 760.0;

/// Строка списка истории: заголовок дня, подпись контекста или трек
/// (номера дня, группы и трека в [`HistoryDay`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryRow {
    Day(usize),
    Context(usize, usize),
    Track(usize, usize, usize),
}

/// Строки истории подряд, как они идут на экране: не больше [`MAX_ROWS`]
/// треков.
fn history_rows(days: &[HistoryDay]) -> Vec<HistoryRow> {
    let mut rows = Vec::new();
    let mut tracks = 0;
    'days: for (day_index, day) in days.iter().enumerate() {
        rows.push(HistoryRow::Day(day_index));
        for (item_index, item) in day.items.iter().enumerate() {
            rows.push(HistoryRow::Context(day_index, item_index));
            for index in 0..item.tracks.len() {
                if tracks >= MAX_ROWS {
                    break 'days;
                }
                tracks += 1;
                rows.push(HistoryRow::Track(day_index, item_index, index));
            }
        }
    }
    rows
}

/// Контекст очереди из «Мне нравится» (и по умолчанию).
pub(super) fn liked_context() -> HistoryContext {
    HistoryContext::Liked
}

/// Свой плейлист «Мне нравится» с сервера (`kind` 3 у владельца `uid`)
/// становится контекстом «Мне нравится»: своя плитка, и на стыке с
/// прослушиваниями сеанса это одна группа.
fn mark_liked(days: &[HistoryDay], uid: u64) -> Vec<HistoryDay> {
    let uid = uid.to_string();
    let mut days = days.to_vec();
    for item in days.iter_mut().flat_map(|day| &mut day.items) {
        if matches!(&item.context, HistoryContext::Playlist { owner, kind, .. }
            if *owner == uid && kind == "3")
        {
            item.context = HistoryContext::Liked;
        }
    }
    days
}

/// Плитка контекста без обложки: значок на фоне (цвета — от акцента).
fn context_tile<'a>(
    name: Icon,
    color: Color,
    background: Background,
    radius: f32,
) -> Element<'a, App> {
    container(iced::widget::center(icon(name, COVER * 0.5, color)))
        .width(COVER)
        .height(COVER)
        .style(move |_| container::Style {
            background: Some(background),
            border: Border::default().rounded(radius),
            ..container::Style::default()
        })
        .into()
}

/// Состояние вкладки.
pub(super) enum HistoryLoad {
    Idle,
    Loading,
    Ready(Arc<Vec<HistoryDay>>),
    /// Готовая история осталась, но последнее обновление не удалось.
    Stale(Arc<Vec<HistoryDay>>, Failure),
    /// Сервер ни разу не ответил.
    Failed(Failure),
}

impl HistoryLoad {
    /// Что делать с состоянием при новой загрузке: готовое остаётся на экране
    /// (оно обновится, прежняя ошибка снимается), остальное — «загрузка».
    fn reloading(self) -> Self {
        match self {
            Self::Ready(days) | Self::Stale(days, _) => Self::Ready(days),
            _ => Self::Loading,
        }
    }

    /// Дни, которые прислал сервер (в том числе при сбое обновления).
    fn days(&self) -> Option<&Arc<Vec<HistoryDay>>> {
        match self {
            Self::Ready(days) | Self::Stale(days, _) => Some(days),
            _ => None,
        }
    }

    /// Ошибка последнего запроса к серверу.
    fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Stale(_, failure) | Self::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    /// Новый сбой: готовые дни остаются, ошибка запоминается.
    fn failed(self, failure: Failure) -> Self {
        match self {
            Self::Ready(days) | Self::Stale(days, _) => Self::Stale(days, failure),
            _ => Self::Failed(failure),
        }
    }
}

impl Library {
    /// Открытие вкладки и «Повторить»: запрашивает историю заново.
    pub(super) fn history_load(&mut self, http: Option<&reqwest::Client>) -> Task<Message> {
        let state = std::mem::replace(&mut self.server_history, HistoryLoad::Idle);
        self.server_history = state.reloading();
        self.history_serial = self.history_serial.wrapping_add(1);
        let serial = self.history_serial;
        let Some(http) = http.cloned() else {
            return Task::done(Message::HistoryLoaded(serial, Err(no_network())));
        };
        let token = self.token.clone();
        Task::perform(
            async move { api::fetch_history(&http, &token.access_token).await },
            move |result| {
                Message::HistoryLoaded(serial, result.map(Arc::new).map_err(Failure::from))
            },
        )
    }

    /// Ответ сервера. Ответ на прежний запрос (вкладку открыли заново)
    /// игнорируется; ошибка при обновлении готовой истории её не стирает, а
    /// запоминается для тихой подписи.
    pub(super) fn history_loaded(
        &mut self,
        serial: u64,
        result: Result<Arc<Vec<HistoryDay>>, Failure>,
    ) -> Option<Effect> {
        if serial != self.history_serial {
            return None;
        }
        match result {
            Ok(days) => {
                self.server_history = HistoryLoad::Ready(days);
                self.refresh_history_shown();
            }
            Err(failure) if failure.kind == FailureKind::Unauthorized => {
                self.server_history = HistoryLoad::Idle;
                return Some(Effect::Relogin);
            }
            Err(failure) => {
                let state = std::mem::replace(&mut self.server_history, HistoryLoad::Idle);
                self.server_history = state.failed(failure);
            }
        }
        None
    }

    /// Играть трек `index` группы `item` дня `day`: очередь становится из
    /// треков этой группы.
    pub(super) fn play_history_item(
        &mut self,
        day: usize,
        item: usize,
        index: usize,
    ) -> Option<Effect> {
        let group = self.history_shown.get(day)?.items.get(item)?;
        let tracks = group.tracks.clone();
        let id = tracks.get(index)?.id.clone();
        self.play_context = HistoryContext::History;
        self.chosen = Some(id);
        self.player.skipped = 0;
        self.queue = Some(Queue::new(ListKey::History, Arc::new(tracks), index));
        self.remember_source(&ListKey::History);
        self.start(index, 0.0)
    }

    /// Запоминает, откуда построена очередь `key`: страница альбома,
    /// плейлиста или исполнителя берётся из стопки, пока она там есть.
    pub(super) fn remember_context(&mut self, key: &ListKey) {
        self.play_context = match key {
            ListKey::Liked | ListKey::LikedFound(_) | ListKey::Detached | ListKey::Remote => {
                liked_context()
            }
            ListKey::Wave => HistoryContext::Wave,
            ListKey::Downloaded | ListKey::DownloadedFound(_) => {
                HistoryContext::Other("Скачанное".to_owned())
            }
            ListKey::LocalFound(_) => HistoryContext::Other("Поиск".to_owned()),
            ListKey::History => HistoryContext::History,
            // Восстановленная очередь помнит свой контекст сама.
            ListKey::Restored => self.play_context.clone(),
            ListKey::TopTracks(_) => HistoryContext::Other("Топ месяца".to_owned()),
            ListKey::SearchTracks(_) | ListKey::SearchAll(_) | ListKey::SearchBest(_) => {
                HistoryContext::Other("Поиск".to_owned())
            }
            ListKey::Album(serial)
            | ListKey::Playlist(serial)
            | ListKey::ArtistPopular(serial)
            | ListKey::ArtistTracks(serial) => self
                .page_context(*serial)
                .unwrap_or_else(|| HistoryContext::Other("Подборка".to_owned())),
        };
    }

    /// Контекст страницы `serial` из стопки.
    fn page_context(&self, serial: u64) -> Option<HistoryContext> {
        let entry = self.stack.iter().find(|entry| entry.serial == serial)?;
        Some(match &entry.page {
            Page::Album { id, load } => HistoryContext::Album {
                id: id.clone(),
                title: load
                    .ready()
                    .map_or_else(|| "Альбом".to_owned(), |view| view.card.title.clone()),
            },
            Page::Playlist { owner, kind, load } => HistoryContext::Playlist {
                owner: owner.clone(),
                kind: kind.clone(),
                title: load
                    .ready()
                    .map_or_else(|| "Плейлист".to_owned(), |view| view.card.title.clone()),
            },
            Page::Artist { id, load } => HistoryContext::Artist {
                id: id.clone(),
                name: load
                    .ready()
                    .map_or_else(|| "Исполнитель".to_owned(), |view| view.card.name.clone()),
            },
            Page::ArtistTracks { id, name, .. } => HistoryContext::Artist {
                id: id.clone(),
                name: name.clone(),
            },
            Page::TopArtists { .. } => return None,
        })
    }

    /// Трек зазвучал: сразу в «Историю», не дожидаясь сервера.
    pub(super) fn history_note_play(&mut self) {
        let Some(track) = self.now_playing.clone() else {
            return;
        };
        let context = if self.in_wave() {
            HistoryContext::Wave
        } else {
            self.play_context.clone()
        };
        self.local_plays.record(LocalPlay {
            track,
            context,
            date: api::today_utc(),
            at: history_store::unix_now(),
            device: None,
        });
        self.refresh_history_shown();
        self.save_local_plays();
        // Через минуту журнал уйдёт на другие устройства одной выгрузкой.
        let upload = self.hsync_note_play();
        self.tasks.push(upload);
    }

    /// Прослушивания прошлых запусков прочитаны: встают перед нынешними.
    /// Если за это время что-то зазвучало, файл сразу дописывается.
    pub(super) fn local_plays_loaded(&mut self, plays: Vec<LocalPlay>) {
        if self.plays_restored {
            return;
        }
        let played_meanwhile = self.local_plays.plays().next().is_some();
        self.local_plays.restore(plays);
        self.plays_restored = true;
        self.refresh_history_shown();
        // Журнал прочитан целиком: теперь его можно выгружать.
        self.hsync_journal_ready();
        if played_meanwhile {
            self.save_local_plays();
        }
    }

    /// Сохраняет прослушивания в фоне (только после чтения файла).
    fn save_local_plays(&mut self) {
        let Some(path) = self.plays_file.clone().filter(|_| self.plays_restored) else {
            return;
        };
        let serial = history_store::next_serial();
        self.tasks.push(Task::perform(
            history_store::save_in_background(path, self.local_plays.snapshot(), serial),
            |()| Message::Noop,
        ));
    }

    /// Пересобирает вкладку «История»: сервер плюс сеанс.
    pub(super) fn refresh_history_shown(&mut self) {
        let server = match self.server_history.days() {
            Some(days) => mark_liked(days, self.status.account().uid),
            None => Vec::new(),
        };
        // Свои прослушивания плюс чужие (с других устройств), если они есть.
        self.history_shown = Arc::new(match self.hsync_merged() {
            Some(merged) => history::merge_days(&server, merged.iter()),
            None => history::merge_days(&server, self.local_plays.plays()),
        });
        self.hsync_trace_shown();
    }

    /// Треки серверной истории подряд, свежие первыми (как пришли). Пока она
    /// не загрузилась или не загрузилась вовсе — пусто.
    pub(super) fn server_recent(&self) -> Vec<&Track> {
        let Some(days) = self.server_history.days() else {
            return Vec::new();
        };
        days.iter()
            .flat_map(|day| &day.items)
            .flat_map(|item| &item.tracks)
            .collect()
    }

    /// Крутится спиннер загрузки истории: только если показывать нечего (при
    /// непустом журнале список виден сразу, загрузка — тихая подпись).
    pub fn history_loading(&self) -> bool {
        self.section == Section::History
            && self.stack.is_empty()
            && self.history_shown.is_empty()
            && matches!(
                self.server_history,
                HistoryLoad::Idle | HistoryLoad::Loading
            )
    }

    /// Нужна ли подпись про сервер под заголовком: идёт загрузка или
    /// последний запрос упал (при показанном списке).
    fn history_notice(&self) -> bool {
        self.server_history.failure().is_some()
            || matches!(
                self.server_history,
                HistoryLoad::Idle | HistoryLoad::Loading
            )
            || self.history_sync_error().is_some()
    }

    /// Обложки видимых строк (для загрузки).
    pub fn history_covers(&self) -> Vec<&str> {
        self.history_shown
            .iter()
            .flat_map(|day| &day.items)
            .flat_map(|item| &item.tracks)
            .take(MAX_ROWS)
            .filter_map(|track| self.art_track(track).cover_uri.as_deref())
            .collect()
    }

    pub(super) fn history_view<'a>(&'a self, covers: &'a Covers, turn: f32) -> Element<'a, App> {
        // Есть что показать (сеанс, журнал, ответ сервера) — показываем список,
        // а состояние сервера уходит в тихую подпись под заголовком.
        if !self.history_shown.is_empty() {
            return self.history_list(covers, &self.history_shown);
        }
        if self.net_off && !matches!(self.server_history, HistoryLoad::Ready(_)) {
            return self.nonet_block("История аккаунта загрузится с интернетом.");
        }
        match &self.server_history {
            HistoryLoad::Idle | HistoryLoad::Loading => container(iced::widget::center(
                column![
                    spinner(40.0, theme::accent(), turn),
                    theme::line("Загружаем историю…", Style::Body, theme::text_secondary()),
                ]
                .spacing(14)
                .align_x(Alignment::Center),
            ))
            .into(),
            HistoryLoad::Failed(failure) | HistoryLoad::Stale(_, failure) => state_block(
                widgets::badge(Icon::Offline, theme::error(), theme::error_soft()),
                "Не удалось загрузить историю",
                failure.text.clone(),
                widgets::action(
                    Kind::Primary,
                    Some(Icon::Retry),
                    "Повторить",
                    Some(Lib(Message::HistoryReload)),
                ),
            ),
            HistoryLoad::Ready(_) => state_block(
                widgets::badge(Icon::History, theme::text_secondary(), theme::surface_2()),
                "История пуста",
                "Здесь появятся треки, которые вы слушали".to_owned(),
                Space::new().into(),
            ),
        }
    }

    /// Тихая подпись под заголовком: загрузка или сбой последнего запроса.
    fn history_notice_row(&self) -> Element<'_, App> {
        // Одна строка: ошибка сервера главнее, затем загрузка, затем сбой
        // обновления с других устройств.
        let loading = matches!(
            self.server_history,
            HistoryLoad::Idle | HistoryLoad::Loading
        );
        let (text, retry) = match (self.server_history.failure(), self.history_sync_error()) {
            _ if self.net_off => (
                "Нет сети: показано то, что есть на устройстве".to_owned(),
                None,
            ),
            (Some(failure), _) => (
                format!("Не удалось обновить историю с сервера: {}", failure.text),
                Some(Message::HistoryReload),
            ),
            (None, _) if loading => ("Загружаем историю с сервера…".to_owned(), None),
            (None, Some(error)) => (
                format!("Не удалось обновить историю с других устройств: {error}"),
                Some(Message::HistorySync(super::history_sync::Msg::Retry)),
            ),
            (None, None) => ("Загружаем историю с сервера…".to_owned(), None),
        };
        let mut line = row![
            container(theme::line(text, Style::Secondary, theme::text_secondary()))
                .width(Length::Fill)
                .clip(true)
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if let Some(retry) = retry {
            line = line.push(widgets::action(
                Kind::Secondary,
                Some(Icon::Retry),
                "Повторить",
                Some(Lib(retry)),
            ));
        }
        container(line)
            .height(NOTICE_HEIGHT)
            .align_y(Alignment::Center)
            .into()
    }

    /// Размеры списка истории для общего прокручиваемого списка: строки
    /// одной высоты, сверху заголовок «История» (и подпись про сервер, если
    /// она есть: её высота входит в `top`, чтобы строки не съезжали).
    pub(super) fn history_body(&self) -> Body {
        let notice = if self.history_notice() {
            NOTICE_HEIGHT
        } else {
            0.0
        };
        Body {
            top: HISTORY_TOP + notice,
            rows: history_rows(&self.history_shown).len(),
            row: HISTORY_ROW,
        }
    }

    /// Список истории. Строится только видимая часть (как «Мне нравится»):
    /// иначе все строки собирались и раскладывались бы на каждом кадре
    /// анимации, и переход на вкладку подтормаживал.
    fn history_list<'a>(&'a self, covers: &'a Covers, days: &'a [HistoryDay]) -> Element<'a, App> {
        let today = api::today_utc();
        let rows = history_rows(days);
        let title = container(theme::line(
            "История",
            Style::Display,
            theme::text_primary(),
        ))
        .padding(Padding::default().top(PAGE_TOP - LIST_TOP))
        .height(HISTORY_TOP);
        let mut head = column![title];
        if self.history_notice() {
            head = head.push(self.history_notice_row());
        }
        let head = browse::inset(head).into();
        self.scroller(self.history_body(), Some(head), move |index| {
            let element: Element<'a, App> = match *rows.get(index)? {
                HistoryRow::Day(day) => container(theme::line(
                    api::day_label(days.get(day)?.date, today),
                    Style::Title,
                    theme::text_primary(),
                ))
                .height(Length::Fill)
                .align_y(Alignment::End)
                .padding(Padding::default().bottom(DAY_GAP))
                .into(),
                HistoryRow::Context(day, item) => {
                    let item = days.get(day)?.items.get(item)?;
                    self.context_row(covers, &item.context, item.tracks.first())
                }
                HistoryRow::Track(day, item, index) => {
                    let date = days.get(day)?.date;
                    let track = days.get(day)?.items.get(item)?.tracks.get(index)?;
                    self.history_track_row(
                        covers,
                        track,
                        self.history_device(date, &track.id),
                        Lib(Message::PlayHistoryItem(day, item, index)),
                    )
                }
            };
            Some(browse::inset(container(element).max_width(HISTORY_WIDTH)).into())
        })
    }

    /// Подпись контекста: обложка первого трека и название; щелчок — страница
    /// альбома, плейлиста или исполнителя, «Мне нравится». У волны и «Мне
    /// нравится» вместо обложки трека своя плитка в цвет акцента.
    fn context_row<'a>(
        &'a self,
        covers: &'a Covers,
        context: &HistoryContext,
        first: Option<&'a Track>,
    ) -> Element<'a, App> {
        let open = match context {
            HistoryContext::Album { id, .. } => Some(Message::Open(Target::Album(id.clone()))),
            HistoryContext::Artist { id, .. } => Some(Message::Open(Target::Artist(id.clone()))),
            HistoryContext::Playlist { owner, kind, .. } => Some(Message::Open(Target::Playlist {
                owner: owner.clone(),
                kind: kind.clone(),
            })),
            HistoryContext::Liked => Some(Message::Nav(Section::Liked)),
            HistoryContext::Wave | HistoryContext::History | HistoryContext::Other(_) => None,
        };
        let cover: Element<'a, App> = match (context, first) {
            (HistoryContext::Wave, _) => context_tile(
                Icon::Wave,
                theme::accent_text(),
                theme::accent_soft().into(),
                widgets::RADIUS_S,
            ),
            (HistoryContext::Liked, _) => context_tile(
                Icon::HeartFilled,
                theme::on_accent(),
                theme::liked_tile(),
                widgets::RADIUS_S,
            ),
            (HistoryContext::History, _) => context_tile(
                Icon::History,
                theme::text_secondary(),
                theme::surface_3().into(),
                widgets::RADIUS_S,
            ),
            (_, Some(track)) => widgets::cover(
                cover_art(covers, self.shown(track)),
                COVER,
                widgets::RADIUS_S,
            ),
            _ => widgets::block(COVER, COVER, theme::surface_3(), widgets::RADIUS_S),
        };
        let content = row![
            container(cover).width(COVER).height(COVER).clip(true),
            theme::line(context.label(), Style::BodyStrong, theme::text_primary()),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let content = container(content).padding([6.0, ROW_PAD]);
        match open {
            Some(open) => button(content)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(Lib(open))
                .into(),
            None => content.into(),
        }
    }

    /// Строка трека: обложка, название, исполнитель, сердце, длительность.
    fn history_track_row<'a>(
        &'a self,
        covers: &'a Covers,
        original: &'a Track,
        device: Option<&'a str>,
        play: App,
    ) -> Element<'a, App> {
        let track = self.shown(original);
        let liked = self.liked.contains(&original.id);
        let heart = widgets::icon_button(
            if liked {
                Icon::HeartFilled
            } else {
                Icon::Heart
            },
            widgets::Size::S,
            liked,
            Some(Lib(Message::ToggleLike(original.clone()))),
        );
        let link = self.link(original);
        let no_net = self.net_off && !self.track_playable(original);
        let playable = link != Link::Gone || track.id != original.id;
        let (title_color, other_color) = if playable && !no_net {
            (theme::text_primary(), theme::text_secondary())
        } else {
            (theme::text_disabled(), theme::text_disabled())
        };
        // Метка перед названием: «Копия» или «Недоступен».
        let mut name = row![].spacing(6).align_y(Alignment::Center);
        if let Some(tag) = super::copies::tag(link) {
            name = name.push(tag);
        }
        let name = name.push(
            container(theme::line(
                track.display_title(),
                Style::BodyMedium,
                title_color,
            ))
            .clip(true),
        );
        // Исполнители, а у трека с другого устройства — ещё и его имя.
        let mut artists = row![].align_y(Alignment::Center);
        if self.is_offline(original) {
            artists = artists
                .push(super::browse::saved_mark())
                .push(Space::new().width(6));
        }
        artists = artists.push(theme::line(
            track.artists_text(),
            Style::Secondary,
            other_color,
        ));
        if let Some(device) = device {
            artists = artists.push(theme::line(
                format!(" · {device}"),
                Style::Secondary,
                theme::text_tertiary(),
            ));
        }
        let artists = container(artists).clip(true);
        let cover = {
            let _ink = theme::Ink::enter(if no_net {
                super::browse::DIM_COVER
            } else {
                1.0
            });
            widgets::cover(
                cover_art(covers, self.art_track(original)),
                COVER,
                widgets::RADIUS_S,
            )
        };
        let content = row![
            cover,
            column![name, artists].spacing(1).width(Length::Fill),
            heart,
            theme::line(
                track.duration_text(),
                Style::Secondary,
                theme::text_tertiary()
            )
            .width(48)
            .align_x(Alignment::End),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let row = button(content)
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0,
                right: 12.0,
                bottom: 6.0,
                left: ROW_PAD,
            })
            .style(|_, status| button::Style {
                background: match status {
                    button::Status::Pressed => Some(theme::surface_3().into()),
                    _ => None,
                },
                border: Border::default().rounded(widgets::RADIUS_M),
                ..button::Style::default()
            })
            .on_press_maybe((!no_net).then_some(play));
        anim::hover_fill(
            row,
            theme::clear(theme::surface_2()),
            theme::surface_2(),
            widgets::RADIUS_M,
        )
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(owner: &str, kind: &str) -> HistoryContext {
        HistoryContext::Playlist {
            owner: owner.to_owned(),
            kind: kind.to_owned(),
            title: "Плейлист".to_owned(),
        }
    }

    fn track(id: usize) -> Track {
        Track {
            id: id.to_string(),
            title: None,
            version: None,
            artists: Vec::new(),
            album_id: None,
            album_title: None,
            duration: None,
            available: true,
            cover_uri: None,
            warning: crate::api::Warning::None,
            loudness: None,
            lyrics: None,
        }
    }

    #[test]
    fn history_rows_follow_the_screen_and_stop_at_the_limit() {
        let item = |count: usize| api::HistoryItem {
            context: HistoryContext::Wave,
            tracks: (0..count).map(track).collect(),
        };
        let days = [
            HistoryDay {
                date: Some((2026, 11, 14)),
                items: vec![item(2), item(1)],
            },
            HistoryDay {
                date: Some((2026, 11, 13)),
                items: vec![item(1)],
            },
        ];
        assert_eq!(
            history_rows(&days),
            [
                HistoryRow::Day(0),
                HistoryRow::Context(0, 0),
                HistoryRow::Track(0, 0, 0),
                HistoryRow::Track(0, 0, 1),
                HistoryRow::Context(0, 1),
                HistoryRow::Track(0, 1, 0),
                HistoryRow::Day(1),
                HistoryRow::Context(1, 0),
                HistoryRow::Track(1, 0, 0),
            ]
        );
        // Треков не больше MAX_ROWS, как и раньше.
        let long = [HistoryDay {
            date: None,
            items: vec![item(MAX_ROWS + 50)],
        }];
        let tracks = history_rows(&long)
            .iter()
            .filter(|row| matches!(row, HistoryRow::Track(..)))
            .count();
        assert_eq!(tracks, MAX_ROWS);
    }

    #[test]
    fn own_liked_playlist_becomes_liked_context() {
        let item = |context| api::HistoryItem {
            context,
            tracks: Vec::new(),
        };
        let days = [HistoryDay {
            date: Some((2026, 11, 14)),
            items: vec![
                item(playlist("42", "3")),
                // Чужой «Мне нравится» и свой другой плейлист — как есть.
                item(playlist("7", "3")),
                item(playlist("42", "1000")),
                item(HistoryContext::Wave),
            ],
        }];
        let contexts: Vec<HistoryContext> = mark_liked(&days, 42)
            .into_iter()
            .flat_map(|day| day.items)
            .map(|item| item.context)
            .collect();
        assert_eq!(
            contexts,
            [
                HistoryContext::Liked,
                playlist("7", "3"),
                playlist("42", "1000"),
                HistoryContext::Wave,
            ]
        );
        assert_eq!(liked_context().label(), "Мне нравится");
    }

    fn server_days(ids: &[usize]) -> Arc<Vec<HistoryDay>> {
        Arc::new(vec![HistoryDay {
            date: Some(api::today_utc()),
            items: vec![api::HistoryItem {
                context: HistoryContext::Wave,
                tracks: ids.iter().copied().map(track).collect(),
            }],
        }])
    }

    fn failure(text: &str) -> Failure {
        Failure {
            kind: FailureKind::Offline,
            text: text.to_owned(),
        }
    }

    fn shown_ids(library: &Library) -> Vec<String> {
        library
            .history_shown
            .iter()
            .flat_map(|day| &day.items)
            .flat_map(|item| &item.tracks)
            .map(|track| track.id.clone())
            .collect()
    }

    /// Библиотека с одним прослушиванием за сеанс (трек «5»).
    fn library_with_local_play() -> Library {
        let mut library = super::super::tests::test_library();
        library.local_plays_loaded(vec![LocalPlay {
            track: track(5),
            context: HistoryContext::Wave,
            date: api::today_utc(),
            at: 0,
            device: None,
        }]);
        library
    }

    #[test]
    fn first_load_failure_keeps_the_local_list_and_remembers_the_error() {
        let mut library = library_with_local_play();
        library.history_serial = 1;
        library.server_history = HistoryLoad::Loading;
        // Пока грузится, список уже виден, спиннера нет, подпись есть.
        assert_eq!(shown_ids(&library), ["5"]);
        assert!(!library.history_loading());
        assert!(library.history_notice());
        let _ = library.history_loaded(1, Err(failure("нет сети")));
        assert!(matches!(&library.server_history, HistoryLoad::Failed(f) if f.text == "нет сети"));
        assert_eq!(shown_ids(&library), ["5"]);
        assert!(library.history_notice());
        assert!(library.history_body().top > HISTORY_TOP);
        assert_eq!(library.history_body().rows, 3);
        // Играть и грузить обложки можно, пока список показан.
        assert!(library.history_covers().is_empty());
        assert!(library.play_history_item(0, 0, 0).is_some());
        assert_eq!(
            library.queue.as_ref().map(|queue| queue.key.clone()),
            Some(ListKey::History)
        );
        assert_eq!(library.play_context, HistoryContext::History);
        assert_eq!(library.wave.source, "История");
        assert!(library.server_recent().is_empty());
    }

    #[test]
    fn success_after_failure_clears_the_error() {
        let mut library = library_with_local_play();
        library.history_serial = 1;
        let _ = library.history_loaded(1, Err(failure("нет сети")));
        library.history_serial = 2;
        let _ = library.history_loaded(2, Ok(server_days(&[7])));
        assert!(matches!(library.server_history, HistoryLoad::Ready(_)));
        assert!(library.server_history.failure().is_none());
        assert!(!library.history_notice());
        assert_eq!(library.history_body().top, HISTORY_TOP);
        assert_eq!(shown_ids(&library), ["5", "7"]);
    }

    #[test]
    fn failed_refresh_keeps_server_days() {
        let mut library = library_with_local_play();
        library.history_serial = 1;
        let _ = library.history_loaded(1, Ok(server_days(&[7])));
        library.history_serial = 2;
        let _ = library.history_loaded(2, Err(failure("сбой")));
        assert!(matches!(&library.server_history, HistoryLoad::Stale(_, f) if f.text == "сбой"));
        assert_eq!(shown_ids(&library), ["5", "7"]);
        assert_eq!(library.server_recent().len(), 1);
        assert!(library.history_notice());
        // Повторный запрос снимает подпись, но дни остаются.
        let state = std::mem::replace(&mut library.server_history, HistoryLoad::Idle);
        library.server_history = state.reloading();
        assert!(matches!(library.server_history, HistoryLoad::Ready(_)));
        assert!(!library.history_notice());
    }

    #[test]
    fn failure_with_nothing_to_show_stays_full_screen() {
        let mut library = super::super::tests::test_library();
        library.history_serial = 1;
        library.server_history = HistoryLoad::Loading;
        assert!(library.history_shown.is_empty());
        let _ = library.history_loaded(1, Err(failure("нет сети")));
        assert!(matches!(library.server_history, HistoryLoad::Failed(_)));
        assert!(library.history_shown.is_empty());
        assert_eq!(library.history_body().rows, 0);
    }
}
