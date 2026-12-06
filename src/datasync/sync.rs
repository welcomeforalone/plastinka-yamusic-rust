//! Один цикл синхронизации через DataSync. Всё без окна: интерфейс зовёт
//! [`DataSyncEnv::sync`] по расписанию (спека `docs/api/datasync.md`, §6) и
//! показывает результат.
//!
//! Цикл: сведения о базе (404 — создать) → снимок, если ревизия не совпала с
//! кэшем (и в первом цикле запуска) → свои записи как резервная копия
//! (восстановление) → выгрузка изменившихся своих записей (409 — повтор) →
//! кэш. Ошибки не трогают локальную статистику: окно получает только
//! результат.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::cache::{Cache, system_path};
use super::client::{Change, DataSyncTransport, Delta, Record};
use super::error::SyncError;
use super::file::{self, DAYS, DeviceInfo, DeviceStats};
use super::merge::combine;
use crate::plugins::listen_time::{self, ListenStats};
use crate::plugins::unix_now;
use crate::storage::blocking;

/// Сколько раз пробуем записать при устаревшей ревизии.
const MAX_PUSH_ATTEMPTS: usize = 3;

/// Что известно об остальных устройствах между циклами. Живёт у вызывающего,
/// передаётся в [`DataSyncEnv::sync`] по `&mut`.
#[derive(Debug, Clone, Default)]
pub struct SyncState {
    cache: Cache,
    /// Куда писать кэш; `None` — только в памяти.
    path: Option<PathBuf>,
    /// В этом запуске снимок уже скачан и свои записи в нём проверены:
    /// пока этого не было, выгружать нельзя (пустой локальный файл затёр бы
    /// резервную копию в базе).
    checked: bool,
}

impl SyncState {
    /// Состояние с кэшем с диска (блокирующее; в тестах и с тестовыми хуками
    /// кэш пуст и на диск не пишется). Зовут при запуске: так остальные
    /// устройства видны без сети.
    pub fn load() -> Self {
        Self::with_path(system_path())
    }

    /// Состояние с кэшем из файла `path`.
    pub fn with_path(path: Option<PathBuf>) -> Self {
        let cache = path.as_deref().map(Cache::load_from).unwrap_or_default();
        Self {
            cache,
            path,
            checked: false,
        }
    }

    /// Остальные устройства из кэша, по именам.
    pub fn devices(&self) -> Vec<DeviceStats> {
        self.cache.devices()
    }

    /// Unix-время последней удавшейся синхронизации.
    pub fn synced_at(&self) -> Option<u64> {
        (self.cache.synced_at > 0).then_some(self.cache.synced_at)
    }

    /// Свои данные плюс остальные устройства из кэша: для экрана «Статистика».
    pub fn combined(&self, local: &ListenStats, own_id: &str) -> ListenStats {
        combine(local, own_id, &self.devices())
    }

    /// Статистику сбросили явно: при следующей выгрузке свои дни в базе
    /// удаляются, а не восстанавливаются.
    pub fn mark_reset(&mut self) {
        self.cache.reset_pending = true;
    }

    pub fn reset_pending(&self) -> bool {
        self.cache.reset_pending
    }

    /// Записывает кэш на диск (если у состояния есть путь); сбой не важен.
    pub async fn persist(&self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let cache = self.cache.clone();
        let _ = blocking(move || {
            let _ = cache.save_to(&path);
            Ok(())
        })
        .await;
    }
}

/// Итог цикла. Ошибка не портит остальное: `devices` — последние известные
/// данные устройств.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub devices: Vec<DeviceStats>,
    pub synced_at: Option<u64>,
    pub error: Option<SyncError>,
    /// Свои дни в базе оказались больше локальных: статистика, поднятая до
    /// значений из базы. Окно объединяет её с текущей и сохраняет обычным
    /// путём (с резервными копиями).
    pub restored: Option<ListenStats>,
}

/// Синхронизация: транспорт и данные этого устройства.
pub struct DataSyncEnv<T: DataSyncTransport> {
    pub(super) transport: T,
    pub(super) device: DeviceInfo,
}

/// Что выгрузить: изменения и таблица отпечатков после удачной записи.
struct Plan {
    changes: Vec<Change>,
    own_after: BTreeMap<String, u64>,
}

