//! Библиотека для плагина Steam Deck ([`proto`]): что показывает окно — в
//! сообщения панели, команды панели — в сообщения библиотеки. Окна и вывода
//! здесь нет: только чтение состояния.

use super::browse::{album_note, artist_note, empty_search_text, playlist_note};
use super::pages::{self, Load, Page};
use super::wave::Msg as WaveMsg;
use super::{Library, Likes, Message, Repeat, Section};
use crate::api::{AlbumCard, ArtistCard, Best, PlaylistCard, SearchKind, Track, Warning};
use crate::player as audio;
use crate::texts::{self, sentence};
use crate::ui::covers;
use crate::ui::deck::proto::{self, Card, CardKind, Group, Items, Row, View, tenth};
use crate::ui::queue::ListKey;
use crate::ui::{Failure, FailureKind};

/// Размер обложки для панели.
const COVER_SIZE: &str = "200x200";

fn cover(uri: Option<&str>) -> Option<String> {
    covers::cover_url(uri?, COVER_SIZE).map(String::from)
}

/// Текст ошибки под заголовком: что не вышло и почему (как в окне).
fn failed(title: &str, failure: &Failure) -> String {
    let reason = if failure.kind == FailureKind::Offline {
        "Нет соединения с сервером. Проверьте интернет или прокси и попробуйте ещё раз.".to_owned()
    } else {
        sentence(&failure.text)
    };
    format!("{title}. {reason}")
}

fn seconds_of(track: &Track) -> Option<f64> {
    track
        .duration
        .map(|duration| tenth(duration.as_secs_f64()))
        .filter(|seconds| *seconds > 0.0)
}

/// Группа карточек; пустая не нужна.
fn cards<T>(title: &str, items: &[T], limit: usize, card: impl FnMut(&T) -> Card) -> Option<Group> {
    (!items.is_empty()).then(|| Group {
        title: title.to_owned(),
        total: items.len(),
        items: Items::Cards(items.iter().take(limit).map(card).collect()),
        key: None,
    })
}

fn artist_card(artist: &ArtistCard) -> Card {
    Card {
        kind: CardKind::Artist,
        title: artist.name.clone(),
        note: Some(artist_note(artist)),
        cover: cover(artist.cover_uri.as_deref()),
        target: proto::Target::Artist(artist.id.clone()),
    }
}

fn playlist_card(playlist: &PlaylistCard, note: String) -> Card {
    Card {
        kind: CardKind::Playlist,
        title: playlist.title.clone(),
        note: Some(note).filter(|note| !note.is_empty()),
        cover: cover(playlist.cover_uri.as_deref()),
        target: proto::Target::Playlist {
            owner: playlist.owner.clone(),
            kind: playlist.kind.clone(),
        },
    }
}

fn plain_playlist_card(playlist: &PlaylistCard) -> Card {
    playlist_card(playlist, playlist_note(playlist))
}

/// «Собираем для вас»: вместо автора и числа треков — описание.
fn personal_card(playlist: &PlaylistCard) -> Card {
    let note = playlist
        .note
        .clone()
        .unwrap_or_else(|| playlist_note(playlist));
    playlist_card(playlist, note)
}

impl Library {
    /// События плеера (окно берёт их подпиской).
    pub fn deck_events(&self) -> Option<audio::Events> {
        self.engine.as_ref().ok().map(audio::Player::events)
    }

