#![cfg(test)]

use std::path::PathBuf;

use super::*;

const MP3: StreamInfo = StreamInfo {
    codec: Codec::Mp3,
    kbps: Some(320),
};

/// Временная папка теста: удаляется при выходе.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("plastinka-offline-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self, uid: u64) -> Offline {
        let offline = Offline::new(&self.0, uid);
        offline.ignore_disk();
        offline
    }

    fn file(&self, uid: u64, name: &str) -> PathBuf {
        self.0.join(uid.to_string()).join(name)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Похожее на MP3: синхрослово и нули.
fn mp3(len: usize) -> Vec<u8> {
    let mut data = vec![0; len];
    for (to, from) in data.iter_mut().zip([0xFF, 0xFB, 0x90, 0x00]) {
        *to = from;
    }
    data
}

fn put(store: &Offline, id: &str, len: usize, reason: Reason) -> Result<(), OfflineError> {
    store.put(id, &mp3(len), MP3, reason)
}

fn ids(store: &Offline) -> Vec<String> {
    store.entries().unwrap().into_keys().collect()
}

#[test]
fn copy_is_saved_without_extension_and_read_back() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "42", 100, Reason::Single).unwrap();
    assert_eq!(std::fs::read(temp.file(1, "42")).unwrap(), mp3(100));
    assert!(temp.file(1, "index.json").is_file());
    let copy = store.load("42").unwrap().unwrap();
    assert_eq!((copy.data, copy.info), (mp3(100), MP3));
    assert!(store.entry("42").unwrap().unwrap().played.is_some());
    assert_eq!(store.total_size().unwrap(), 100);
    assert!(store.load("43").unwrap().is_none());
}

#[test]
fn reasons_add_up_and_last_one_removes_the_file() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "1", 10, Reason::Liked(5)).unwrap();
    put(&store, "1", 10, Reason::Played).unwrap();
    let reasons = store.entry("1").unwrap().unwrap().reasons;
    assert_eq!((reasons.liked, reasons.played), (Some(5), true));
    assert!(!store.remove_reason("1", Reason::Liked(0)).unwrap());
    assert!(temp.file(1, "1").is_file());
    assert!(store.remove_reason("1", Reason::Played).unwrap());
    assert!(!temp.file(1, "1").exists());
}

#[test]
fn lost_or_broken_index_is_rebuilt_from_files() {
    let temp = Temp::new();
    let dir = temp.0.join("1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("7"), mp3(50)).unwrap();
    std::fs::write(dir.join("8"), b"<html>").unwrap();
    for broken in [None, Some("не json"), Some(r#"{"version":99,"tracks":{}}"#)] {
        match broken {
            Some(text) => std::fs::write(dir.join("index.json"), text).unwrap(),
            None => assert!(!dir.join("index.json").exists()),
        }
        // Каждый раз новое хранилище: старое уже прочитало индекс.
        let store = temp.store(1);
        let entry = store.entry("7").unwrap().unwrap();
        assert_eq!((entry.codec, entry.size), (Codec::Mp3, 50));
        // Причина неизвестна: как скачанное вручную, само не вытесняется.
        assert!(entry.reasons.single && !entry.reasons.played);
        assert!(entry.track().is_none(), "данные дозагрузим при сети");
        assert_eq!(ids(&store), ["7"]);
        assert!(!dir.join("8").exists(), "не звук удалён");
        assert!(dir.join("index.json").is_file());
        drop(store);
        std::fs::remove_file(dir.join("index.json")).unwrap();
    }
}

#[test]
fn wrong_size_unknown_and_unfinished_files_are_removed() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "1", 100, Reason::Single).unwrap();
    put(&store, "2", 100, Reason::Single).unwrap();
    drop(store);
    // Укороченный файл, файл без записи и обрыв посреди записи.
    std::fs::write(temp.file(1, "1"), mp3(40)).unwrap();
    std::fs::write(temp.file(1, "3"), mp3(100)).unwrap();
    std::fs::write(temp.file(1, "4.part"), mp3(30)).unwrap();
    std::fs::write(temp.file(1, "index.json.part"), b"{").unwrap();
    let store = temp.store(1);
    assert_eq!(ids(&store), ["2"]);
    let mut names: Vec<_> = std::fs::read_dir(temp.0.join("1"))
        .unwrap()
        .map(|item| item.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["2", "index.json"]);
}

