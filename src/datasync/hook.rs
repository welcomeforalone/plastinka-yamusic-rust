//! Отладочный хук `PLASTINKA_TEST_DATASYNC=<имя>`: вместо сети — поддельная
//! база DataSync в памяти. Работает только в отладочной сборке и только с
//! фальшивым токеном (`PLASTINKA_TEST_TOKEN`). Ничего не пишет: кэш на диск
//! не сохраняется, выгрузка никуда не уходит, база живёт до выхода.
//!
//! Имена: `sample` (два других устройства с данными за последние дни, свои
//! записи ещё не выгружались), `empty` (базы нет: создаётся при первом цикле,
//! других устройств нет), `own-restore` (в базе уже лежат свои записи больше
//! локальных: проверка восстановления), `401` (нет доступа), `offline` (нет
//! связи), `slow` (каждый ответ через 10 с, потом как `sample`: проверка
//! выхода за 3 секунды), `conflict` (первые две записи отвечают 409, потом
//! как `sample`). Любое другое непустое имя — как `sample`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::client::{Change, DataSyncTransport, Delta, Record, Snapshot};
use super::error::SyncError;
use super::file::{self, DeviceInfo, DeviceStats};
use crate::api::{civil_from_days, days_from_civil};
use crate::plugins::listen_time::{ListenStats, Streak, today_local};

const SLOW: Duration = Duration::from_secs(10);
/// Столько первых записей в режиме `conflict` отвечают 409.
const CONFLICTS: usize = 2;
const LAPTOP_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PHONE_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Sample,
    Empty,
    OwnRestore,
    Unauthorized,
    Offline,
    Slow,
    Conflict,
}

/// Режим хука; `None` — хук не включён или нет фальшивого токена.
pub fn mode() -> Option<Mode> {
    if !crate::storage::test_hooks_active() {
        return None;
    }
    let name = std::env::var("PLASTINKA_TEST_DATASYNC").ok()?;
    parse_mode(&name)
}

fn parse_mode(name: &str) -> Option<Mode> {
    match name.trim() {
        "" => None,
        "empty" => Some(Mode::Empty),
        "own-restore" => Some(Mode::OwnRestore),
        "401" => Some(Mode::Unauthorized),
        "offline" => Some(Mode::Offline),
        "slow" => Some(Mode::Slow),
        "conflict" => Some(Mode::Conflict),
        _ => Some(Mode::Sample),
    }
}

struct Db {
    revision: u64,
    records: BTreeMap<(String, String), Record>,
}

impl Db {
    fn new(revision: u64) -> Self {
        Self {
            revision,
            records: BTreeMap::new(),
        }
    }

    fn add(&mut self, device: &DeviceStats) {
        let records = std::iter::once(file::device_record(device))
            .chain(file::days_records(&device.info, &device.stats));
        for record in records {
            self.records
                .insert((record.collection.clone(), record.id.clone()), record);
        }
    }
}

/// Поддельная база.
pub struct FakeDataSync {
    mode: Mode,
    db: Mutex<Option<Db>>,
    /// Сколько записей уже пришло (для режима `conflict`).
    pushes: AtomicUsize,
}

impl FakeDataSync {
    /// `own` — это устройство: в режиме `own-restore` в базе уже есть его
    /// записи.
    pub fn new(mode: Mode, own: &DeviceInfo) -> Self {
        let db = match mode {
            Mode::Empty => None,
            _ => {
                let mut db = Db::new(10);
                for device in sample_devices() {
                    db.add(&device);
                }
                if mode == Mode::OwnRestore {
                    db.add(&own_backup(own));
                }
                Some(db)
            }
        };
        Self {
            mode,
            db: Mutex::new(db),
            pushes: AtomicUsize::new(0),
        }
    }

    fn db(&self) -> MutexGuard<'_, Option<Db>> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Задержка или ошибка режима, общие для всех запросов.
    async fn gate(&self) -> Result<(), SyncError> {
        match self.mode {
            Mode::Offline => Err(SyncError::Unavailable),
            Mode::Unauthorized => Err(SyncError::Denied),
            Mode::Slow => {
                tokio::time::sleep(SLOW).await;
                Ok(())
            }
            Mode::Sample | Mode::Empty | Mode::OwnRestore | Mode::Conflict => Ok(()),
        }
    }
}

/// Данные за последние дни, считая от сегодня.
fn make_device(
    id: &str,
    name: &str,
    platform: &str,
    offsets: &[(i64, u64)],
    best: u64,
) -> DeviceStats {
    let today = days_from_civil(today_local());
    let mut stats = ListenStats::default();
    let mut last = None;
    for &(back, secs) in offsets {
        let day = civil_from_days(today - back);
        stats.add(day, secs);
        last = last.max(Some(day));
    }
    let count = u64::try_from(offsets.len()).unwrap_or(0);
    stats.streak = Streak {
        count,
        best: count.max(best),
        last,
    };
    DeviceStats {
        info: DeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            platform: platform.to_owned(),
        },
        updated: crate::plugins::unix_now(),
        stats,
    }
}