    /// Плеер для панели.
    pub fn deck_player(&self) -> proto::Player {
        // Название и обложка — того, что слышно; номер и сердце — настоящего.
        let track = self
            .current()
            .zip(self.current_shown())
            .map(|(current, shown)| proto::Track {
                id: current.id.clone(),
                title: shown.display_title(),
                artists: shown.artists_text(),
                cover: cover(shown.cover_uri.as_deref()),
                duration: self
                    .current_duration()
                    .map(|seconds| tenth(f64::from(seconds))),
                explicit: shown.warning == Warning::Explicit,
            });
        let wave = self.in_wave();
        let repeat = if wave {
            if self.repeat_one() {
                proto::Repeat::One
            } else {
                proto::Repeat::Off
            }
        } else {
            match self.player.repeat {
                Repeat::Off => proto::Repeat::Off,
                Repeat::All => proto::Repeat::All,
                Repeat::One => proto::Repeat::One,
            }
        };
        let position = if track.is_some() {
            tenth(f64::from(self.deck_position()))
        } else {
            0.0
        };
        let source = track.as_ref().and_then(|_| {
            let source = if wave {
                self.wave_label()
            } else {
                self.wave.source.clone()
            };
            Some(source).filter(|source| !source.is_empty())
        });
        let liked = self
            .current()
            .is_some_and(|current| self.liked.contains(&current.id));
        proto::Player {
            position,
            state: proto::PlayerState {
                track,
                playing: self.player.playing,
                buffering: self.player.buffering,
                volume: (f64::from(self.player.gain()) * 100.0).round() / 100.0,
                liked,
                shuffle: self.player.shuffle && !wave,
                repeat,
                wave,
                source,
            },
        }
    }

    /// Позиция на этот миг: плеер сообщает её только раз в секунду.
    fn deck_position(&self) -> f32 {
        let player = &self.player;
        let mut position = player.position.max(0.0);
        if player.playing && player.loaded && !player.buffering {
            position += player.position_at.elapsed().as_secs_f32();
        }
        self.current_duration()
            .map_or(position, |end| position.min(end))
    }

    /// То, что окно показало бы в разделе или на открытой странице. Не больше
    /// `limit` строк в группе.
    pub fn deck_view(&self, limit: usize) -> View {
        let mut view = View {
            section: proto::Section::Home,
            title: "Моя волна".to_owned(),
            note: None,
            depth: self.stack.len() + usize::from(self.section != Section::Wave),
            loading: false,
            error: None,
            empty: None,
            cover: None,
            query: None,
            groups: Vec::new(),
        };
        if let Some(entry) = self.stack.last() {
            view.section = proto::Section::Page;
            self.deck_page(&mut view, entry, limit);
            return view;
        }
        match self.section {
            Section::Liked => self.deck_liked(&mut view, limit),
            Section::Playlists => self.deck_playlists(&mut view, limit),
            Section::Albums => self.deck_albums(&mut view, limit),
            Section::Artists => self.deck_artists(&mut view, limit),
            Section::Search => self.deck_search(&mut view, limit),
            // Истории, статистики, настроек и скачанного на панели нет.
            Section::Wave
            | Section::Downloaded
            | Section::History
            | Section::Stats
            | Section::Settings => {
                let (loading, error) = self.wave_start_state();
                view.loading = loading;
                view.error = error;
            }
        }
        view
    }

    fn deck_tracks(
        &self,
        title: &str,
        key: ListKey,
        tracks: &[Track],
        limit: usize,
    ) -> Option<Group> {
        if tracks.is_empty() {
            return None;
        }
        let rows = tracks
            .iter()
            .take(limit)
            .enumerate()
            .map(|(index, track)| {
                let shown = self.shown(track);
                Row {
                    index,
                    id: track.id.clone(),
                    title: shown.display_title(),
                    artists: shown.artists_text(),
                    duration: seconds_of(shown),
                    current: self.is_current(&key, index, track),
                    available: self.track_playable(track),
                    explicit: shown.warning == Warning::Explicit,
                }
            })
            .collect();
        Some(Group {
            title: title.to_owned(),
            total: tracks.len(),
            items: Items::Tracks(rows),
            key: Some(key),
        })
    }

    fn deck_album_card(&self, album: &AlbumCard) -> Card {
        let note = album_note(album, self.album_artists(album));
        Card {
            kind: CardKind::Album,
            title: self.album_title(album),
            note: Some(note).filter(|note| !note.is_empty()),
            cover: cover(self.album_cover(album)),
            target: proto::Target::Album(album.id.clone()),
        }
    }

