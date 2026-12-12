//! Последняя очередь: запись снимка на диск и восстановление при запуске.
//!
//! Снимок ([`queue_store`]) пишется в фоне на паузе, при смене трека и
//! примерно раз в [`SAVE_EVERY`] игры, а при выходе из программы — сразу.
//! При запуске окно один раз читает файл и, если очереди ещё нет, ставит её
//! с текущим треком на паузе, на сохранённой секунде. Звук при этом не
//! запрашивается (`player.loaded == false`): Play запускает трек заново с
//! этой секунды, как после конца или ошибки (`toggle_play`). Яндексу ничего
//! не уходит, пока трек не зазвучал. Подписка уже подтверждена: окно
//! создаётся только с пропуском (правило 2).

use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use iced::time::Instant;

use super::super::queue::{ListKey, Queue};
use super::super::queue_store::{self, RepeatMode, Snapshot};
use super::{Library, Message, Repeat};
use crate::api::HistoryContext;

/// Как часто пишем снимок, пока трек играет.
const SAVE_EVERY: Duration = Duration::from_secs(12);

/// Что важно для решения «пора ли писать»: если оно изменилось, пишем.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    track: String,
    len: usize,
    playing: bool,
    /// На паузе — секунда, на которой стоим (перемотка тоже пишется); при игре 0.
    paused_at: u64,
}

/// Что записано последним и когда.
pub(super) struct Saved {
    shape: Shape,
    at: Instant,
}

impl Library {
    /// Очередь можно записать: не ведомый «Слушать вместе» (очередь чужая) и
    /// Плюс подтверждён.
    fn queue_writable(&self) -> bool {
        !self.together_follower()
            && self.status.playback_permit().is_some()
            && self
                .queue
                .as_ref()
                .is_some_and(|queue| queue.key != ListKey::Remote)
    }

    /// Позиция в текущем треке для снимка, секунды: не больше длительности.
    fn queue_position(&self) -> f32 {
        let position = self.player.position;
        let position = if position.is_finite() {
            position.max(0.0)
        } else {
            0.0
        };
        self.current_duration()
            .map_or(position, |end| position.min(end))
    }

    fn queue_shape(&self) -> Option<Shape> {
        if !self.queue_writable() {
            return None;
        }
        let queue = self.queue.as_ref()?;
        let playing = self.player.playing;
        Some(Shape {
            track: queue.track()?.id.clone(),
            len: queue.tracks.len(),
            playing,
            paused_at: if playing {
                0
            } else {
                Duration::try_from_secs_f32(self.queue_position()).map_or(0, |d| d.as_secs())
            },
        })
    }

    /// Окно очереди для снимка. `None` — писать нечего или нельзя.
    fn queue_snapshot(&self) -> Option<Snapshot> {
        if !self.queue_writable() {
            return None;
        }
        let queue = self.queue.as_ref()?;
        let wave = queue.key == ListKey::Wave;
        let range = queue_store::window(queue.tracks.len(), queue.current, wave)?;
        let tracks = queue.tracks.get(range.clone())?.to_vec();
        let index = queue.current.checked_sub(range.start)?;
        let wave = if wave {
            Some(self.wave_snapshot(range)?)
        } else {
            None
        };
        Some(Snapshot {
            uid: self.status.account().uid,
            tracks,
            index,
            position: self.queue_position(),
            source: self.wave.source.clone(),
            context: if wave.is_some() {
                HistoryContext::Wave
            } else {
                self.play_context.clone()
            },
            shuffle: self.player.shuffle,
            repeat: match self.player.repeat {
                Repeat::Off => RepeatMode::Off,
                Repeat::All => RepeatMode::All,
                Repeat::One => RepeatMode::One,
            },
            wave,
        })
    }

    /// Конец каждого обновления окна: пишет снимок, когда сменился трек или
    /// длина очереди, началась или кончилась игра, сдвинулась позиция на
    /// паузе, и раз в [`SAVE_EVERY`] во время игры.
    pub(super) fn queue_save_sync(&mut self) {
        let Some(path) = self.queue_file.clone() else {
            return;
        };
        let Some(shape) = self.queue_shape() else {
            return;
        };
        let now = Instant::now();
        let due = match &self.queue_saved {
            None => true,
            Some(saved) => {
                saved.shape != shape
                    || (shape.playing && now.saturating_duration_since(saved.at) >= SAVE_EVERY)
            }
        };
        if !due {
            return;
        }
        let Some(snapshot) = self.queue_snapshot() else {
            return;
        };
        self.queue_saved = Some(Saved { shape, at: now });
        self.tasks.push(Task::perform(
            queue_store::save_in_background(path, snapshot, queue_store::next_serial()),
            |()| Message::Noop,
        ));
    }

