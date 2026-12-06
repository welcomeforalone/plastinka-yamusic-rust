//! Ошибки синхронизации через Yandex DataSync. Тексты — для пользователя
//! (показываются только в строке настроек); токена и адресов запросов в них
//! нет.

use std::time::Duration;

use crate::net::NetError;

/// Через сколько повторять после «временно недоступен».
const RETRY_LATER: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// 401 и 403: токен Музыки не годится для DataSync. На вход не ведём:
    /// Музыка с таким токеном может работать.
    #[error("Яндекс не дал доступ к синхронизации")]
    Denied,
    #[error("DataSync временно недоступен, повторим позже")]
    RateLimited,
    #[error("Данных слишком много для синхронизации")]
    TooLarge,
    /// Три раза подряд устаревшая ревизия.
    #[error("Не удалось записать, повторим позже")]
    WriteFailed,
    /// Сеть, TLS, таймаут, 5xx.
    #[error("Не удалось связаться с Яндексом, повторим позже")]
    Unavailable,
    #[error("Синхронизация вернула неожиданный ответ (код {0})")]
    UnexpectedStatus(u16),
    #[error("Яндекс прислал непонятный ответ")]
    InvalidResponse,
    /// Внутреннее: 404. Базы нет — её создают и повторяют один раз.
    #[error("Базы синхронизации нет")]
    NotFound,
    /// Внутреннее: 409, ревизия устарела.
    #[error("Ревизия базы устарела")]
    Conflict,
}

impl SyncError {
    /// Ошибка по коду ответа DataSync.
    pub(super) fn from_status(status: u16) -> Self {
        match status {
            401 | 403 => Self::Denied,
            404 => Self::NotFound,
            409 => Self::Conflict,
            413 => Self::TooLarge,
            423 | 429 => Self::RateLimited,
            500..=599 => Self::Unavailable,
            other => Self::UnexpectedStatus(other),
        }
    }

    /// Доступа нет: таймер не повторяет до следующего запуска, кнопка — да.
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Denied)
    }

    /// Не раньше чем через сколько пробовать снова (`None` — по расписанию).
    pub fn retry_after(&self) -> Option<Duration> {
        matches!(self, Self::RateLimited).then_some(RETRY_LATER)
    }
}

impl From<NetError> for SyncError {
    fn from(_: NetError) -> Self {
        Self::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_table() {
        assert_eq!(SyncError::from_status(401), SyncError::Denied);
        assert_eq!(SyncError::from_status(403), SyncError::Denied);
        assert_eq!(SyncError::from_status(404), SyncError::NotFound);
        assert_eq!(SyncError::from_status(409), SyncError::Conflict);
        assert_eq!(SyncError::from_status(413), SyncError::TooLarge);
        assert_eq!(SyncError::from_status(423), SyncError::RateLimited);
        assert_eq!(SyncError::from_status(429), SyncError::RateLimited);
        assert_eq!(SyncError::from_status(503), SyncError::Unavailable);
        assert_eq!(
            SyncError::from_status(418),
            SyncError::UnexpectedStatus(418)
        );
    }

    #[test]
    fn retry_hints() {
        assert_eq!(
            SyncError::RateLimited.retry_after(),
            Some(Duration::from_secs(900))
        );
        assert_eq!(SyncError::Unavailable.retry_after(), None);
        assert!(SyncError::Denied.is_denied());
        assert!(!SyncError::TooLarge.is_denied());
    }
}
