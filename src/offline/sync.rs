//! Автозагрузка: что скачать и в каком порядке. Только чистая логика — сеть,
//! диск и окно в `ui::library::offline`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use super::{Change, Entry, Index, Limits, Reason, is_url_key, url_key};
use crate::api::Track;

/// Сколько загрузок идёт сразу.
pub const PARALLEL: usize = 2;
/// Сколько подряд неудач — уже серия.
const SERIES: u32 = 3;
/// Первая пауза после серии и потолок.
const FIRST_PAUSE: Duration = Duration::from_secs(60);
const MAX_PAUSE: Duration = Duration::from_secs(30 * 60);
/// Сколько раз пробовать один трек за запуск.
const ATTEMPTS: u8 = 5;

/// Что хранить вместо трека из списка — то, что плеер и играет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Поток Яндекса под этим номером (сам трек, замена, копия).
    Copy(String),
    /// Номер станет известен после поиска версии без цензуры.
    Search,
    /// Прямая ссылка из списка FckCensor: копия под ключом [`url_key`].
    Url(String),
    /// Свой файл пользователя или не играет вовсе.
    Skip,
}

/// Лайк: трек из списка, что хранить и порядок (больше — новее).
#[derive(Debug, Clone)]
pub struct Like {
    pub track: Track,
    pub target: Target,
    pub rank: u64,
}

/// Одна загрузка. Не больше одной на трек из списка.
#[derive(Debug, Clone)]
pub struct Download {
    /// Трек из списка.
    pub track: Track,
    /// Под каким номером сохранить (при `search` — пока номер трека).
    pub id: String,
    pub search: bool,
    pub reason: Reason,
    /// Звук по прямой ссылке, а не потоком Яндекса.
    pub url: Option<String>,
    /// Замена устаревшей копии, а не просьба пользователя.
    pub refresh: bool,
}

/// Итог просмотра списка лайков.
#[derive(Debug, Default)]
pub struct Scan {
    /// Причины и данные готовых копий — одной записью.
    pub changes: Vec<Change>,
    /// Что скачать, новые лайки впереди.
    pub downloads: Vec<Download>,
}

/// Сверяет копии с лайками (`likes` — новые впереди). `auto` — включена ли
/// автозагрузка: без неё только снимаются причины у снятых лайков.
pub fn scan(index: &Index, limits: &Limits, likes: &[Like], auto: bool) -> Scan {
    let mut scan = Scan::default();
    let liked: HashSet<&str> = likes.iter().map(|like| like.track.id.as_str()).collect();
    let mut by_origin: HashMap<&str, &str> = HashMap::new();
    for (key, entry) in &index.tracks {
        let origin = entry.origin(key);
        by_origin.insert(origin, key);
        if entry.reasons.liked.is_some() && !liked.contains(origin) {
            scan.changes
                .push(Change::Drop(key.clone(), Reason::Liked(0)));
        }
    }
    if !auto {
        return scan;
    }
    // Лайк, который не поместился: с теми же лимитом и копиями не повторяем.
    let stop = index
        .stop
        .filter(|stop| stop.bytes == limits.bytes && stop.used == index.used())
        .map(|stop| stop.rank);
    let newest = likes.iter().take(limits.liked.unwrap_or(usize::MAX));
    for like in newest {
        let origin = like.track.id.as_str();
        if like.target == Target::Skip || index.refused.contains(origin) {
            continue;
        }
        let existing = match &like.target {
            Target::Copy(id) => index.tracks.get_key_value(id),
            // Копия по прежней ссылке устарела: качаем заново.
            Target::Url(url) => index
                .tracks
                .get_key_value(&url_key(origin))
                .filter(|(_, entry)| is_current(entry, url)),
            _ => by_origin
                .get(origin)
                .and_then(|key| index.tracks.get_key_value(*key)),
        };
        if let Some((key, entry)) = existing {
            if entry.reasons.liked != Some(like.rank) {
                scan.changes
                    .push(Change::Add(key.clone(), Reason::Liked(like.rank)));
            }
            if !entry.has_meta() {
                scan.changes
                    .push(Change::Describe(key.clone(), Box::new(like.track.clone())));
            }
            continue;
        }
        if index.bad.contains(origin) || stop.is_some_and(|rank| like.rank <= rank) {
            continue;
        }
        let (id, search, url) = match &like.target {
            Target::Copy(id) => (id.clone(), false, None),
            Target::Url(url) => (url_key(origin), false, Some(url.clone())),
            _ => (origin.to_owned(), true, None),
        };
        scan.downloads.push(Download {
            track: like.track.clone(),
            id,
            search,
            reason: Reason::Liked(like.rank),
            url,
            refresh: false,
        });
    }
    scan
}