#[test]
fn copy_damaged_while_open_is_dropped_on_load() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "1", 100, Reason::Single).unwrap();
    put(&store, "2", 100, Reason::Single).unwrap();
    std::fs::write(temp.file(1, "1"), mp3(99)).unwrap();
    std::fs::write(temp.file(1, "2"), vec![b'x'; 100]).unwrap();
    for id in ["1", "2"] {
        assert!(store.load(id).unwrap().is_none());
        assert!(!temp.file(1, id).exists());
        assert!(store.entry(id).unwrap().is_none());
    }
}

#[test]
fn other_account_does_not_see_the_copy() {
    let temp = Temp::new();
    put(&temp.store(1), "1", 10, Reason::Single).unwrap();
    assert!(temp.store(2).load("1").unwrap().is_none());
    assert!(temp.store(1).load("1").unwrap().is_some());
}

#[test]
fn unsafe_track_numbers_are_rejected() {
    let temp = Temp::new();
    let store = temp.store(1);
    let long = "1".repeat(65);
    for id in [
        "",
        ".",
        "..",
        "../1",
        "a/b",
        r"a\b",
        "C:1",
        "1.part",
        "index.json",
        "con",
        "COM1",
        "тест",
        "1 2",
        long.as_str(),
    ] {
        assert!(
            matches!(
                put(&store, id, 10, Reason::Single),
                Err(OfflineError::BadId)
            ),
            "{id:?}"
        );
        assert!(store.load(id).unwrap().is_none(), "{id:?}");
    }
    for id in ["29238706", "0f6c8a5e-1b2c-4d3e-9f00-123456789abc"] {
        put(&store, id, 10, Reason::Single).unwrap();
    }
    // Чужой номер в подправленном индексе не становится путём.
    let text = std::fs::read_to_string(temp.file(1, "index.json")).unwrap();
    std::fs::write(
        temp.file(1, "index.json"),
        text.replace("29238706", "../../x"),
    )
    .unwrap();
    drop(store);
    assert_eq!(ids(&temp.store(1)).len(), 1);
}

#[test]
fn not_audio_is_not_saved() {
    let temp = Temp::new();
    let store = temp.store(1);
    let result = store.put("1", b"<html>", MP3, Reason::Single);
    assert!(matches!(result, Err(OfflineError::NotAudio)));
    assert!(!temp.file(1, "1").exists());
}

#[test]
fn logout_removes_all_accounts_and_closes_open_stores() {
    let temp = Temp::new();
    let first = temp.store(1);
    put(&first, "1", 10, Reason::Single).unwrap();
    put(&temp.store(2), "1", 10, Reason::Single).unwrap();
    remove_all(&temp.0).unwrap();
    assert!(!temp.0.exists());
    // Запоздавшая загрузка ничего не воскрешает.
    assert!(matches!(
        put(&first, "2", 10, Reason::Single),
        Err(OfflineError::Closed)
    ));
    assert!(!temp.0.exists());
    put(&temp.store(1), "2", 10, Reason::Single).unwrap();
}

#[test]
fn clear_removes_everything_and_keeps_working() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "1", 10, Reason::Single).unwrap();
    put(&temp.store(2), "1", 10, Reason::Single).unwrap();
    store.clear().unwrap();
    assert!(!temp.0.exists());
    assert!(ids(&store).is_empty());
    put(&store, "2", 10, Reason::Single).unwrap();
}

fn limits(liked: Option<usize>, played: usize, bytes: u64) -> Limits {
    Limits {
        liked,
        played,
        bytes,
    }
}