/// Свои изменившиеся записи. `known` — отпечатки того, что уже в базе;
/// `reset` — после явного сброса выгружаем всё и удаляем из базы свои дни,
/// которых теперь нет (`remote_days`).
fn plan_own(
    device: &DeviceInfo,
    now: u64,
    stats: &ListenStats,
    known: &BTreeMap<String, u64>,
    reset: bool,
    remote_days: &[String],
) -> Plan {
    let mut stats = stats.clone();
    stats.previous_session = 0;
    let empty = stats.days.is_empty() && stats.streak.last.is_none();
    let mut plan = Plan {
        changes: Vec::new(),
        own_after: known.clone(),
    };
    // Пустые данные без сброса не выгружаем.
    if empty && !reset {
        return plan;
    }
    let own = DeviceStats {
        info: device.clone(),
        updated: now,
        stats,
    };
    let devices = file::device_record(&own);
    let days = file::days_records(&own.info, &own.stats);
    let is_new = |record: &Record| {
        reset || known.get(&file::record_key(record)) != Some(&file::fingerprint(record))
    };
    let days_changed: Vec<Record> = days.iter().filter(|r| is_new(r)).cloned().collect();
    let deletes: Vec<&String> = if reset {
        remote_days
            .iter()
            .filter(|id| !days.iter().any(|record| &record.id == *id))
            .collect()
    } else {
        Vec::new()
    };
    if !is_new(&devices) && days_changed.is_empty() && deletes.is_empty() {
        return plan;
    }
    for id in deletes {
        plan.own_after.remove(&format!("{DAYS}/{id}"));
        plan.changes.push(Change::Delete {
            collection: DAYS.to_owned(),
            id: id.clone(),
        });
    }
    // `devices` уходит с каждой выгрузкой: в нём время обновления.
    for record in std::iter::once(devices).chain(days_changed) {
        plan.own_after
            .insert(file::record_key(&record), file::fingerprint(&record));
        plan.changes.push(Change::Set(record));
    }
    plan
}

impl<T: DataSyncTransport> DataSyncEnv<T> {
    /// Данные этого устройства (идентификатор, имя, платформа).
    pub fn device(&self) -> &DeviceInfo {
        &self.device
    }

    /// Один цикл. `token` — токен Музыки; `local` — свои данные, уже
    /// прочитанные из файла (до этого синхронизировать нельзя).
    pub async fn sync(
        &self,
        token: &str,
        state: &mut SyncState,
        local: &ListenStats,
    ) -> SyncReport {
        self.sync_at(unix_now(), token, state, local).await
    }

    pub(super) async fn sync_at(
        &self,
        now: u64,
        token: &str,
        state: &mut SyncState,
        local: &ListenStats,
    ) -> SyncReport {
        let mut restored = None;
        let error = self
            .run(now, token, state, local, &mut restored)
            .await
            .err();
        SyncReport {
            devices: state.devices(),
            synced_at: state.synced_at(),
            error,
            restored,
        }
    }

    /// Цикл; базу, которую удалили, создаёт заново и повторяет один раз.
    async fn run(
        &self,
        now: u64,
        token: &str,
        state: &mut SyncState,
        local: &ListenStats,
        restored: &mut Option<ListenStats>,
    ) -> Result<(), SyncError> {
        match self.attempt(now, token, state, local, restored).await {
            Err(SyncError::NotFound) => {
                self.transport.create(token).await?;
                state.cache.forget_remote();
                match self.attempt(now, token, state, local, restored).await {
                    Err(SyncError::NotFound) => Err(SyncError::UnexpectedStatus(404)),
                    other => other,
                }
            }
            other => other,
        }
    }

    /// Ревизия базы; базы нет — создаём (в ней ничего нет, кэш забывается).
    async fn revision(&self, token: &str, state: &mut SyncState) -> Result<u64, SyncError> {
        if let Some(revision) = self.transport.info(token).await? {
            return Ok(revision);
        }
        self.transport.create(token).await?;
        state.cache.forget_remote();
        self.transport
            .info(token)
            .await?
            .ok_or(SyncError::InvalidResponse)
    }

