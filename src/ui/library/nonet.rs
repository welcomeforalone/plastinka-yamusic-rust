//! Работа без сети в окне: вход в режим и выход из него, список «Мне
//! нравится» из снимка и что играть. Решает, когда это делать, приложение
//! (`crate::ui::nonet`).

use std::sync::Arc;
use std::time::Instant;

use iced::widget::{Space, button, column, container, row};
use iced::{Alignment, Border, Element, Length, Task};

use super::{
    App, Effect, Lib, Library, Likes, Message, SEARCH_WIDTH, Section, browse, list_header, pages,
    search_box_with, state_block, wave,
};
use crate::api::{self, AccountStatus, OfflinePermit, PlaybackPermit, Track};
use crate::player::{PlayError, Sound};
use crate::plugins::fckcensor::Decision;
use crate::plugins::restored::own_track;
use crate::ui::covers::Covers;
use crate::ui::icons::{Icon, icon};
use crate::ui::queue::ListKey;
use crate::ui::theme::{self, Style};
use crate::ui::widgets::{self, Kind};
use crate::ui::{Failure, FailureKind, anim, filter};

/// Строка над списком, пока сети нет.
pub(super) const BANNER: &str = "Нет сети: играют скачанные треки";
pub(super) const NOTHING_LEFT: &str = "Нет сети: дальше в очереди нет скачанных треков";
const NEEDS_NET: &str = "Нет сети: это заработает после подключения";
const NO_NET: &str = "Нет сети";
/// Высота плашки вместе с отступами.
const BANNER_HEIGHT: f32 = 52.0;
/// Высота блока над найденным без сети.
const FOUND_HEAD: f32 = 12.0 + browse::LIST_HEADER;

/// Нажатие, которое без сети не выполнить: это запись в аккаунт. Сердца треков
/// из списка FckCensor хранятся на устройстве и работают.
fn needs_network(message: &Message) -> bool {
    match message {
        Message::ToggleLike(track) => !own_track(&track.id),
        Message::ToggleArtistLike(_) | Message::PlayCard(_) | Message::Wave(wave::Msg::Dislike) => {
            true
        }
        _ => false,
    }
}

/// Сообщение говорит, что список не загрузился из-за сети.
pub(super) fn lost_network(message: &Message) -> bool {
    let offline = |failure: &Failure| failure.kind == FailureKind::Offline;
    match message {
        Message::LikesLoaded(Err(failure)) => offline(failure),
        Message::SearchLoaded(_, _, _, Err(failure)) => offline(failure),
        Message::PageLoaded(
            _,
            _,
            pages::Loaded::Album(Err(failure))
            | pages::Loaded::Playlist(Err(failure))
            | pages::Loaded::Artist(Err(failure))
            | pages::Loaded::Tracks(Err(failure))
            | pages::Loaded::Top(Err(failure)),
        ) => offline(failure),
        Message::CollectionLoaded(
            pages::Collected::Playlists(Err(failure))
            | pages::Collected::Albums(Err(failure))
            | pages::Collected::Artists(Err(failure)),
        ) => offline(failure),
        _ => false,
    }
}

impl Library {
    /// Режим «без сети»: играют только копии.
    pub fn is_net_off(&self) -> bool {
        self.net_off
    }

    /// Сколько копий на устройстве.
    pub fn copies_count(&self) -> usize {
        self.off.count()
    }

    pub fn account_uid(&self) -> u64 {
        self.status.account().uid
    }

    /// Пропуск окна, запущенного без сети: для системного плеера.
    pub fn offline_permit(&self) -> Option<&OfflinePermit> {
        self.offline_permit.as_ref()
    }

    /// Один понятный тост вместо запроса и сырой ошибки.
    pub(super) fn refused_without_network(&self, message: &Message) -> Option<Effect> {
        (self.net_off && needs_network(message)).then(|| Effect::Toast(NEEDS_NET.to_owned()))
    }

    /// Случилась сетевая ошибка: пора проверить, есть ли сеть. Один раз.
    pub fn take_net_check(&mut self) -> bool {
        std::mem::take(&mut self.net_check)
    }

    /// Проверка показала, что сеть есть: трек, который до неё не открылся, сам
    /// уже не включится.
    pub fn net_confirmed(&mut self) {
        self.retry_offline = false;
    }

    /// Плеер не смог взять звук из-за сети.
    pub(super) fn note_play_error(&mut self, error: &PlayError) {
        if !self.net_off
            && matches!(
                error,
                PlayError::Offline(_) | PlayError::Network(_) | PlayError::Link(_)
            )
        {
            self.net_check = true;
            self.retry_offline = true;
        }
    }

    /// Копия, из которой без сети играет трек.
    pub(super) fn offline_sound(&self, track: &Track) -> Decision {
        let wanted = match self.decide_online(track) {
            Decision::Play(Sound::Track(id)) => Some(id),
            // Прямая ссылка из списка: копия под своим ключом.
            Decision::Play(Sound::Url(_)) => Some(crate::offline::url_key(&track.id)),
            _ => None,
        };
        match self.off.copy_for(&track.id, wanted.as_deref()) {
            Some(id) => Decision::Play(Sound::Track(id)),
            None => Decision::Silent,
        }
    }