/// Годится ли копия по ссылке под нынешнюю ссылку `url`. Без записанной
/// ссылки (индекс восстановлен по файлам) — играет как есть.
pub fn is_current(entry: &Entry, url: &str) -> bool {
    entry.source.as_deref().is_none_or(|source| source == url)
}

/// Копии по ссылке, чья ссылка в списке сменилась: их перекачать. `current` —
/// нынешняя ссылка для трека (`None` — играет уже не по ссылке: не трогаем).
/// Треки из `queued` уже в очереди.
pub fn stale(
    index: &Index,
    current: impl Fn(&Track) -> Option<String>,
    queued: &HashSet<String>,
) -> Vec<Download> {
    index
        .tracks
        .iter()
        .filter(|(key, _)| is_url_key(key))
        .filter_map(|(key, entry)| {
            let track = entry.track()?;
            let url = current(&track)?;
            if is_current(entry, &url)
                || queued.contains(&track.id)
                || index.bad.contains(&track.id)
            {
                return None;
            }
            let reason = match entry.reasons.liked {
                Some(rank) => Reason::Liked(rank),
                None if entry.reasons.single => Reason::Single,
                None => Reason::Played,
            };
            Some(Download {
                track,
                id: key.clone(),
                search: false,
                reason,
                url: Some(url),
                refresh: true,
            })
        })
        .collect()
}

/// Очередь загрузок: сначала ручные, затем лайки от новых к старым.
#[derive(Debug, Default)]
pub struct Queue {
    manual: VecDeque<Download>,
    auto: VecDeque<Download>,
    running: Vec<(Download, bool)>,
    /// Неудач подряд.
    failures: u32,
    /// Неудач у трека за запуск.
    attempts: HashMap<String, u8>,
}

impl Queue {
    /// Трек уже качается или ждёт вручную.
    fn manual_or_running(&self, origin: &str) -> bool {
        self.manual.iter().any(|job| job.track.id == origin)
            || self.running.iter().any(|(job, _)| job.track.id == origin)
    }

    /// `false` — трек уже в работе.
    pub fn push_manual(&mut self, job: Download) -> bool {
        if self.manual_or_running(&job.track.id) {
            return false;
        }
        self.auto.retain(|other| other.track.id != job.track.id);
        self.attempts.remove(&job.track.id);
        self.manual.push_back(job);
        true
    }

    /// Свежий список автозагрузки взамен прежнего.
    pub fn set_auto(&mut self, jobs: Vec<Download>) {
        self.auto = jobs
            .into_iter()
            .filter(|job| !self.manual_or_running(&job.track.id))
            .filter(|job| {
                self.attempts
                    .get(&job.track.id)
                    .is_none_or(|tries| *tries < ATTEMPTS)
            })
            .collect();
    }

    /// Следующая загрузка, пока идёт меньше [`PARALLEL`].
    pub fn start(&mut self) -> Option<Download> {
        if self.running.len() >= PARALLEL {
            return None;
        }
        let (job, manual) = match self.manual.pop_front() {
            Some(job) => (job, true),
            None => (self.auto.pop_front()?, false),
        };
        self.running.push((job.clone(), manual));
        Some(job)
    }

    /// Загрузка кончилась. Второе значение — была ли она ручной.
    pub fn finish(&mut self, origin: &str) -> Option<(Download, bool)> {
        let at = self
            .running
            .iter()
            .position(|(job, _)| job.track.id == origin)?;
        Some(self.running.remove(at))
    }

