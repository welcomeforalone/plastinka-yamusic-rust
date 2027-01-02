//! Работа без сети в окне: вход в режим и выход из него, список «Мне
//! нравится» из снимка и что играть. Решает, когда это делать, приложение
//! (`crate::ui::nonet`).

use std::sync::Arc;

use super::{Effect, Library, Likes, Message, pages};
use crate::api::{self, AccountStatus, OfflinePermit, PlaybackPermit, Track};
use crate::player::{PlayError, Sound};
use crate::plugins::fckcensor::Decision;
use crate::ui::{Failure, FailureKind, filter};

/// Строка над списком, пока сети нет.
pub(super) const BANNER: &str = "Нет сети: играют скачанные треки";
pub(super) const NOTHING_LEFT: &str = "Нет сети: дальше в очереди нет скачанных треков";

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
        if let Ok(engine) = &self.engine {
            engine.copies_only();
        }
        self.off.network_lost();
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
        self.tasks.extend([likes, history, stations, avatar]);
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
        self.shown = filter::matching(&self.haystacks, &self.query);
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