    /// Сети нет: только копии. Загрузки прерываются, играющее из памяти
    /// доигрывает. Задачи уйдут со следующим `update`.
    pub fn go_offline(&mut self) -> Option<Effect> {
        if self.net_off {
            return None;
        }
        self.net_off = true;
        self.net_check = false;
        self.banner.go_mut(true, Instant::now());
        if let Ok(engine) = &self.engine {
            engine.copies_only();
        }
        self.off.network_lost();
        self.refresh_local_search();
        if !matches!(self.likes, Likes::Ready(_)) {
            let snapshot = self.offline_load_snapshot();
            self.tasks.push(snapshot);
        }
        // Трек, который только что не открылся: его копия или следующий.
        if std::mem::take(&mut self.retry_offline) && !self.player.loaded {
            match &self.queue {
                Some(queue) => {
                    let (index, from) = (queue.current, self.player.position);
                    self.start(index, from)
                }
                None => None,
            }
        } else {
            None
        }
    }

    /// Сеть и Плюс на месте: поток снова доступен, списки перечитываются,
    /// играющий трек не прерывается. Задачи уйдут со следующим `update`.
    pub fn go_online(&mut self, permit: &PlaybackPermit, status: AccountStatus) {
        self.net_off = false;
        self.net_check = false;
        self.retry_offline = false;
        self.banner.go_mut(false, Instant::now());
        self.offline_permit = None;
        self.status = status;
        if let Ok(engine) = &self.engine {
            engine.allow_stream(permit);
        }
        self.off.network_back();
        let http = self.http.clone();
        let http = http.as_ref();
        self.keep_likes = matches!(self.likes, Likes::Ready(_));
        let likes = self.load_likes(http);
        let history = self.history_load(http);
        let stations = self.wave_load_stations();
        let avatar = self.avatar_load(http);
        let screen = self.reload_screen(http);
        self.tasks
            .extend([likes, history, stations, avatar, screen]);
    }

    /// То, что не загрузилось без сети и открыто сейчас, загружается само.
    fn reload_screen(&mut self, http: Option<&reqwest::Client>) -> Task<Message> {
        self.collections.forget_unready();
        self.lyrics_retry();
        let mut tasks = Vec::new();
        if self.page_unready() {
            tasks.push(self.retry_page(http));
        } else if self.stack.is_empty() {
            tasks.push(self.load_collection(self.section, false, http));
        }
        // Набранное без сети ищется в каталоге.
        if !self.search.input.trim().is_empty() {
            tasks.push(self.search_settled(None, http));
        }
        Task::batch(tasks)
    }

    /// Спокойное «Нет сети» со ссылкой на «Скачанное».
    pub(super) fn nonet_block<'a>(&self, text: &str) -> Element<'a, App> {
        state_block(
            widgets::badge(Icon::Offline, theme::text_secondary(), theme::surface_2()),
            NO_NET,
            text.to_owned(),
            widgets::action(
                Kind::Secondary,
                Some(Icon::Download),
                "Скачанное",
                Some(Lib(Message::Nav(Section::Downloaded))),
            ),
        )
    }

    /// «Моя волна» без сети.
    pub(super) fn nonet_wave<'a>(&self) -> Element<'a, App> {
        let shuffle = (!self.off.downloaded().is_empty())
            .then(|| Lib(Message::ShuffleList(ListKey::Downloaded)));
        state_block(
            widgets::badge(Icon::Offline, theme::text_secondary(), theme::surface_2()),
            NO_NET,
            "Моя волна без сети не играет".to_owned(),
            widgets::action(
                Kind::Primary,
                Some(Icon::Shuffle),
                "Перемешать скачанное",
                shuffle,
            ),
        )
    }

    /// Строки над найденным без сети.
    pub(super) fn local_search_top(&self) -> f32 {
        FOUND_HEAD
    }