    async fn attempt(
        &self,
        now: u64,
        token: &str,
        state: &mut SyncState,
        local: &ListenStats,
        restored: &mut Option<ListenStats>,
    ) -> Result<(), SyncError> {
        let revision = self.revision(token, state).await?;
        let reset = state.cache.reset_pending;
        let mut effective = local.clone();
        let mut base = revision;
        let mut remote_days = Vec::new();
        // Снимок нужен, если ревизия изменилась, в этом запуске его ещё не
        // было (проверка резервной копии) или после сброса (что удалять).
        if reset || state.cache.revision != Some(revision) || !state.checked {
            let snapshot = self.transport.snapshot(token).await?;
            base = snapshot.revision.map_or(revision, |rev| rev.max(revision));
            let decoded = file::decode(&snapshot.records, &self.device.id);
            state.cache.devices = decoded.others;
            state.cache.revision = Some(base);
            state.checked = true;
            remote_days = decoded.own_days_ids;
            // Свои записи в базе — резервная копия: берём максимум по дню.
            if !reset && let Some(remote) = decoded.own {
                let merged = listen_time::merge(local, &remote);
                if merged != *local {
                    *restored = Some(merged.clone());
                    effective = merged;
                }
            }
        }

        let plan = plan_own(
            &self.device,
            now,
            &effective,
            &state.cache.own,
            reset,
            &remote_days,
        );
        if !plan.changes.is_empty() {
            let delta = Delta {
                id: uuid::Uuid::new_v4().to_string(),
                changes: plan.changes,
            };
            let (new_revision, conflicted) = self.push(token, base, &delta).await?;
            state.cache.own = plan.own_after;
            state.cache.reset_pending = false;
            if conflicted {
                // Пока мы писали, писал кто-то ещё: чужие данные устарели.
                let snapshot = self.transport.snapshot(token).await?;
                state.cache.devices = file::decode(&snapshot.records, &self.device.id).others;
                state.cache.revision = snapshot.revision.max(new_revision);
            } else {
                state.cache.revision = match new_revision {
                    Some(revision) => Some(revision),
                    None => self.transport.info(token).await?,
                };
            }
        }
        state.cache.synced_at = now;
        state.persist().await;
        Ok(())
    }

    /// Записывает изменения с повтором на 409 (см. [`push_with_retry`]).
    async fn push(
        &self,
        token: &str,
        revision: u64,
        delta: &Delta,
    ) -> Result<(Option<u64>, bool), SyncError> {
        push_with_retry(&self.transport, token, revision, delta).await
    }
}