/// «Ноутбук» и «телефон».
fn sample_devices() -> Vec<DeviceStats> {
    vec![
        make_device(
            LAPTOP_ID,
            "Ноутбук",
            "linux",
            &[(0, 2_400), (1, 5_100), (2, 3_700), (3, 1_800), (5, 4_200)],
            9,
        ),
        make_device(
            PHONE_ID,
            "Телефон",
            "android",
            &[(0, 1_200), (2, 900), (4, 2_600), (6, 3_300)],
            9,
        ),
    ]
}

/// Свои записи в базе: заметно больше, чем обычно у локальной статистики.
fn own_backup(own: &DeviceInfo) -> DeviceStats {
    make_device(
        &own.id,
        &own.name,
        &own.platform,
        &[(0, 7_200), (1, 9_000), (2, 5_400), (3, 3_600)],
        14,
    )
}

impl DataSyncTransport for FakeDataSync {
    async fn info(&self, _token: &str) -> Result<Option<u64>, SyncError> {
        self.gate().await?;
        Ok(self.db().as_ref().map(|db| db.revision))
    }

    async fn create(&self, _token: &str) -> Result<(), SyncError> {
        self.gate().await?;
        let mut db = self.db();
        if db.is_none() {
            *db = Some(Db::new(1));
        }
        Ok(())
    }

    async fn snapshot(&self, _token: &str) -> Result<Snapshot, SyncError> {
        self.gate().await?;
        let db = self.db();
        let db = db.as_ref().ok_or(SyncError::NotFound)?;
        Ok(Snapshot {
            revision: Some(db.revision),
            records: db.records.values().cloned().collect(),
        })
    }

    async fn push(
        &self,
        _token: &str,
        revision: u64,
        delta: &Delta,
    ) -> Result<Option<u64>, SyncError> {
        self.gate().await?;
        let mut db = self.db();
        let db = db.as_mut().ok_or(SyncError::NotFound)?;
        if self.mode == Mode::Conflict && self.pushes.fetch_add(1, Ordering::SeqCst) < CONFLICTS {
            // Кто-то «записал» раньше: ревизия ушла вперёд.
            db.revision = db.revision.saturating_add(1);
            return Err(SyncError::Conflict);
        }
        if revision != db.revision {
            return Err(SyncError::Conflict);
        }
        for change in &delta.changes {
            match change {
                Change::Set(record) => {
                    db.records.insert(
                        (record.collection.clone(), record.id.clone()),
                        record.clone(),
                    );
                }
                Change::Delete { collection, id } => {
                    db.records.remove(&(collection.clone(), id.clone()));
                }
            }
        }
        db.revision = db.revision.saturating_add(1);
        Ok(Some(db.revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::fixtures::ID;

    fn own() -> DeviceInfo {
        DeviceInfo {
            id: ID.to_owned(),
            name: "ПК".to_owned(),
            platform: "windows".to_owned(),
        }
    }

    #[test]
    fn names_map_to_modes() {
        assert_eq!(parse_mode("sample"), Some(Mode::Sample));
        assert_eq!(parse_mode(" empty "), Some(Mode::Empty));
        assert_eq!(parse_mode("own-restore"), Some(Mode::OwnRestore));
        assert_eq!(parse_mode("401"), Some(Mode::Unauthorized));
        assert_eq!(parse_mode("offline"), Some(Mode::Offline));
        assert_eq!(parse_mode("slow"), Some(Mode::Slow));
        assert_eq!(parse_mode("conflict"), Some(Mode::Conflict));
        assert_eq!(parse_mode("что-то"), Some(Mode::Sample));
        assert_eq!(parse_mode("  "), None);
    }

    #[tokio::test]
    async fn sample_and_restore_snapshots_decode() {
        let fake = FakeDataSync::new(Mode::Sample, &own());
        let snapshot = fake.snapshot("t").await.unwrap();
        let decoded = file::decode(&snapshot.records, ID);
        assert_eq!(decoded.others.len(), 2);
        assert!(decoded.own.is_none());
        let fake = FakeDataSync::new(Mode::OwnRestore, &own());
        let snapshot = fake.snapshot("t").await.unwrap();
        assert!(file::decode(&snapshot.records, ID).own.is_some());
    }

    #[tokio::test]
    async fn empty_mode_has_no_base_until_created() {
        let fake = FakeDataSync::new(Mode::Empty, &own());
        assert_eq!(fake.info("t").await, Ok(None));
        assert_eq!(fake.snapshot("t").await, Err(SyncError::NotFound));
        assert_eq!(fake.create("t").await, Ok(()));
        assert!(fake.info("t").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn error_modes_and_conflicts() {
        assert_eq!(
            FakeDataSync::new(Mode::Offline, &own()).info("t").await,
            Err(SyncError::Unavailable)
        );
        assert_eq!(
            FakeDataSync::new(Mode::Unauthorized, &own())
                .snapshot("t")
                .await,
            Err(SyncError::Denied)
        );
        let fake = FakeDataSync::new(Mode::Conflict, &own());
        let delta = Delta {
            id: "d".to_owned(),
            changes: Vec::new(),
        };
        let mut revision = fake.info("t").await.unwrap().unwrap();
        for _ in 0..CONFLICTS {
            assert_eq!(
                fake.push("t", revision, &delta).await,
                Err(SyncError::Conflict)
            );
            revision = fake.info("t").await.unwrap().unwrap();
        }
        assert!(fake.push("t", revision, &delta).await.is_ok());
    }
}