    /// Поиск без сети: по «Мне нравится» и скачанному, без запросов.
    pub(super) fn nonet_search<'a>(&'a self, covers: &'a Covers) -> Element<'a, App> {
        let side = super::page_side(self.panel_width);
        let field = search_box_with(
            pages::CATALOG_SEARCH_ID,
            "Поиск по скачанному и «Мне нравится»",
            &self.search.input,
            |text| Lib(Message::SearchInput(text)),
            Lib(Message::ClearCatalogSearch),
        );
        let note = theme::line(
            "Нет сети: поиск по «Мне нравится» и скачанному",
            Style::Secondary,
            theme::text_secondary(),
        );
        let head = column![container(field).max_width(SEARCH_WIDTH), note]
            .spacing(12)
            .padding(iced::Padding {
                top: super::PAGE_TOP,
                right: side,
                bottom: 8.0,
                left: side,
            });
        let found = &self.down.found;
        let body: Element<'a, App> = if found.is_empty() {
            let text = if self.search.input.trim().is_empty() {
                "Введите название трека или исполнителя."
            } else {
                "Ничего не нашлось."
            };
            state_block(
                widgets::badge(Icon::Search, theme::text_secondary(), theme::surface_2()),
                "Поиск",
                text.to_owned(),
                Space::new().into(),
            )
        } else {
            let key = ListKey::LocalFound(self.search.input.clone());
            let top = column![
                Space::new().height(12),
                browse::inset(list_header(self.panel_width))
            ];
            self.scroller(self.body(), Some(top.into()), move |index| {
                let track = found.get(index)?;
                Some(browse::inset(self.track_row(&key, index, index + 1, track, covers)).into())
            })
        };
        column![head, body].into()
    }

    /// Плашка «Нет сети» над страницей; нажатие открывает «Скачанное». Сеть
    /// есть и плашка ушла — пустое место, а не `None`: `None` колонка
    /// пропускает, страница стала бы другим ребёнком и потеряла бы прокрутку и
    /// фокус поиска.
    pub(super) fn net_banner<'a>(&self, now: Instant) -> Element<'a, App> {
        let shown = anim::progress(&self.banner, now);
        if shown <= 0.0 {
            return Space::new().into();
        }
        let content = row![
            icon(Icon::Offline, 18.0, theme::accent_text()),
            theme::line(BANNER, Style::BodyMedium, theme::text_primary()),
            Space::new().width(Length::Fill),
            icon(Icon::Download, 16.0, theme::text_secondary()),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let banner = button(content)
            .width(Length::Fill)
            .padding([9, 14])
            .style(|_, status| button::Style {
                background: Some(match status {
                    button::Status::Pressed => theme::surface_4().into(),
                    button::Status::Hovered => theme::surface_3().into(),
                    _ => theme::surface_2().into(),
                }),
                border: Border::default().rounded(widgets::RADIUS_M),
                ..button::Style::default()
            })
            .on_press(Lib(Message::Nav(Section::Downloaded)));
        let padded = container(banner).padding([8, 12]);
        container(padded)
            .height(Length::Fixed(BANNER_HEIGHT * shown))
            .clip(true)
            .into()
    }

    /// Список «Мне нравится» из снимка, пока сервис его не прислал.
    pub(super) fn show_snapshot(&mut self, tracks: Option<Arc<Vec<Track>>>) {
        if matches!(self.likes, Likes::Ready(_)) {
            return;
        }
        let Some(tracks) = tracks else {
            self.likes = Likes::Failed(Failure::from(api::ApiError::Net(
                crate::net::NetError::Offline,
            )));
            return;
        };
        self.haystacks = tracks.iter().map(filter::haystack).collect();
        self.liked = tracks.iter().map(|track| track.id.clone()).collect();
        self.likes = Likes::Ready(tracks);
        self.shown = self.liked_shown(&self.query);
        self.refresh_local_search();
        self.off.liked_from_snapshot();
    }

    /// Без сети дальше играть нечего: очередь не кончилась, а копий впереди
    /// нет.
    pub(super) fn nothing_downloaded_ahead(&self, index: usize) -> Option<Effect> {
        let more = self
            .queue
            .as_ref()
            .is_some_and(|queue| queue.get(index.saturating_add(1)).is_some());
        (self.net_off && more).then(|| Effect::Toast(NOTHING_LEFT.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::library::tests::test_library;

    #[test]
    fn only_account_writes_and_card_play_need_network() {
        let like = |id: &str| Message::ToggleLike(Track::missing(id));
        assert!(needs_network(&like("5")));
        // Сердце трека из списка FckCensor хранится на устройстве.
        assert!(!needs_network(&like("600000001000001")));
        assert!(needs_network(&Message::Wave(wave::Msg::Dislike)));
        assert!(!needs_network(&Message::TogglePlay));
    }

    #[test]
    fn only_network_failures_ask_for_a_check() {
        let failed = |kind| {
            Message::LikesLoaded(Err(Failure {
                kind,
                text: String::new(),
            }))
        };
        assert!(lost_network(&failed(FailureKind::Offline)));
        assert!(!lost_network(&failed(FailureKind::Other)));
        assert!(!lost_network(&Message::ShowSkeleton));
    }

    #[test]
    fn without_network_tracks_without_copies_are_inactive() {
        let mut library = test_library();
        let track = Track {
            id: "1".to_owned(),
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
        assert!(library.track_playable(&track));
        library.go_offline();
        assert!(library.is_net_off() && !library.track_playable(&track));
        assert_eq!(library.decide(&track), Decision::Silent);
        assert!(!library.can_download() && !library.can_offline());
        let status = api::sample_plus_status();
        let permit = status.playback_permit().unwrap();
        library.go_online(&permit, status);
        assert!(!library.is_net_off() && library.track_playable(&track));
    }
}