    /// Вернуть в начало своей очереди (подключение лимитное, пауза).
    pub fn put_back(&mut self, job: Download, manual: bool) {
        if manual {
            self.manual.push_front(job);
        } else {
            self.auto.push_front(job);
        }
    }

    /// Сети не было: трек в конец очереди, попытки не тратятся.
    pub fn requeue(&mut self, job: Download, manual: bool) {
        if manual {
            self.manual.push_back(job);
        } else {
            self.auto.push_back(job);
        }
    }

    /// Временная неудача: трек в конец очереди, пока не кончились попытки.
    /// `false` — больше не пробуем.
    pub fn retry(&mut self, job: Download, manual: bool) -> bool {
        let tries = self.attempts.entry(job.track.id.clone()).or_default();
        *tries = tries.saturating_add(1);
        if *tries >= ATTEMPTS {
            return false;
        }
        if manual {
            self.manual.push_back(job);
        } else {
            self.auto.push_back(job);
        }
        true
    }

    /// Не поместился по лимитам: сам за этот запуск больше не качается, даже
    /// если список лайков просмотрят снова.
    pub fn give_up(&mut self, origin: &str) {
        self.attempts.insert(origin.to_owned(), ATTEMPTS);
    }

    /// Лимиты изменились: пробуем всё заново.
    pub fn forget_attempts(&mut self) {
        self.attempts.clear();
    }

    /// Неудача подряд. `limited` — сервис просит подождать (429). Серия —
    /// пауза с растущим интервалом.
    pub fn failed(&mut self, limited: bool) -> Option<Duration> {
        self.failures = self.failures.saturating_add(1);
        let first = if limited { 1 } else { SERIES };
        let level = self.failures.checked_sub(first)?;
        let pause = FIRST_PAUSE.saturating_mul(1_u32.checked_shl(level).unwrap_or(u32::MAX));
        Some(pause.min(MAX_PAUSE))
    }

    pub fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Всё идущее прервано: вернуть в начало очередей.
    pub fn interrupt(&mut self) {
        while let Some((job, manual)) = self.running.pop() {
            self.put_back(job, manual);
        }
    }

    /// Убрать трек из очереди и идущих.
    pub fn remove(&mut self, origin: &str) {
        self.manual.retain(|job| job.track.id != origin);
        self.auto.retain(|job| job.track.id != origin);
        self.running.retain(|(job, _)| job.track.id != origin);
    }