    /// Выход из программы: снимок пишется сразу, не в фоне.
    pub fn queue_shutdown(&mut self) {
        if let Some(path) = &self.queue_file
            && let Some(snapshot) = self.queue_snapshot()
        {
            queue_store::save_now(path, &snapshot);
        }
    }

    /// Снимок прочитан: ставит очередь на паузу. Не трогает уже стоящую
    /// очередь (пользователь успел включить что-то сам или запуск начал
    /// воспроизведение), очередь ведомого «Слушать вместе», чужой аккаунт.
    pub(super) fn queue_loaded(&mut self, snapshot: Option<Box<Snapshot>>) {
        let Some(snapshot) = snapshot else {
            return;
        };
        if self.queue.is_some()
            || self.player.playing
            || self.together_follower()
            || self.status.playback_permit().is_none()
            || snapshot.uid != self.status.account().uid
        {
            return;
        }
        let Snapshot {
            tracks,
            index,
            position,
            source,
            context,
            shuffle,
            repeat,
            wave,
            ..
        } = *snapshot;
        let is_wave = wave.is_some();
        let key = if is_wave {
            ListKey::Wave
        } else {
            ListKey::Restored
        };
        let mut queue = Queue::new(key, Arc::new(tracks), index);
        let Some(track) = queue.track().cloned() else {
            return;
        };
        if let Some(state) = wave {
            self.wave_restore(state, &queue.tracks);
        }
        self.play_context = context;
        self.wave.source = source;
        self.player.repeat = match repeat {
            RepeatMode::Off => Repeat::Off,
            RepeatMode::All => Repeat::All,
            RepeatMode::One => Repeat::One,
        };
        // В волне перемешивания нет.
        self.player.shuffle = shuffle && !is_wave;
        if self.player.shuffle {
            let censor = self.plugins.fckcensor.then_some(&self.censor);
            let relinks = &self.relinks;
            queue.shuffle(Some(index), &mut self.rng, &|track| {
                super::plugins::playable(censor, relinks, track)
            });
        }
        self.queue = Some(queue);
        // Трек не открыт в плеере: `toggle_play` запустит его с этой секунды.
        let end = track.duration.map(|duration| duration.as_secs_f32());
        let position = if position.is_finite() {
            position.max(0.0)
        } else {
            0.0
        };
        self.player.playing = false;
        self.player.loaded = false;
        self.player.buffering = false;
        self.player.restored = true;
        self.player
            .set_position(end.map_or(position, |end| position.min(end)));
        // Обложка в плеере сразу, без перехода от прежней.
        self.motion.cover_now = Some(self.shown(&track).clone());
        // Только что восстановленное писать заново незачем.
        if let Some(shape) = self.queue_shape() {
            self.queue_saved = Some(Saved {
                shape,
                at: Instant::now(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::tests::{plain_track, test_library};
    use super::*;

    fn with_file(library: &mut Library, name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("plastinka-restore-{name}-{}", uuid::Uuid::new_v4()));
        let path = dir.join("queue.json");
        library.queue_file = Some(path.clone());
        path
    }

    fn list(count: usize) -> Arc<Vec<crate::api::Track>> {
        Arc::new((0..count).map(|n| plain_track(&n.to_string())).collect())
    }

    fn snapshot(library: &Library, count: usize, index: usize) -> Snapshot {
        Snapshot {
            uid: library.status.account().uid,
            tracks: (0..count)
                .map(|n| {
                    let mut track = plain_track(&n.to_string());
                    track.duration = Some(Duration::from_secs(200));
                    track
                })
                .collect(),
            index,
            position: 61.5,
            source: "Плейлист «Тест»".to_owned(),
            context: HistoryContext::Playlist {
                owner: "1".to_owned(),
                kind: "2".to_owned(),
                title: "Тест".to_owned(),
            },
            shuffle: false,
            repeat: RepeatMode::All,
            wave: None,
        }
    }

    fn wave_snapshot(library: &Library, count: usize, index: usize) -> Snapshot {
        let items = (0..count)
            .map(|n| queue_store::WaveItem {
                session: "s".to_owned(),
                batch_id: format!("b{n}"),
                from: None,
                liked: false,
                hue: None,
                colors: None,
            })
            .collect();
        Snapshot {
            context: HistoryContext::Wave,
            wave: Some(queue_store::WaveState {
                items,
                repeat_one: false,
                seed: None,
            }),
            ..snapshot(library, count, index)
        }
    }

    #[test]
    fn restore_parks_the_track_on_pause_at_saved_second() {
        let mut library = test_library();
        let before = library.player.session;
        with_file(&mut library, "parked");
        let loaded = snapshot(&library, 5, 2);
        library.queue_loaded(Some(Box::new(loaded)));
        // Только что восстановленное заново не пишется.
        library.queue_save_sync();
        assert!(library.tasks.is_empty());
        let queue = library.queue.as_ref().unwrap();
        // Устойчивого ключа у очереди нет: номера страниц прошлого запуска не нужны.
        assert_eq!(queue.key, ListKey::Restored);
        assert_eq!(queue.current, 2);
        assert_eq!(queue.tracks.len(), 5);
        assert!(!library.player.playing);
        assert!(!library.player.loaded);
        assert!(library.player.restored);
        assert!((library.player.position - 61.5).abs() < 0.01);
        assert_eq!(library.player.repeat, Repeat::All);
        assert_eq!(library.wave.source, "Плейлист «Тест»");
        assert!(matches!(
            library.play_context,
            HistoryContext::Playlist { .. }
        ));
        // Звук не запрашивался: запуска трека не было.
        assert_eq!(library.player.session, before);
        // Системный плеер видит трек на паузе, а не «играет».
        let media = library.media_state();
        assert!(media.track.is_some());
        assert!(!media.playing);
        // Волна не трогалась.
        assert!(!library.in_wave());
    }

    #[test]
    fn play_after_restore_starts_the_track_again_from_saved_second() {
        let mut library = test_library();
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        // В тестах плеера нет (`engine` — ошибка), поэтому запуск заканчивается
        // сообщением; важно, что трек запрошен заново с той же секунды.
        let before = library.player.session;
        let _ = library.toggle_play();
        assert!(!library.player.restored);
        assert!(library.player.session > before);
        assert!((library.player.position - 61.5).abs() < 0.01);
        // Перемотка до запуска просто двигает позицию.
        let mut library = test_library();
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        library.seek_to(100.0);
        assert!(!library.player.loaded);
        assert!((library.player.position - 100.0).abs() < 0.01);
        let _ = library.toggle_play();
        assert!((library.player.position - 100.0).abs() < 0.01);
    }

    #[test]
    fn next_and_previous_work_over_the_restored_queue() {
        let mut library = test_library();
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        let _ = library.step(2, true);
        assert_eq!(library.queue.as_ref().unwrap().current, 3);
        assert!(!library.player.restored);
        let mut library = test_library();
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        let _ = library.step(2, false);
        assert_eq!(library.queue.as_ref().unwrap().current, 1);
    }

    #[test]
    fn restore_does_not_replace_a_queue_that_is_already_there() {
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Liked, list(3), 1));
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        let queue = library.queue.as_ref().unwrap();
        assert_eq!(queue.key, ListKey::Liked);
        assert_eq!(queue.tracks.len(), 3);
        assert!(!library.player.restored);
        // То же, если уже что-то играет.
        let mut library = test_library();
        library.player.playing = true;
        library.queue_loaded(Some(Box::new(snapshot(&library, 5, 2))));
        assert!(library.queue.is_none());
    }

    #[test]
    fn restore_skips_another_account_and_empty_snapshot() {
        let mut library = test_library();
        let mut other = snapshot(&library, 3, 0);
        other.uid += 1;
        library.queue_loaded(Some(Box::new(other)));
        assert!(library.queue.is_none());
        library.queue_loaded(None);
        assert!(library.queue.is_none());
    }

    #[test]
    fn wave_restore_continues_the_same_session_without_requests() {
        let mut library = test_library();
        library.http = Some(reqwest::Client::new());
        library.queue_loaded(Some(Box::new(wave_snapshot(&library, 4, 1))));
        assert!(library.in_wave());
        let (session, items, _, _) = library.test_wave_probe();
        assert_eq!(session.as_deref(), Some("s"));
        assert_eq!(items, 4);
        assert!(library.player.restored);
        // На паузе волна ничего не догружает, даже у конца очереди.
        library.queue.as_mut().unwrap().current = 3;
        library.wave_pump();
        assert!(library.tasks.is_empty());
        // Догрузка не началась и событий обратной связи нет: трек не зазвучал.
        let (_, _, fetching, feedback) = library.test_wave_probe();
        assert!(!fetching);
        assert!(!feedback);
        // Когда трек запущен (Play), догрузка у конца очереди идёт.
        library.player.restored = false;
        library.wave_pump();
        let (_, _, fetching, _) = library.test_wave_probe();
        assert!(fetching);
    }

    #[test]
    fn writes_on_change_pause_and_every_twelve_seconds_but_not_when_nothing_changed() {
        let mut library = test_library();
        let path = with_file(&mut library, "writes");
        library.queue = Some(Queue::new(ListKey::Album(1), list(3), 0));
        library.player.playing = true;
        library.queue_save_sync();
        assert_eq!(library.tasks.len(), 1, "новая очередь пишется");
        library.tasks.clear();
        // Ничего не изменилось и 12 секунд не прошло: не пишем.
        library.queue_save_sync();
        assert!(library.tasks.is_empty());
        // Пауза.
        library.player.playing = false;
        library.queue_save_sync();
        assert_eq!(library.tasks.len(), 1, "пауза пишется");
        library.tasks.clear();
        // Перемотка на паузе.
        library.player.position = 30.0;
        library.queue_save_sync();
        assert_eq!(library.tasks.len(), 1);
        library.tasks.clear();
        // Смена трека.
        library.queue.as_mut().unwrap().current = 1;
        library.queue_save_sync();
        assert_eq!(library.tasks.len(), 1);
        library.tasks.clear();
        // Игра дольше 12 секунд.
        library.player.playing = true;
        library.queue_save_sync();
        library.tasks.clear();
        if let Some(saved) = &mut library.queue_saved {
            saved.at = Instant::now() - Duration::from_secs(13);
        }
        library.queue_save_sync();
        assert_eq!(library.tasks.len(), 1, "раз в 12 секунд игры");
        let _ = path;
    }

    #[test]
    fn follower_queue_and_missing_plus_are_not_written() {
        let mut library = test_library();
        with_file(&mut library, "follower");
        library.queue = Some(Queue::new(ListKey::Remote, list(2), 0));
        library.player.playing = true;
        library.queue_save_sync();
        assert!(library.tasks.is_empty());
        assert!(library.queue_snapshot().is_none());
        // Без Плюса.
        let mut library = test_library();
        with_file(&mut library, "noplus");
        library.status = crate::api::sample_no_plus_status();
        library.queue = Some(Queue::new(ListKey::Album(1), list(2), 0));
        library.queue_save_sync();
        assert!(library.tasks.is_empty());
        assert!(library.queue_snapshot().is_none());
        // Без файла (тестовые хуки) — тоже.
        let mut library = test_library();
        assert!(library.queue_file.is_none());
        library.queue = Some(Queue::new(ListKey::Album(1), list(2), 0));
        library.queue_save_sync();
        assert!(library.tasks.is_empty());
    }

    #[test]
    fn snapshot_of_a_long_list_is_a_window_and_wave_keeps_twenty_played() {
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Album(9), list(3000), 2000));
        let shot = library.queue_snapshot().unwrap();
        assert_eq!(shot.tracks.len(), queue_store::MAX_TRACKS);
        assert_eq!(
            shot.tracks.get(shot.index).map(|t| t.id.as_str()),
            Some("2000")
        );
        assert!(shot.wave.is_none());
        // Волна: 20 сыгранных, остальное дальше.
        let mut library = test_library();
        library.queue = Some(Queue::new(ListKey::Wave, list(60), 40));
        library.test_wave_items(60);
        let shot = library.queue_snapshot().unwrap();
        assert_eq!(shot.tracks.len(), 40);
        assert_eq!(shot.index, queue_store::WAVE_BEHIND);
        assert_eq!(
            shot.tracks.get(shot.index).map(|t| t.id.as_str()),
            Some("40")
        );
        assert_eq!(shot.wave.map(|w| w.items.len()), Some(40));
    }

    #[test]
    fn snapshot_of_a_page_queue_becomes_restored_key() {
        // Ключи с номером поколения (страницы, поиск) после запуска не нужны.
        for key in [
            ListKey::Album(5),
            ListKey::SearchAll(3),
            ListKey::SearchBest(4),
            ListKey::History,
            ListKey::Liked,
        ] {
            let mut library = test_library();
            library.queue = Some(Queue::new(key, list(3), 1));
            let shot = library.queue_snapshot().unwrap();
            let mut fresh = test_library();
            fresh.queue_loaded(Some(Box::new(shot)));
            assert_eq!(
                fresh.queue.as_ref().map(|q| q.key.clone()),
                Some(ListKey::Restored)
            );
            assert!(fresh.list_tracks(&ListKey::Restored).is_none());
        }
    }
}