#[test]
fn limits_evict_on_save_and_protect_manual_and_playing() {
    let temp = Temp::new();
    let store = temp.store(1);
    store.set_limits(limits(Some(2), 2, 1000));
    put(&store, "1", 100, Reason::Liked(10)).unwrap();
    put(&store, "2", 100, Reason::Liked(20)).unwrap();
    // Третий лайк новее: уходит самый старый.
    put(&store, "3", 100, Reason::Liked(30)).unwrap();
    assert_eq!(ids(&store), ["2", "3"]);
    // Лайк старее всех хранимых не сохраняется, никого не трогая.
    let old = put(&store, "4", 100, Reason::Liked(1));
    assert!(matches!(old, Err(OfflineError::OverCount)));
    assert_eq!(ids(&store), ["2", "3"]);
    // Места нет: вручную скачанное вытесняет сыгранное и старые лайки.
    put(&store, "5", 100, Reason::Played).unwrap();
    store.set_playing(Some("5"));
    put(&store, "6", 750, Reason::Single).unwrap();
    assert_eq!(ids(&store), ["3", "5", "6"]);
    assert!(!temp.file(1, "2").exists());
    // Остались ручная и играющий: новой не хватает места, ничего не удалено.
    store.set_limits(limits(Some(2), 2, 900));
    let over = put(&store, "7", 200, Reason::Single);
    assert!(matches!(over, Err(OfflineError::Limit)));
    assert_eq!(ids(&store), ["3", "5", "6"]);
    // Уменьшение лимита приводит в порядок по просьбе.
    store.enforce().unwrap();
    assert_eq!(ids(&store), ["5", "6"]);
}

#[test]
fn low_disk_space_stops_saving() {
    let temp = Temp::new();
    let store = temp.store(1);
    lock(&store.inner.settings).free = |_| Some(RESERVE + 5);
    let result = put(&store, "1", 10, Reason::Single);
    assert!(matches!(result, Err(OfflineError::DiskFull)));
    assert!(!temp.file(1, "1").exists());
    lock(&store.inner.settings).free = |_| Some(RESERVE + 10);
    put(&store, "1", 10, Reason::Single).unwrap();
}

/// Свободное место настоящего диска узнаётся и для ещё не созданной папки.
#[cfg(windows)]
#[test]
fn free_space_is_known_on_windows() {
    let temp = Temp::new();
    assert!(disk::free(&temp.0.join("нет").join("такой")).unwrap() > 0);
}

fn titled(id: &str) -> Track {
    Track {
        id: id.to_owned(),
        title: Some(format!("Трек {id}")),
        version: None,
        artists: Vec::new(),
        album_id: None,
        album_title: None,
        duration: Some(std::time::Duration::from_secs(60)),
        available: true,
        cover_uri: None,
        warning: crate::api::Warning::None,
        loudness: None,
        lyrics: None,
    }
}

#[test]
fn metadata_is_kept_in_the_index_across_restarts() {
    let temp = Temp::new();
    let store = temp.store(1);
    store.hint("1", &titled("1"));
    put(&store, "1", 10, Reason::Single).unwrap();
    put(&store, "2", 10, Reason::Single).unwrap();
    store
        .update(&[Change::Describe("2".to_owned(), Box::new(titled("2")))])
        .unwrap();
    drop(store);
    let store = temp.store(1);
    for id in ["1", "2"] {
        assert_eq!(store.entry(id).unwrap().unwrap().track(), Some(titled(id)));
    }
}

#[test]
fn batch_adds_and_drops_reasons_with_one_write() {
    let temp = Temp::new();
    let store = temp.store(1);
    for id in ["1", "2", "3"] {
        put(&store, id, 10, Reason::Single).unwrap();
    }
    put(&store, "4", 10, Reason::Liked(1)).unwrap();
    let index = temp.file(1, "index.json");
    let before = std::fs::read(&index).unwrap();
    // Ничего не меняется — индекс не переписывается.
    store
        .update(&[Change::Add("нет".to_owned(), Reason::Liked(9))])
        .unwrap();
    assert_eq!(std::fs::read(&index).unwrap(), before);
    store
        .update(&[
            Change::Add("1".to_owned(), Reason::Liked(7)),
            Change::Add("2".to_owned(), Reason::Liked(8)),
            Change::Drop("3".to_owned(), Reason::Single),
            Change::Drop("4".to_owned(), Reason::Liked(0)),
        ])
        .unwrap();
    assert_eq!(ids(&store), ["1", "2"]);
    assert_eq!(store.entry("2").unwrap().unwrap().reasons.liked, Some(8));
    assert!(!temp.file(1, "3").exists() && !temp.file(1, "4").exists());
}