/// Записывает изменения; на устаревшую ревизию (409) перечитывает её и
/// повторяет ту же дельту, не больше [`MAX_PUSH_ATTEMPTS`] раз. Второе
/// значение — были ли конфликты.
pub(super) async fn push_with_retry<T: DataSyncTransport>(
    transport: &T,
    token: &str,
    mut revision: u64,
    delta: &Delta,
) -> Result<(Option<u64>, bool), SyncError> {
    let mut conflicted = false;
    for attempt in 1..=MAX_PUSH_ATTEMPTS {
        match transport.push(token, revision, delta).await {
            Ok(new_revision) => return Ok((new_revision, conflicted)),
            Err(SyncError::Conflict) => {
                conflicted = true;
                if attempt < MAX_PUSH_ATTEMPTS {
                    revision = transport.info(token).await?.ok_or(SyncError::NotFound)?;
                }
            }
            Err(other) => return Err(other),
        }
    }
    Err(SyncError::WriteFailed)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::super::client::Snapshot;
    use super::*;
    use crate::datasync::fixtures::{ID, OTHER_ID, device};

    const NOW: u64 = 1_800_000_000;
    const TOKEN: &str = "y0_super-secret-token";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Op {
        Info,
        Snapshot,
    }

    struct Db {
        revision: u64,
        records: BTreeMap<(String, String), Record>,
    }

    /// Поддельная база в памяти: записи, ревизия, журнал вызовов.
    #[derive(Default)]
    struct Mock {
        db: Mutex<Option<Db>>,
        errors: Mutex<VecDeque<(Op, SyncError)>>,
        /// Столько ближайших записей ответят 409 (и кто-то «пишет» в базу).
        conflicts: Mutex<usize>,
        log: Mutex<Vec<String>>,
        pushed: Mutex<Vec<Delta>>,
    }

    impl Mock {
        fn with_db() -> Self {
            let mock = Self::default();
            *mock.db.lock().unwrap() = Some(Db {
                revision: 5,
                records: BTreeMap::new(),
            });
            mock
        }

        fn put(&self, record: Record) {
            if let Some(db) = self.db.lock().unwrap().as_mut() {
                db.revision += 1;
                db.records
                    .insert((record.collection.clone(), record.id.clone()), record);
            }
        }

        fn put_device(&self, device: &DeviceStats) {
            self.put(file::device_record(device));
            for record in file::days_records(&device.info, &device.stats) {
                self.put(record);
            }
        }

        fn fail(&self, op: Op, error: SyncError) {
            self.errors.lock().unwrap().push_back((op, error));
        }

        fn calls(&self, name: &str) -> usize {
            self.log
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with(name))
                .count()
        }

        fn enter(&self, op: Op, line: &str, token: &str) -> Result<(), SyncError> {
            self.log.lock().unwrap().push(format!("{line} {token}"));
            let mut errors = self.errors.lock().unwrap();
            match errors.iter().position(|(kind, _)| *kind == op) {
                Some(at) => Err(errors.remove(at).map(|(_, err)| err).unwrap()),
                None => Ok(()),
            }
        }

        fn record(&self, collection: &str, id: &str) -> Option<Record> {
            self.db
                .lock()
                .unwrap()
                .as_ref()?
                .records
                .get(&(collection.to_owned(), id.to_owned()))
                .cloned()
        }
    }

    impl DataSyncTransport for Mock {
        async fn info(&self, token: &str) -> Result<Option<u64>, SyncError> {
            self.enter(Op::Info, "info", token)?;
            Ok(self.db.lock().unwrap().as_ref().map(|db| db.revision))
        }

        async fn create(&self, token: &str) -> Result<(), SyncError> {
            self.log.lock().unwrap().push(format!("create {token}"));
            let mut db = self.db.lock().unwrap();
            if db.is_none() {
                *db = Some(Db {
                    revision: 1,
                    records: BTreeMap::new(),
                });
            }
            Ok(())
        }

        async fn snapshot(&self, token: &str) -> Result<Snapshot, SyncError> {
            self.enter(Op::Snapshot, "snapshot", token)?;
            let db = self.db.lock().unwrap();
            let db = db.as_ref().ok_or(SyncError::NotFound)?;
            Ok(Snapshot {
                revision: Some(db.revision),
                records: db.records.values().cloned().collect(),
            })
        }

        async fn push(
            &self,
            token: &str,
            revision: u64,
            delta: &Delta,
        ) -> Result<Option<u64>, SyncError> {
            self.log.lock().unwrap().push(format!("push {token}"));
            let mut db = self.db.lock().unwrap();
            let db = db.as_mut().ok_or(SyncError::NotFound)?;
            let mut conflicts = self.conflicts.lock().unwrap();
            if *conflicts > 0 {
                *conflicts -= 1;
                db.revision += 1;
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
            db.revision += 1;
            self.pushed.lock().unwrap().push(delta.clone());
            Ok(Some(db.revision))
        }
    }

    fn env_for(mock: Mock) -> DataSyncEnv<Mock> {
        DataSyncEnv {
            transport: mock,
            device: DeviceInfo {
                id: ID.to_owned(),
                name: "Это устройство".to_owned(),
                platform: "windows".to_owned(),
            },
        }
    }

    fn local() -> ListenStats {
        let mut stats = ListenStats::default();
        stats.add((2026, 12, 4), 100);
        stats.streak.visit((2026, 12, 4));
        stats
    }

    fn laptop() -> DeviceStats {
        device(OTHER_ID, "Ноутбук", &[((2026, 12, 4), 300)])
    }

    async fn run(
        env: &DataSyncEnv<Mock>,
        state: &mut SyncState,
        stats: &ListenStats,
    ) -> SyncReport {
        env.sync_at(NOW, TOKEN, state, stats).await
    }

    fn pushed_ids(delta: &Delta) -> Vec<String> {
        delta
            .changes
            .iter()
            .map(|change| match change {
                Change::Set(record) => format!("set {}/{}", record.collection, record.id),
                Change::Delete { collection, id } => format!("delete {collection}/{id}"),
            })
            .collect()
    }

    #[tokio::test]
    async fn missing_base_is_created_and_everything_is_uploaded() {
        let env = env_for(Mock::default());
        let mut state = SyncState::default();
        let report = run(&env, &mut state, &local()).await;
        assert_eq!(report.error, None);
        assert_eq!(report.synced_at, Some(NOW));
        assert_eq!(env.transport.calls("create"), 1);
        assert_eq!(env.transport.calls("push"), 1);
        assert!(env.transport.record("devices", ID).is_some());
        assert!(
            env.transport
                .record("days", &format!("{ID}_2026"))
                .is_some()
        );
        // Токен ушёл в транспорт, а в отчёте его нет.
        assert!(!format!("{report:?}").contains("super-secret"));
    }

    #[tokio::test]
    async fn base_deleted_during_the_cycle_is_recreated_once() {
        let mock = Mock::with_db();
        mock.fail(Op::Snapshot, SyncError::NotFound);
        let env = env_for(mock);
        let report = run(&env, &mut SyncState::default(), &local()).await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("create"), 1);
        assert_eq!(env.transport.calls("push"), 1);
        // Второй раз подряд — уже ошибка, без цикла из повторов.
        let mock = Mock::with_db();
        mock.fail(Op::Snapshot, SyncError::NotFound);
        mock.fail(Op::Snapshot, SyncError::NotFound);
        let env = env_for(mock);
        let report = run(&env, &mut SyncState::default(), &local()).await;
        assert_eq!(report.error, Some(SyncError::UnexpectedStatus(404)));
        assert_eq!(env.transport.calls("create"), 1);
    }

    #[tokio::test]
    async fn same_revision_means_no_snapshot_and_no_upload() {
        let mock = Mock::with_db();
        mock.put_device(&laptop());
        let env = env_for(mock);
        let mut state = SyncState::default();
        let report = run(&env, &mut state, &local()).await;
        assert_eq!(report.error, None);
        assert_eq!(report.devices, vec![laptop()]);
        assert_eq!(env.transport.calls("snapshot"), 1);
        let again = run(&env, &mut state, &local()).await;
        assert_eq!(again.error, None);
        // Ревизия та же (мы знаем свою запись), своё не менялось: ни снимка, ни записи.
        assert_eq!(env.transport.calls("snapshot"), 1);
        assert_eq!(env.transport.calls("push"), 1);
        assert_eq!(again.devices, vec![laptop()]);
        // Другое устройство записало — ревизия изменилась, снимок качаем.
        let phone = device(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "Телефон",
            &[((2026, 12, 4), 5)],
        );
        env.transport.put_device(&phone);
        let third = run(&env, &mut state, &local()).await;
        assert_eq!(env.transport.calls("snapshot"), 2);
        assert_eq!(third.devices.len(), 2);
    }

    #[tokio::test]
    async fn only_changed_own_records_are_uploaded() {
        let env = env_for(Mock::with_db());
        let mut stats = local();
        stats.add((2025, 12, 31), 50);
        let mut state = SyncState::default();
        run(&env, &mut state, &stats).await;
        // Первая выгрузка — всё: devices и оба года.
        let first = env.transport.pushed.lock().unwrap().clone();
        assert_eq!(
            pushed_ids(first.first().unwrap()),
            vec![
                format!("set devices/{ID}"),
                format!("set days/{ID}_2025"),
                format!("set days/{ID}_2026")
            ]
        );
        // Изменился только 2026 год: devices и он, 2025 не трогаем.
        stats.add((2026, 12, 4), 5);
        run(&env, &mut state, &stats).await;
        let second = env.transport.pushed.lock().unwrap().clone();
        assert_eq!(
            pushed_ids(second.get(1).unwrap()),
            vec![format!("set devices/{ID}"), format!("set days/{ID}_2026")]
        );
        // Ничего не менялось — ничего не пишем.
        run(&env, &mut state, &stats).await;
        assert_eq!(env.transport.calls("push"), 2);
        // Изменилась только серия — одна запись devices.
        stats.streak.best += 1;
        run(&env, &mut state, &stats).await;
        let last = env.transport.pushed.lock().unwrap().clone();
        assert_eq!(
            pushed_ids(last.get(2).unwrap()),
            vec![format!("set devices/{ID}")]
        );
    }

    #[tokio::test]
    async fn empty_local_data_is_not_uploaded() {
        let env = env_for(Mock::with_db());
        let report = run(&env, &mut SyncState::default(), &ListenStats::default()).await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("push"), 0);
    }

    #[tokio::test]
    async fn conflicts_are_retried_with_the_new_revision() {
        let env = env_for(Mock::with_db());
        *env.transport.conflicts.lock().unwrap() = 2;
        let mut state = SyncState::default();
        let report = run(&env, &mut state, &local()).await;
        assert_eq!(report.error, None);
        assert_eq!(env.transport.calls("push"), 3);
        // Дельта одна и та же при каждой попытке.
        assert_eq!(env.transport.pushed.lock().unwrap().len(), 1);
        // После конфликта чужие данные перечитаны.
        assert_eq!(env.transport.calls("snapshot"), 2);
        assert!(env.transport.record("devices", ID).is_some());
    }

    #[tokio::test]
    async fn three_conflicts_in_a_row_fail_quietly() {
        let env = env_for(Mock::with_db());
        *env.transport.conflicts.lock().unwrap() = 3;
        let mut state = SyncState::default();
        let report = run(&env, &mut state, &local()).await;
        assert_eq!(report.error, Some(SyncError::WriteFailed));
        assert_eq!(env.transport.calls("push"), 3);
        // Не записалось — отпечатков нет, следующий цикл запишет снова.
        let again = run(&env, &mut state, &local()).await;
        assert_eq!(again.error, None);
        assert_eq!(env.transport.calls("push"), 4);
    }

    #[tokio::test]
    async fn own_days_in_the_base_restore_local_stats() {
        let mock = Mock::with_db();
        // В базе — больший день и более свежая серия, чем в локальном файле.
        let mut remote = device(
            ID,
            "Это устройство",
            &[((2026, 12, 4), 900), ((2026, 12, 3), 40)],
        );
        remote.stats.streak.count = 2;
        remote.stats.streak.best = 9;
        remote.stats.streak.last = Some((2026, 12, 4));
        mock.put_device(&remote);
        let env = env_for(mock);
        let mut state = SyncState::default();
        let report = run(&env, &mut state, &local()).await;
        assert_eq!(report.error, None);
        let restored = report.restored.unwrap();
        assert_eq!(restored.days.get(&(2026, 12, 4)), Some(&900));
        assert_eq!(restored.days.get(&(2026, 12, 3)), Some(&40));
        assert_eq!(restored.streak.best, 9);
        assert_eq!(restored.streak.count, 2);
        // Выгрузка идёт с восстановленными значениями: база не откатывается.
        let record = env.transport.record("days", &format!("{ID}_2026")).unwrap();
        let text = record.text("days").unwrap();
        assert!(text.contains(r#""12-04":900"#), "{text}");
        // Окно уже взяло значения: второй цикл ничего не восстанавливает.
        let mut state = SyncState::default();
        let again = run(&env, &mut state, &restored).await;
        assert_eq!(again.restored, None);
    }

    #[tokio::test]
    async fn empty_local_file_does_not_wipe_the_backup() {
        let mock = Mock::with_db();
        mock.put_device(&device(ID, "Это устройство", &[((2026, 12, 4), 900)]));
        let env = env_for(mock);
        // Кэш помнит ту же ревизию (файл статистики потерялся, кэш остался),
        // но в этом запуске снимок ещё не проверяли.
        let mut state = SyncState::default();
        state.cache.revision = env
            .transport
            .db
            .lock()
            .unwrap()
            .as_ref()
            .map(|db| db.revision);
        let report = run(&env, &mut state, &ListenStats::default()).await;
        assert_eq!(report.error, None);
        assert_eq!(
            report
                .restored
                .map(|stats| stats.days.get(&(2026, 12, 4)).copied()),
            Some(Some(900))
        );
        assert_eq!(env.transport.calls("snapshot"), 1);
    }

    #[tokio::test]
    async fn reset_deletes_own_days_and_is_not_restored() {
        let mock = Mock::with_db();
        mock.put_device(&device(
            ID,
            "Это устройство",
            &[((2025, 12, 31), 50), ((2026, 12, 4), 900)],
        ));
        let env = env_for(mock);
        let mut state = SyncState::default();
        // Сброс: дней нет, серия остаётся.
        let mut after_reset = ListenStats::default();
        after_reset.streak.visit((2026, 12, 4));
        state.mark_reset();
        assert!(state.reset_pending());
        let report = run(&env, &mut state, &after_reset).await;
        assert_eq!(report.error, None);
        assert_eq!(report.restored, None);
        let delta = env
            .transport
            .pushed
            .lock()
            .unwrap()
            .first()
            .cloned()
            .unwrap();
        assert_eq!(
            pushed_ids(&delta),
            vec![
                format!("delete days/{ID}_2025"),
                format!("delete days/{ID}_2026"),
                format!("set devices/{ID}")
            ]
        );
        assert!(
            env.transport
                .record("days", &format!("{ID}_2026"))
                .is_none()
        );
        assert!(!state.reset_pending(), "флаг снят после удачной выгрузки");
        // Дальше всё как обычно: новые секунды уходят обычной записью.
        let mut next = after_reset.clone();
        next.add((2026, 12, 5), 7);
        let again = run(&env, &mut state, &next).await;
        assert_eq!(again.restored, None);
        assert!(
            env.transport
                .record("days", &format!("{ID}_2026"))
                .is_some()
        );
    }

    #[tokio::test]
    async fn failed_reset_upload_keeps_the_flag() {
        let mock = Mock::with_db();
        *mock.conflicts.lock().unwrap() = 3;
        let env = env_for(mock);
        let mut state = SyncState::default();
        state.mark_reset();
        let report = run(&env, &mut state, &ListenStats::default()).await;
        assert_eq!(report.error, Some(SyncError::WriteFailed));
        assert!(state.reset_pending());
    }

    #[tokio::test]
    async fn at_most_fifty_devices_are_kept() {
        let mock = Mock::with_db();
        for n in 1..=60_u32 {
            let id = format!("{n:032x}");
            mock.put_device(&device(&id, "Н", &[((2026, 12, 4), 1)]));
        }
        let env = env_for(mock);
        let report = run(&env, &mut SyncState::default(), &local()).await;
        assert_eq!(report.devices.len(), 50);
    }

    #[tokio::test]
    async fn broken_foreign_records_are_skipped() {
        let mock = Mock::with_db();
        mock.put_device(&laptop());
        let mut broken = file::device_record(&device(
            "cccccccccccccccccccccccccccccccc",
            "Сломанный",
            &[],
        ));
        broken.fields.retain(|(name, _)| name != "streak");
        mock.put(broken);
        let env = env_for(mock);
        let report = run(&env, &mut SyncState::default(), &local()).await;
        assert_eq!(report.error, None);
        assert_eq!(report.devices, vec![laptop()]);
    }

    #[tokio::test]
    async fn errors_keep_the_cache_and_do_not_touch_local_data() {
        let mock = Mock::with_db();
        mock.put_device(&laptop());
        let env = env_for(mock);
        let mut state = SyncState::default();
        run(&env, &mut state, &local()).await;
        env.transport.fail(Op::Info, SyncError::Denied);
        let mine = local();
        let report = env.sync_at(NOW + 900, TOKEN, &mut state, &mine).await;
        assert_eq!(report.error, Some(SyncError::Denied));
        assert!(report.error.as_ref().is_some_and(SyncError::is_denied));
        // Кэш и время прошлой удачной синхронизации не тронуты.
        assert_eq!(report.devices, vec![laptop()]);
        assert_eq!(report.synced_at, Some(NOW));
        assert_eq!(report.restored, None);
        assert_eq!(mine, local());
    }

    #[tokio::test]
    async fn state_is_persisted_between_runs() {
        let dir = std::env::temp_dir().join(format!(
            "plastinka-datasync-sync-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let path = dir.join("listen_devices.json");
        let mock = Mock::with_db();
        mock.put_device(&laptop());
        let env = env_for(mock);
        let mut state = SyncState::with_path(Some(path.clone()));
        run(&env, &mut state, &local()).await;
        // Перезапуск видит устройства без сети.
        let restarted = SyncState::with_path(Some(path.clone()));
        assert_eq!(restarted.devices(), vec![laptop()]);
        assert_eq!(restarted.synced_at(), Some(NOW));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn combining_does_not_touch_local_stats() {
        let mut state = SyncState::default();
        state.cache.devices.insert(OTHER_ID.to_owned(), laptop());
        let mine = local();
        let before = mine.clone();
        let all = state.combined(&mine, ID);
        assert_eq!(mine, before);
        assert_eq!(all.days.get(&(2026, 12, 4)), Some(&400));
    }
}