    fn deck_liked(&self, view: &mut View, limit: usize) {
        view.section = proto::Section::Liked;
        view.title = "Мне нравится".to_owned();
        match &self.likes {
            Likes::Loading { .. } => view.loading = true,
            Likes::Failed(failure) => {
                view.error = Some(failed("Не удалось загрузить «Мне нравится»", failure));
            }
            Likes::Ready(tracks) => {
                view.note = Some(format!(
                    "{} {}",
                    tracks.len(),
                    texts::tracks_word(tracks.len())
                ));
                view.groups
                    .extend(self.deck_tracks("Треки", ListKey::Liked, tracks, limit));
                if tracks.is_empty() {
                    view.empty =
                        Some("Отмечайте треки сердцем — они появятся в «Мне нравится».".to_owned());
                }
            }
        }
    }

    fn deck_playlists(&self, view: &mut View, limit: usize) {
        view.section = proto::Section::Playlists;
        view.title = "Плейлисты".to_owned();
        match &self.collections.playlists {
            None => {}
            Some(Load::Loading(_)) => view.loading = true,
            Some(Load::Failed(failure)) => {
                view.error = Some(failed("Не удалось загрузить «Плейлисты»", failure));
            }
            Some(Load::Ready(all)) => {
                view.groups.extend(
                    [
                        cards("Собираем для вас", &all.personal, limit, personal_card),
                        cards("Вы собрали", &all.own, limit, plain_playlist_card),
                        cards("Вам понравились", &all.liked, limit, plain_playlist_card),
                    ]
                    .into_iter()
                    .flatten(),
                );
                if view.groups.is_empty() {
                    view.empty = Some(
                        "Здесь появятся ваши плейлисты, понравившиеся и те, что сервис \
                         собирает для вас."
                            .to_owned(),
                    );
                }
            }
        }
    }

    fn deck_albums(&self, view: &mut View, limit: usize) {
        view.section = proto::Section::Albums;
        view.title = "Альбомы".to_owned();
        match &self.collections.albums {
            None => {}
            Some(Load::Loading(_)) => view.loading = true,
            Some(Load::Failed(failure)) => {
                view.error = Some(failed("Не удалось загрузить «Альбомы»", failure));
            }
            Some(Load::Ready(all)) => {
                let card = |album: &AlbumCard| self.deck_album_card(album);
                view.groups.extend(
                    [
                        cards("Новые релизы", &all.releases, limit, card),
                        cards("Вам понравились", &all.liked, limit, card),
                    ]
                    .into_iter()
                    .flatten(),
                );
                if view.groups.is_empty() {
                    view.empty = Some("Отмечайте альбомы сердцем — они появятся здесь.".to_owned());
                }
            }
        }
    }

    fn deck_artists(&self, view: &mut View, limit: usize) {
        view.section = proto::Section::Artists;
        view.title = "Исполнители".to_owned();
        match &self.collections.artists {
            None => {}
            Some(Load::Loading(_)) => view.loading = true,
            Some(Load::Failed(failure)) => {
                view.error = Some(failed("Не удалось загрузить «Исполнители»", failure));
            }
            Some(Load::Ready(all)) => {
                view.groups.extend(
                    [
                        cards("Встречали в Моей волне", &all.met, limit, artist_card),
                        cards("Вам понравились", &all.liked, limit, artist_card),
                    ]
                    .into_iter()
                    .flatten(),
                );
                if view.groups.is_empty() {
                    view.empty = Some(
                        "Слушайте музыку и отмечайте исполнителей сердцем — они появятся здесь."
                            .to_owned(),
                    );
                }
            }
        }
    }