#[test]
fn removed_and_bad_tracks_are_remembered_until_downloaded_again() {
    let temp = Temp::new();
    let store = temp.store(1);
    // Копия замены под чужим номером удаляется по номеру из списка.
    store.hint("9", &titled("1"));
    put(&store, "9", 10, Reason::Liked(1)).unwrap();
    store.refuse("1").unwrap();
    assert!(ids(&store).is_empty() && !temp.file(1, "9").exists());
    put(&store, "2", 10, Reason::Played).unwrap();
    store.reject("2").unwrap();
    drop(store);
    let store = temp.store(1);
    let index = store.snapshot().unwrap();
    assert!(index.refused.contains("1") && index.bad.contains("2"));
    store.allow("1").unwrap();
    store.allow("2").unwrap();
    let index = store.snapshot().unwrap();
    assert!(index.refused.is_empty() && index.bad.is_empty());
}

#[test]
fn changed_replacement_takes_reasons_from_the_old_copy() {
    let temp = Temp::new();
    let store = temp.store(1);
    store.hint("1", &titled("1"));
    put(&store, "1", 10, Reason::Liked(3)).unwrap();
    store.hint("9", &titled("1"));
    put(&store, "9", 10, Reason::Played).unwrap();
    assert_eq!(ids(&store), ["9"]);
    let reasons = store.entry("9").unwrap().unwrap().reasons;
    assert_eq!((reasons.liked, reasons.played), (Some(3), true));
}

#[test]
fn requests_survive_restart_until_removed() {
    let temp = Temp::new();
    let store = temp.store(1);
    store.want(&titled("2")).unwrap();
    store.want(&titled("1")).unwrap();
    drop(store);
    let store = temp.store(1);
    let mut wanted = store.snapshot().unwrap().wanted_tracks();
    wanted.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(wanted, [titled("1"), titled("2")]);
    store.unwant("1").unwrap();
    store.refuse("2").unwrap();
    assert!(store.snapshot().unwrap().wanted.is_empty());
    store.want(&titled("3")).unwrap();
    store.clear().unwrap();
    assert!(store.snapshot().unwrap().wanted.is_empty());
}