    /// Автозагрузке дальше нет смысла (нет места).
    pub fn clear_auto(&mut self) {
        self.auto.clear();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Сколько качается и сколько ждёт.
    pub fn counts(&self) -> (usize, usize) {
        (self.running.len(), self.manual.len() + self.auto.len())
    }

    /// Есть ли что запустить.
    pub fn has_waiting(&self) -> bool {
        !self.manual.is_empty() || !self.auto.is_empty()
    }

    /// Трек ждёт или качается.
    pub fn contains(&self, origin: &str) -> bool {
        self.manual_or_running(origin) || self.auto.iter().any(|job| job.track.id == origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Codec, StreamInfo, Warning};
    use crate::offline::Stop;

    fn track(id: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: Some(id.to_owned()),
            version: None,
            artists: Vec::new(),
            album_id: None,
            album_title: None,
            duration: None,
            available: true,
            cover_uri: None,
            warning: Warning::None,
            loudness: None,
            lyrics: None,
        }
    }

    fn like(id: &str, rank: u64) -> Like {
        Like {
            track: track(id),
            target: Target::Copy(id.to_owned()),
            rank,
        }
    }

    fn copy(id: &str, liked: Option<u64>) -> (String, Entry) {
        let info = StreamInfo {
            codec: Codec::Mp3,
            kbps: None,
        };
        let mut entry = Entry::new(info, 10, 0);
        entry.reasons.liked = liked;
        entry.reasons.single = liked.is_none();
        entry.describe(&track(id));
        (id.to_owned(), entry)
    }

    fn index(copies: &[(&str, Option<u64>)]) -> Index {
        Index {
            tracks: copies.iter().map(|(id, liked)| copy(id, *liked)).collect(),
            ..Index::default()
        }
    }

    const LIMITS: Limits = Limits {
        liked: Some(3),
        played: 10,
        bytes: 1000,
    };

    fn wanted(scan: &Scan) -> Vec<&str> {
        scan.downloads.iter().map(|job| job.id.as_str()).collect()
    }

    #[test]
    fn changed_link_makes_the_copy_stale() {
        let (_, mut entry) = copy("5", Some(2));
        assert!(is_current(&entry, "any"));
        entry.source = Some("old".to_owned());
        assert!(is_current(&entry, "old"));
        assert!(!is_current(&entry, "new"));
        let index = Index {
            tracks: [(url_key("5"), entry)].into(),
            ..Index::default()
        };
        let none = HashSet::new();
        let jobs = stale(&index, |_| Some("new".to_owned()), &none);
        let job = jobs.first().unwrap();
        assert_eq!(job.id, url_key("5"));
        assert_eq!(job.url.as_deref(), Some("new"));
        assert!(job.refresh && job.reason == Reason::Liked(2));
        assert!(stale(&index, |_| Some("old".to_owned()), &none).is_empty());
        // Трек играет уже не по ссылке — старую копию не трогаем.
        assert!(stale(&index, |_| None, &none).is_empty());
        let queued = HashSet::from(["5".to_owned()]);
        assert!(stale(&index, |_| Some("new".to_owned()), &queued).is_empty());
    }

    #[test]
    fn newest_likes_are_wanted_within_the_limit() {
        let likes = [like("d", 4), like("c", 3), like("b", 2), like("a", 1)];
        let found = scan(&Index::default(), &LIMITS, &likes, true);
        assert_eq!(wanted(&found), ["d", "c", "b"]);
        assert!(found.changes.is_empty());
        assert!(
            scan(&Index::default(), &LIMITS, &likes, false)
                .downloads
                .is_empty()
        );
    }

    #[test]
    fn restart_downloads_nothing_again() {
        let have = index(&[("b", Some(2)), ("a", Some(1))]);
        let found = scan(&have, &LIMITS, &[like("b", 2), like("a", 1)], true);
        assert!(found.downloads.is_empty() && found.changes.is_empty());
    }

    #[test]
    fn new_like_is_downloaded_and_removed_like_loses_the_reason() {
        let have = index(&[("a", Some(1)), ("b", None)]);
        let found = scan(&have, &LIMITS, &[like("c", 5), like("b", 2)], true);
        assert_eq!(wanted(&found), ["c"]);
        assert_eq!(
            found.changes,
            [
                Change::Drop("a".to_owned(), Reason::Liked(0)),
                Change::Add("b".to_owned(), Reason::Liked(2)),
            ]
        );
        // Без автозагрузки снятые лайки всё равно замечаются.
        let off = scan(&have, &LIMITS, &[], false);
        assert_eq!(
            off.changes,
            [Change::Drop("a".to_owned(), Reason::Liked(0))]
        );
    }

    #[test]
    fn refused_bad_and_foreign_sound_are_skipped() {
        let mut have = Index::default();
        have.refused.insert("a".to_owned());
        have.bad.insert("b".to_owned());
        let mut own = like("c", 1);
        own.target = Target::Skip;
        let found = scan(&have, &LIMITS, &[like("a", 3), like("b", 2), own], true);
        assert!(found.downloads.is_empty());
    }

    #[test]
    fn replacement_is_stored_under_its_number_and_search_is_not_repeated() {
        let mut replaced = like("a", 2);
        replaced.target = Target::Copy("z".to_owned());
        let mut searched = like("b", 1);
        searched.target = Target::Search;
        let likes = [replaced, searched];
        let found = scan(&Index::default(), &LIMITS, &likes, true);
        assert_eq!(wanted(&found), ["z", "b"]);
        assert!(found.downloads.iter().any(|job| job.search));
        // Поиск уже нашёл замену «y» для «b»: второй раз не качаем.
        let (_, entry) = copy("b", Some(1));
        let mut have = Index::default();
        have.tracks.insert("y".to_owned(), entry);
        assert_eq!(wanted(&scan(&have, &LIMITS, &likes, true)), ["z"]);
    }

    #[test]
    fn full_store_stops_older_likes_until_something_changes() {
        let mut have = index(&[("c", Some(3))]);
        have.stop = Some(Stop {
            bytes: LIMITS.bytes,
            used: 10,
            rank: 2,
        });
        let likes = [like("d", 4), like("c", 3), like("b", 2)];
        assert_eq!(wanted(&scan(&have, &LIMITS, &likes, true)), ["d"]);
        let bigger = Limits {
            bytes: 2000,
            ..LIMITS
        };
        assert_eq!(wanted(&scan(&have, &bigger, &likes, true)), ["d", "b"]);
    }

    fn job(id: &str, reason: Reason) -> Download {
        Download {
            track: track(id),
            id: id.to_owned(),
            search: false,
            reason,
            url: None,
            refresh: false,
        }
    }

    #[test]
    fn manual_goes_first_and_two_run_at_once() {
        let mut queue = Queue::default();
        queue.set_auto(vec![job("a", Reason::Liked(2)), job("b", Reason::Liked(1))]);
        assert!(queue.push_manual(job("m", Reason::Single)));
        assert!(!queue.push_manual(job("m", Reason::Single)));
        let first = queue.start().map(|job| job.id);
        let second = queue.start().map(|job| job.id);
        assert_eq!(
            (first.as_deref(), second.as_deref()),
            (Some("m"), Some("a"))
        );
        assert!(queue.start().is_none());
        // Свежий список не повторяет идущее.
        queue.set_auto(vec![job("a", Reason::Liked(2)), job("b", Reason::Liked(1))]);
        assert_eq!(queue.counts(), (2, 1));
        queue.interrupt();
        assert_eq!(queue.counts(), (0, 3));
        assert_eq!(queue.start().map(|job| job.id).as_deref(), Some("m"));
    }

    #[test]
    fn series_of_errors_pauses_with_growing_interval() {
        let minutes = |m: u64| Some(Duration::from_secs(m * 60));
        let mut queue = Queue::default();
        assert_eq!(queue.failed(false), None);
        assert_eq!(queue.failed(false), None);
        for expected in [1, 2, 4, 8, 16, 30, 30] {
            assert_eq!(queue.failed(false), minutes(expected));
        }
        queue.succeeded();
        assert_eq!(queue.failed(false), None);
        queue.succeeded();
        // 429 — пауза сразу.
        assert_eq!(queue.failed(true), minutes(1));
    }

    #[test]
    fn one_track_is_not_retried_forever() {
        let mut queue = Queue::default();
        queue.set_auto(vec![job("a", Reason::Liked(1))]);
        let mut tries = 0;
        while let Some(started) = queue.start() {
            let (done, manual) = queue.finish(&started.track.id).unwrap();
            queue.retry(done, manual);
            tries += 1;
        }
        assert_eq!(tries, ATTEMPTS);
        queue.set_auto(vec![job("a", Reason::Liked(1))]);
        assert!(queue.start().is_none());
    }

    #[test]
    fn network_errors_do_not_spend_attempts() {
        let mut queue = Queue::default();
        queue.set_auto(vec![job("a", Reason::Liked(1))]);
        for _ in 0..ATTEMPTS * 2 {
            let started = queue.start().unwrap();
            let (done, manual) = queue.finish(&started.track.id).unwrap();
            queue.requeue(done, manual);
        }
        assert!(queue.has_waiting());
    }

    #[test]
    fn rejected_by_limits_waits_for_new_limits() {
        let mut queue = Queue::default();
        queue.give_up("a");
        queue.set_auto(vec![job("a", Reason::Liked(1))]);
        assert!(queue.start().is_none());
        queue.forget_attempts();
        queue.set_auto(vec![job("a", Reason::Liked(1))]);
        assert!(queue.start().is_some());
    }
}