    /// Поиск — всегда вкладка «Всё».
    fn deck_search(&self, view: &mut View, limit: usize) {
        view.section = proto::Section::Search;
        view.title = "Поиск".to_owned();
        let query = &self.search.query;
        if query.is_empty() {
            view.empty = Some("Найдите треки, альбомы, исполнителей и плейлисты.".to_owned());
            return;
        }
        view.query = Some(query.clone());
        view.note = self
            .search
            .corrected
            .as_ref()
            .map(|corrected| format!("Показаны результаты по запросу «{corrected}»"));
        let all = match &self.search.all {
            None => return,
            Some(Load::Loading(_)) => {
                view.loading = true;
                return;
            }
            Some(Load::Failed(failure)) => {
                view.error = Some(failed("Поиск не удался", failure));
                return;
            }
            Some(Load::Ready(all)) => all,
        };
        let generation = self.search.generation;
        let best = all.best.as_ref().and_then(|best| {
            let title = "Лучший результат";
            let card = match best {
                Best::Track(track) => {
                    let key = ListKey::SearchBest(generation);
                    return self.deck_tracks(title, key, std::slice::from_ref(track), limit);
                }
                Best::Album(album) => self.deck_album_card(album),
                Best::Artist(artist) => artist_card(artist),
                Best::Playlist(playlist) => plain_playlist_card(playlist),
            };
            Some(Group {
                title: title.to_owned(),
                total: 1,
                items: Items::Cards(vec![card]),
                key: None,
            })
        });
        view.groups.extend(
            [
                best,
                self.deck_tracks("Треки", ListKey::SearchAll(generation), &all.tracks, limit),
                cards("Исполнители", &all.artists, limit, artist_card),
                cards("Альбомы", &all.albums, limit, |album| {
                    self.deck_album_card(album)
                }),
                cards("Плейлисты", &all.playlists, limit, plain_playlist_card),
            ]
            .into_iter()
            .flatten(),
        );
        if view.groups.is_empty() {
            view.empty = Some(empty_search_text(query, SearchKind::All));
        }
    }