#[test]
fn old_index_without_requests_is_read() {
    let temp = Temp::new();
    std::fs::create_dir_all(temp.0.join("1")).unwrap();
    std::fs::write(temp.file(1, "index.json"), r#"{"version":1,"tracks":{}}"#).unwrap();
    assert!(temp.store(1).snapshot().unwrap().wanted.is_empty());
}

#[test]
fn liked_snapshot_survives_opening_the_index() {
    let temp = Temp::new();
    let store = temp.store(1);
    assert_eq!(store.load_liked().unwrap(), None);
    let liked = vec![titled("5"), titled("6")];
    store.save_liked(&liked).unwrap();
    put(&store, "1", 10, Reason::Single).unwrap();
    drop(store);
    // Открытие индекса убирает незнакомые файлы, но не снимок.
    let store = temp.store(1);
    assert_eq!(ids(&store), ["1"]);
    assert_eq!(store.load_liked().unwrap(), Some(liked));
    std::fs::write(temp.file(1, "liked.json"), "не json").unwrap();
    assert_eq!(store.load_liked().unwrap(), None);
    // Выход из аккаунта и вход в другой уносят и снимок.
    temp.store(2).remove_other_accounts().unwrap();
    assert!(!temp.file(1, "liked.json").exists());
}

#[test]
fn clear_cancels_downloads_started_before_it() {
    let temp = Temp::new();
    let store = temp.store(1);
    let epoch = store.epoch();
    store.clear().unwrap();
    assert!(matches!(
        store.put_at(epoch, "1", &mp3(10), MP3, Reason::Single),
        Err(OfflineError::Cancelled)
    ));
    assert!(!temp.file(1, "1").exists());
}

#[test]
fn another_account_removes_previous_copies() {
    let temp = Temp::new();
    let old = temp.store(1);
    put(&old, "1", 10, Reason::Single).unwrap();
    std::fs::create_dir_all(temp.0.join("чужое")).unwrap();
    let new = temp.store(2);
    put(&new, "2", 10, Reason::Single).unwrap();
    new.remove_other_accounts().unwrap();
    assert!(!temp.0.join("1").exists());
    assert!(temp.file(2, "2").is_file() && temp.0.join("чужое").is_dir());
}

#[test]
fn saved_tracks_are_listed_newest_first() {
    let temp = Temp::new();
    let store = temp.store(1);
    store.hint("1", &titled("1"));
    put(&store, "1", 10, Reason::Single).unwrap();
    // Без данных трека показать нечего.
    put(&store, "2", 10, Reason::Single).unwrap();
    let list = store.saved_tracks().unwrap();
    assert_eq!(list.len(), 1);
    assert!(
        list.first()
            .is_some_and(|(id, track, saved)| id == "1" && *track == titled("1") && *saved > 0)
    );
}

/// Копия есть — `save` не ходит в сеть.
#[test]
fn save_of_existing_copy_makes_no_requests() {
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "1", 10, Reason::Single).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let http = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(proxy).unwrap())
        .build()
        .unwrap();
    let access = Access {
        http: &http,
        audio_http: &http,
        token: "test",
        quality: crate::api::AudioQuality::default(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(save(&store, &access, "1", Reason::Played))
        .unwrap();
    assert!(listener.accept().is_err(), "запросов не было");
    assert!(store.entry("1").unwrap().unwrap().reasons.played);
}

fn entry(size: u64, liked: Option<u64>, single: bool, played: Option<u64>) -> Entry {
    let info = StreamInfo {
        codec: Codec::Mp3,
        kbps: None,
    };
    let mut entry = Entry::new(info, size, 0);
    entry.played = played;
    entry.reasons = Reasons {
        liked,
        single,
        played: played.is_some(),
    };
    entry
}

fn map(items: &[(&str, Entry)]) -> BTreeMap<String, Entry> {
    items
        .iter()
        .map(|(id, entry)| ((*id).to_owned(), entry.clone()))
        .collect()
}

fn removed(plan: &limits::Plan) -> Vec<&str> {
    plan.remove.iter().map(|(id, _)| id.as_str()).collect()
}

#[test]
fn over_count_takes_oldest_likes_and_longest_unplayed() {
    let entries = map(&[
        ("new", entry(1, Some(30), false, None)),
        ("old", entry(1, Some(10), false, None)),
        ("heard", entry(1, None, false, Some(5))),
        ("stale", entry(1, None, false, Some(2))),
    ]);
    let plan = limits::plan(&entries, &limits(Some(1), 1, 100), None);
    assert_eq!(removed(&plan), ["old", "stale"]);
    assert!(plan.unlike.is_empty() && !plan.full);
    // «Все» лайки: по числу не уходят.
    let plan = limits::plan(&entries, &limits(None, 2, 100), None);
    assert!(plan.is_empty());
}

#[test]
fn over_space_takes_played_first_then_oldest_likes() {
    let entries = map(&[
        ("like-new", entry(10, Some(30), false, None)),
        ("like-old", entry(10, Some(10), false, None)),
        ("heard", entry(10, None, false, Some(9))),
        ("stale", entry(10, None, false, Some(3))),
    ]);
    let space = |bytes| limits::plan(&entries, &limits(None, 10, bytes), None);
    assert!(space(40).is_empty());
    assert_eq!(removed(&space(30)), ["stale"]);
    assert_eq!(removed(&space(20)), ["stale", "heard"]);
    assert_eq!(removed(&space(10)), ["stale", "heard", "like-old"]);
}

#[test]
fn track_with_two_reasons_loses_only_one() {
    let entries = map(&[
        ("manual", entry(10, Some(1), true, None)),
        ("heard", entry(10, Some(2), false, Some(50))),
        ("new", entry(10, Some(3), false, None)),
    ]);
    // Лайки сверх числа: у обоих остаётся другая причина.
    let plan = limits::plan(&entries, &limits(Some(1), 5, 100), None);
    assert_eq!(plan.unlike, ["manual", "heard"]);
    assert!(plan.remove.is_empty());
    // По месту лайкнутый и сыгранный идёт в очереди лайков; ручной остаётся.
    let plan = limits::plan(&entries, &limits(None, 5, 20), None);
    assert_eq!(removed(&plan), ["heard"]);
}

#[test]
fn manual_copies_are_never_evicted() {
    let entries = map(&[
        ("a", entry(10, None, true, None)),
        ("b", entry(10, None, true, Some(1))),
        ("new", entry(10, None, false, Some(100))),
    ]);
    let plan = limits::plan(&entries, &limits(Some(0), 0, 15), None);
    assert_eq!(removed(&plan), ["new"]);
    assert!(plan.full);
    assert!(matches!(plan.rejects("new"), Some(OfflineError::OverCount)));
    assert!(matches!(plan.rejects("a"), Some(OfflineError::Limit)));
}

#[test]
fn playing_track_is_not_evicted() {
    let entries = map(&[
        ("playing", entry(10, None, false, Some(1))),
        ("other", entry(10, None, false, Some(2))),
    ]);
    let plan = limits::plan(&entries, &limits(None, 10, 10), Some("playing"));
    assert_eq!(removed(&plan), ["other"]);
    let plan = limits::plan(&entries, &limits(None, 0, 100), Some("playing"));
    assert_eq!(removed(&plan), ["other"]);
}

/// Плеер берёт копию: ни одного запроса ни за ссылкой, ни за звуком; без копии
/// и с битой копией — поток.
#[cfg(debug_assertions)]
mod player {
    use std::time::Duration;

    use super::*;
    use crate::player::test_support;

    #[test]
    fn copy_plays_without_requests() {
        let temp = Temp::new();
        let store = temp.store(1);
        let audio = crate::player::fake_audio(false, 10);
        store.put("1", &audio, MP3, Reason::Single).unwrap();
        let played = test_support::play_track(Some(store), "1");
        assert_eq!(played.links, 0, "поток не запрашивали");
        assert!(played.from_copy);
        assert_eq!(played.stream, Some(MP3));
        assert!(
            played.position > Duration::from_secs(9),
            "{:?}",
            played.position
        );
    }

    #[test]
    fn broken_or_missing_copy_falls_back_to_stream() {
        let temp = Temp::new();
        let store = temp.store(1);
        put(&store, "1", 100, Reason::Single).unwrap();
        std::fs::write(temp.file(1, "1"), mp3(20)).unwrap();
        for id in ["1", "2"] {
            let played = test_support::play_track(Some(store.clone()), id);
            assert_eq!(played.links, 1, "{id}");
            assert!(!played.from_copy);
            assert!(played.position > Duration::from_secs(9), "{id}");
        }
        assert!(store.entry("1").unwrap().is_none());
    }

    /// Плеер без сети: копия играет, а без копии ссылку не просят.
    #[test]
    fn without_network_only_copies_play() {
        let temp = Temp::new();
        let store = temp.store(1);
        let audio = crate::player::fake_audio(false, 10);
        store.put("1", &audio, MP3, Reason::Single).unwrap();
        let played = test_support::play_with(Some(store.clone()), "1", false);
        assert!(played.from_copy && played.links == 0);
        for offline in [Some(store), None] {
            let missing = test_support::play_with(offline, "2", false);
            assert!(!missing.from_copy && missing.links == 0);
            assert_eq!(missing.position, Duration::ZERO);
        }
    }
}

#[test]
fn copy_by_link_has_its_own_key_and_follows_the_link() {
    const OLD: &str = "https://example.invalid/old.mp3";
    const NEW: &str = "https://example.invalid/new.mp3";
    let temp = Temp::new();
    let store = temp.store(1);
    put(&store, "42", 10, Reason::Single).unwrap();
    let track = Track::missing("42");
    store.hint(OLD, &track);
    assert!(store.put_url(OLD, &mp3(20), Reason::Liked(3)).unwrap());
    let key = url_key("42");
    // Одна копия на трек: прежняя уступает, её повод переходит к новой.
    assert_eq!(ids(&store), std::slice::from_ref(&key));
    assert_eq!(key_track(&key), "42");
    assert_eq!(store.find_url(OLD).unwrap().as_deref(), Some(key.as_str()));
    assert_eq!(store.load_url(OLD).unwrap().unwrap().data, mp3(20));
    assert!(store.load_url(NEW).unwrap().is_none());
    // Ссылка сменилась: новая копия на месте старой, поводы остаются.
    store.hint(NEW, &track);
    assert!(store.put_url(NEW, &mp3(30), Reason::Single).unwrap());
    assert!(store.find_url(OLD).unwrap().is_none());
    let entry = store.entry(&key).unwrap().unwrap();
    assert_eq!(entry.source.as_deref(), Some(NEW));
    assert_eq!((entry.reasons.liked, entry.reasons.single), (Some(3), true));
    assert_eq!(entry.origin(&key), "42");
    assert_eq!(std::fs::read(temp.file(1, &key)).unwrap(), mp3(30));
}
