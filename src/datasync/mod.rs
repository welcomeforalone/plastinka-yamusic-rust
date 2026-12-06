//! Общая статистика устройств через Yandex DataSync (спека
//! `docs/api/datasync.md`). Своего сервера и отдельного входа нет: данные
//! лежат в базе приложения в аккаунте Яндекса, доступ — тем же токеном
//! Музыки, который окно уже держит. Каждое устройство пишет свои записи
//! (секунды по дням и серию) и читает записи остальных. Только метаданные:
//! правило 1 не затрагивается. Токен уходит лишь в заголовке на
//! `cloud-api.yandex.net` (правило 5). Интерфейса здесь нет: окно зовёт
//! [`DataSync`].
//!
//! Что звать окну:
//! - при запуске: [`DataSync::open`] и [`SyncState::load`], затем
//!   [`DataSyncEnv::sync`];
//! - по таймеру (раз в 15 минут), при открытии «Статистики» и по кнопке —
//!   [`DataSyncEnv::sync`];
//! - после явного сброса статистики — [`SyncState::mark_reset`];
//! - для экрана «Статистика» — [`SyncState::combined`] и
//!   [`SyncState::devices`].

mod cache;
mod client;
mod error;
mod file;
#[cfg(test)]
mod fixtures;
mod history;
#[cfg(debug_assertions)]
mod hook;
mod merge;
mod sync;

pub use client::{DataSyncTransport, RealDataSync};
pub use error::SyncError;
pub use file::{DeviceInfo, DeviceStats};
#[cfg(any(test, debug_assertions))]
pub use history::check::{cache_path as history_cache_path, run as history_check};
pub use history::trace as history_trace;
pub use history::{
    HistoryReport, HistoryState, HistorySync, RealHistorySync, RemoteDevice, SharedPlay,
};
pub use merge::combine;
pub use sync::{DataSyncEnv, SyncReport, SyncState};

use crate::net;
use crate::storage::config::Config;
use crate::sync::store::default_device_name;

/// Данные этого устройства для записей в базе: идентификатор и имя те же,
/// что у «Слушать вместе». Второе значение — `true`, если идентификатор только
/// что создан и настройки нужно сохранить.
pub fn own_device(config: &mut Config) -> (DeviceInfo, bool) {
    let (id, created) = config.sync.ensure_device_id();
    let name = config
        .sync
        .device_name
        .as_deref()
        .and_then(crate::api::clean)
        .map(|name| name.chars().take(64).collect())
        .unwrap_or_else(default_device_name);
    let info = DeviceInfo {
        id,
        name,
        platform: std::env::consts::OS.to_owned(),
    };
    (info, created)
}

/// Настоящий DataSync или (в отладочной сборке) поддельная база из хука.
pub enum AnyTransport {
    Real(RealDataSync),
    #[cfg(debug_assertions)]
    Fake(hook::FakeDataSync),
}

impl DataSyncTransport for AnyTransport {
    async fn info(&self, token: &str) -> Result<Option<u64>, SyncError> {
        match self {
            Self::Real(remote) => remote.info(token).await,
            #[cfg(debug_assertions)]
            Self::Fake(fake) => fake.info(token).await,
        }
    }

    async fn create(&self, token: &str) -> Result<(), SyncError> {
        match self {
            Self::Real(remote) => remote.create(token).await,
            #[cfg(debug_assertions)]
            Self::Fake(fake) => fake.create(token).await,
        }
    }

    async fn snapshot(&self, token: &str) -> Result<client::Snapshot, SyncError> {
        match self {
            Self::Real(remote) => remote.snapshot(token).await,
            #[cfg(debug_assertions)]
            Self::Fake(fake) => fake.snapshot(token).await,
        }
    }

    async fn push(
        &self,
        token: &str,
        revision: u64,
        delta: &client::Delta,
    ) -> Result<Option<u64>, SyncError> {
        match self {
            Self::Real(remote) => remote.push(token, revision, delta).await,
            #[cfg(debug_assertions)]
            Self::Fake(fake) => fake.push(token, revision, delta).await,
        }
    }
}

/// Синхронизация с настоящей сетью (или хуком).
pub type DataSync = DataSyncEnv<AnyTransport>;

impl DataSync {
    /// Готовит синхронизацию для этого устройства.
    pub fn open(device: DeviceInfo) -> Result<Self, SyncError> {
        #[cfg(debug_assertions)]
        if let Some(mode) = hook::mode() {
            return Ok(Self {
                transport: AnyTransport::Fake(hook::FakeDataSync::new(mode, &device)),
                device,
            });
        }
        let http = net::http_client()?;
        Ok(Self {
            transport: AnyTransport::Real(RealDataSync::new(http)),
            device,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_device_uses_sync_id_and_name() {
        let mut config = Config::default();
        config.sync.device_name = Some("Рабочий ПК".to_owned());
        let (info, created) = own_device(&mut config);
        assert!(created);
        assert!(crate::sync::proto::is_device_id(&info.id));
        assert_eq!(info.name, "Рабочий ПК");
        assert_eq!(info.platform, std::env::consts::OS);
        let (again, created) = own_device(&mut config);
        assert!(!created);
        assert_eq!(again.id, info.id);
    }
}