    /// Открытая страница: альбом, плейлист, исполнитель.
    fn deck_page(&self, view: &mut View, entry: &pages::Entry, limit: usize) {
        let serial = entry.serial;
        let note = |count: usize| format!("{count} {}", texts::tracks_word(count));
        // Заголовок до загрузки и что пошло не так.
        fn state<'a, T>(
            view: &mut View,
            load: &'a Load<T>,
            title: &str,
            error: &str,
        ) -> Option<&'a T> {
            view.title = title.to_owned();
            match load {
                Load::Loading(_) => view.loading = true,
                Load::Failed(failure) => view.error = Some(failed(error, failure)),
                Load::Ready(value) => return Some(value),
            }
            None
        }
        match &entry.page {
            Page::Album { load, .. } => {
                let Some(album) = state(view, load, "Альбом", "Не удалось открыть альбом")
                else {
                    return;
                };
                view.title = self.album_title(&album.card);
                view.cover = cover(self.album_cover(&album.card));
                view.note = Some(note(album.tracks.len()));
                let key = ListKey::Album(serial);
                view.groups
                    .extend(self.deck_tracks("Треки", key, &album.tracks, limit));
                if album.tracks.is_empty() {
                    view.empty = Some("В альбоме нет треков".to_owned());
                }
            }
            Page::Playlist { load, .. } => {
                let Some(playlist) = state(view, load, "Плейлист", "Не удалось открыть плейлист")
                else {
                    return;
                };
                view.title = playlist.card.title.clone();
                view.cover = cover(playlist.card.cover_uri.as_deref());
                view.note = Some(note(playlist.tracks.len()));
                let key = ListKey::Playlist(serial);
                view.groups
                    .extend(self.deck_tracks("Треки", key, &playlist.tracks, limit));
                if playlist.tracks.is_empty() {
                    view.empty = Some("В плейлисте нет треков".to_owned());
                }
            }
            Page::Artist { load, .. } => {
                let Some(artist) =
                    state(view, load, "Исполнитель", "Не удалось открыть исполнителя")
                else {
                    return;
                };
                view.title = artist.card.name.clone();
                view.cover = cover(artist.card.cover_uri.as_deref());
                let key = ListKey::ArtistPopular(serial);
                view.groups.extend(
                    [
                        self.deck_tracks("Популярные треки", key, &artist.popular, limit),
                        cards("Альбомы", &artist.albums, limit, |album| {
                            self.deck_album_card(album)
                        }),
                    ]
                    .into_iter()
                    .flatten(),
                );
            }
            // Этих двух страниц с панели не открыть.
            Page::ArtistTracks { name, load, .. } => {
                let Some(paged) = state(view, load, name, "Не удалось загрузить треки")
                else {
                    return;
                };
                let key = ListKey::ArtistTracks(serial);
                view.groups
                    .extend(self.deck_tracks("Треки", key, &paged.items, limit));
            }
            Page::TopArtists { load } => {
                let Some(top) = state(view, load, "Топ месяца", "Не удалось собрать топ")
                else {
                    return;
                };
                let key = ListKey::TopTracks(serial);
                view.groups
                    .extend(self.deck_tracks("Треки месяца", key, &top.tracks, limit));
                view.groups
                    .extend(cards("Исполнители", &top.artists, limit, |top| {
                        artist_card(&top.card)
                    }));
            }
        }
    }

    /// Команда панели — в сообщения библиотеки. `login`, `logout` и `more`
    /// ведёт сама программа плагина. `limit` — тот же, что у [`Self::deck_view`].
    pub fn deck_messages(&self, command: &proto::Command, limit: usize) -> Vec<Message> {
        use proto::Command as C;
        let message = match command {
            C::Login | C::Logout | C::More => None,
            C::Retry => self.deck_retry(),
            C::Toggle if self.queue.is_none() => Some(Message::Wave(WaveMsg::Start)),
            C::Toggle => Some(Message::TogglePlay),
            C::Next => Some(Message::Next),
            C::Previous => Some(Message::Previous),
            C::Seek { position } => Some(Message::SeekTo(position.max(0.0) as f32)),
            C::Volume { value } => Some(Message::VolumeSet(value.clamp(0.0, 1.0) as f32)),
            C::Like => self.current().cloned().map(Message::ToggleLike),
            C::Dislike => self.in_wave().then_some(Message::Wave(WaveMsg::Dislike)),
            C::Shuffle => (!self.in_wave()).then_some(Message::ToggleShuffle),
            C::Repeat => Some(Message::CycleRepeat),
            C::Wave if self.in_wave() => Some(Message::TogglePlay),
            C::Wave => Some(Message::Wave(WaveMsg::Start)),
            C::Section { name } => {
                let section = match name {
                    proto::Section::Home => Some(Section::Wave),
                    proto::Section::Liked => Some(Section::Liked),
                    proto::Section::Playlists => Some(Section::Playlists),
                    proto::Section::Albums => Some(Section::Albums),
                    proto::Section::Artists => Some(Section::Artists),
                    proto::Section::Search => Some(Section::Search),
                    proto::Section::Page => None,
                };
                section.map(Message::Nav)
            }
            C::Open { target, play } => {
                let target = match target.clone() {
                    proto::Target::Album(id) => pages::Target::Album(id),
                    proto::Target::Artist(id) => pages::Target::Artist(id),
                    proto::Target::Playlist { owner, kind } => {
                        pages::Target::Playlist { owner, kind }
                    }
                };
                Some(if *play {
                    Message::PlayCard(target)
                } else {
                    Message::Open(target)
                })
            }
            C::Back if !self.stack.is_empty() => Some(Message::Back),
            C::Back => (self.section != Section::Wave).then_some(Message::Nav(Section::Wave)),
            C::Search { text } => {
                return vec![
                    Message::Nav(Section::Search),
                    Message::SearchInput(text.clone()),
                    Message::SearchSubmit,
                ];
            }
            C::Play { group, index, id } => self.deck_play(*group, *index, id, limit),
            C::PlayAll { group, shuffle } => self.deck_key(*group, limit).map(|key| {
                if *shuffle {
                    Message::ShuffleList(key)
                } else {
                    Message::PlayList(key)
                }
            }),
        };
        message.into_iter().collect()
    }

    /// Список треков группы `group` на экране.
    fn deck_key(&self, group: usize, limit: usize) -> Option<ListKey> {
        self.deck_view(limit).groups.get(group)?.key.clone()
    }

    /// Трек `id` группы: список мог измениться, пока панель его показывала.
    fn deck_play(&self, group: usize, index: usize, id: &str, limit: usize) -> Option<Message> {
        let key = self.deck_key(group, limit)?;
        let tracks = self.list_tracks(&key)?;
        let index = if tracks.get(index).is_some_and(|track| track.id == id) {
            index
        } else {
            tracks.iter().position(|track| track.id == id)?
        };
        Some(Message::PlayFrom(key, index))
    }

    /// «Повторить» — то, что на экране не загрузилось.
    fn deck_retry(&self) -> Option<Message> {
        fn broken<T>(load: Option<&Load<T>>) -> bool {
            matches!(load, Some(Load::Failed(_)))
        }
        // На экране с ошибкой есть `error`, без неё повторять нечего.
        self.deck_view(0).error?;
        if !self.stack.is_empty() {
            return Some(Message::RetryPage);
        }
        match self.section {
            Section::Liked => Some(Message::RetryLikes),
            Section::Playlists => {
                broken(self.collections.playlists.as_ref()).then_some(Message::RetryCollection)
            }
            Section::Albums => {
                broken(self.collections.albums.as_ref()).then_some(Message::RetryCollection)
            }
            Section::Artists => {
                broken(self.collections.artists.as_ref()).then_some(Message::RetryCollection)
            }
            Section::Search => Some(Message::RetrySearch),
            Section::Wave
            | Section::Downloaded
            | Section::History
            | Section::Stats
            | Section::Settings => Some(Message::Wave(WaveMsg::Start)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::{plain_track, test_library};
    use super::*;
    use crate::ui::queue::Queue;
    use proto::Command as C;

    fn liked(ids: impl IntoIterator<Item = u32>) -> Library {
        let mut library = test_library();
        let tracks = ids
            .into_iter()
            .map(|id| plain_track(&id.to_string()))
            .collect();
        let _ = library.update(Message::LikesLoaded(Ok(Arc::new(tracks))), None);
        let _ = library.update(Message::Nav(Section::Liked), None);
        library
    }

    fn play(group: usize, index: usize, id: &str) -> C {
        C::Play {
            group,
            index,
            id: id.to_owned(),
        }
    }

    fn has_null(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Null => true,
            serde_json::Value::Array(items) => items.iter().any(has_null),
            serde_json::Value::Object(map) => map.values().any(has_null),
            _ => false,
        }
    }

    #[test]
    fn a_fresh_library_shows_home_without_a_track() {
        let library = test_library();
        let view = library.deck_view(50);
        assert_eq!(view.section, proto::Section::Home);
        assert_eq!(view.depth, 0);
        assert!(view.groups.is_empty() && view.error.is_none() && !view.loading);
        let player = library.deck_player();
        assert!(player.state.track.is_none() && player.state.source.is_none());
        for message in [proto::Outgoing::View(view), proto::Outgoing::Player(player)] {
            assert!(!has_null(&serde_json::to_value(&message).unwrap()));
        }
    }

    #[test]
    fn a_long_list_is_cut_to_the_limit() {
        let library = liked(0..120);
        let view = library.deck_view(50);
        assert_eq!(view.note.as_deref(), Some("120 треков"));
        assert_eq!(view.depth, 1);
        let group = view.groups.first().unwrap();
        assert_eq!(group.total, 120);
        assert!(matches!(&group.items, Items::Tracks(rows) if rows.len() == 50));
        let json = serde_json::to_value(proto::Outgoing::View(view)).unwrap();
        assert!(!has_null(&json));
    }

    #[test]
    fn the_selected_track_is_shown_in_the_player() {
        let mut library = liked(0..3);
        let _ = library.update(Message::PlayFrom(ListKey::Liked, 1), None);
        let player = library.deck_player();
        let track = player.state.track.unwrap();
        assert_eq!(track.id, "1");
        assert_eq!(player.state.source.as_deref(), Some("Мне нравится"));
        assert!(player.state.liked && !player.state.wave);
        let view = library.deck_view(50);
        let Items::Tracks(rows) = &view.groups.first().unwrap().items else {
            panic!("нет треков");
        };
        assert!(rows.get(1).unwrap().current);
    }

    #[test]
    fn play_finds_the_track_even_if_the_list_moved() {
        let library = liked(0..10);
        let at = |command: C| match library.deck_messages(&command, 50).as_slice() {
            [Message::PlayFrom(ListKey::Liked, index)] => Some(*index),
            [] => None,
            _ => panic!("другое сообщение"),
        };
        assert_eq!(at(play(0, 3, "3")), Some(3));
        assert_eq!(at(play(0, 0, "5")), Some(5));
        assert_eq!(at(play(0, 99, "5")), Some(5));
        assert_eq!(at(play(0, 3, "чужой")), None);
        assert_eq!(at(play(7, 3, "3")), None);
    }

    #[test]
    fn toggle_without_a_queue_starts_the_wave() {
        let mut library = liked(0..3);
        assert!(matches!(
            library.deck_messages(&C::Toggle, 50).as_slice(),
            [Message::Wave(WaveMsg::Start)]
        ));
        assert!(library.deck_messages(&C::Dislike, 50).is_empty());
        assert!(matches!(
            library.deck_messages(&C::Shuffle, 50).as_slice(),
            [Message::ToggleShuffle]
        ));
        library.queue = Some(Queue::new(
            ListKey::Wave,
            Arc::new(vec![plain_track("1")]),
            0,
        ));
        assert!(matches!(
            library.deck_messages(&C::Toggle, 50).as_slice(),
            [Message::TogglePlay]
        ));
        assert!(matches!(
            library.deck_messages(&C::Wave, 50).as_slice(),
            [Message::TogglePlay]
        ));
        assert!(matches!(
            library.deck_messages(&C::Dislike, 50).as_slice(),
            [Message::Wave(WaveMsg::Dislike)]
        ));
        assert!(library.deck_messages(&C::Shuffle, 50).is_empty());
        let player = library.deck_player();
        assert!(player.state.wave);
        assert_eq!(player.state.source.as_deref(), Some("Моя волна"));
    }

    #[test]
    fn back_goes_from_page_to_section_to_home() {
        let mut library = liked(0..3);
        let _ = library.update(Message::Open(pages::Target::Album("1".to_owned())), None);
        let view = library.deck_view(50);
        assert_eq!((view.section, view.depth), (proto::Section::Page, 2));
        assert!(view.loading);
        assert!(matches!(
            library.deck_messages(&C::Back, 50).as_slice(),
            [Message::Back]
        ));
        let _ = library.update(Message::Back, None);
        assert!(matches!(
            library.deck_messages(&C::Back, 50).as_slice(),
            [Message::Nav(Section::Wave)]
        ));
        let _ = library.update(Message::Nav(Section::Wave), None);
        assert!(library.deck_messages(&C::Back, 50).is_empty());
    }

    #[test]
    fn retry_only_where_something_failed() {
        let mut library = liked(0..3);
        assert!(library.deck_messages(&C::Retry, 50).is_empty());
        let failure = Failure {
            kind: FailureKind::Other,
            text: "сбой".to_owned(),
        };
        let _ = library.update(Message::LikesLoaded(Err(failure)), None);
        assert!(library.deck_view(50).error.is_some());
        assert!(matches!(
            library.deck_messages(&C::Retry, 50).as_slice(),
            [Message::RetryLikes]
        ));
    }
}
