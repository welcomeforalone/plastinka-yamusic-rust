//! Пропуск «только копии»: запись о последней успешной проверке Плюса и то,
//! что по ней разрешено без сети (правило 2, исключение для офлайна).

use serde::{Deserialize, Serialize};

/// Сколько без сети играют копии после проверки.
const VALID_SECS: u64 = 30 * 24 * 60 * 60;
/// Допуск на поправку часов.
const CLOCK_SLACK_SECS: u64 = 5 * 60;
/// Как часто переписывать самое позднее виденное время.
const SEEN_STEP_SECS: u64 = 60 * 60;

/// Последняя успешная проверка Плюса. Лежит в системном хранилище паролей
/// рядом с токеном; токена здесь нет.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassRecord {
    pub uid: u64,
    pub name: String,
    /// Когда проверка прошла, секунды Unix.
    pub checked: u64,
    /// Самое позднее время, которое видела программа: часы нельзя перевести
    /// назад.
    pub seen: u64,
}

impl PassRecord {
    pub fn new(uid: u64, name: String, now: u64) -> Self {
        Self {
            uid,
            name,
            checked: now,
            seen: now,
        }
    }

    pub fn encode(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    /// Битая запись — `None`: без пропуска.
    pub fn decode(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    /// Можно ли играть копии без сети: прошло не больше 30 дней и часы не
    /// переведены назад. `account` — чей аккаунт открыт, если известно. Любая
    /// неясность — отказ.
    pub fn allows(&self, now: u64, account: Option<u64>) -> bool {
        if self.uid == 0 || self.checked == 0 || account.is_some_and(|uid| uid != self.uid) {
            return false;
        }
        let latest = self.checked.max(self.seen);
        now >= latest.saturating_sub(CLOCK_SLACK_SECS)
            && now.saturating_sub(self.checked) <= VALID_SECS
    }

    /// Пропуск по годной записи.
    pub fn permit(&self, now: u64) -> Option<OfflinePermit> {
        self.allows(now, None)
            .then_some(OfflinePermit { uid: self.uid })
    }

    /// Запоминает виденное время, но не чаще раза в час. `true` — запись
    /// изменилась и её пора сохранить.
    pub fn touch(&mut self, now: u64) -> bool {
        let due = now >= self.seen.saturating_add(SEEN_STEP_SECS);
        if due {
            self.seen = now;
        }
        due
    }
}

/// Пропуск «только копии». Создаётся только из годной [`PassRecord`];
/// [`super::PlaybackPermit`] из него получить нельзя, поэтому поток плеер с
/// ним не запрашивает.
#[derive(Debug)]
pub struct OfflinePermit {
    uid: u64,
}

impl OfflinePermit {
    pub fn uid(&self) -> u64 {
        self.uid
    }
}

/// Запись для отладочной проверки без сети: `PLASTINKA_TEST_PASS_DAYS` —
/// сколько дней назад «проверяли» Плюс. Только с фальшивым токеном; аккаунт —
/// как в поддельном ответе `plus`.
pub fn test_record(now: u64) -> Option<PassRecord> {
    #[cfg(debug_assertions)]
    {
        use crate::storage::token::env_hook;
        env_hook("PLASTINKA_TEST_TOKEN")?;
        let days: u64 = env_hook("PLASTINKA_TEST_PASS_DAYS")?.trim().parse().ok()?;
        let checked = now.saturating_sub(days.saturating_mul(24 * 60 * 60));
        Some(PassRecord::new(42, "Проверка".to_owned(), checked))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = now;
        None
    }
}

/// Сейчас, секунды Unix. Часы раньше 1970 года — ноль: запись не годится.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;
    const T: u64 = 1_700_000_000;

    fn record() -> PassRecord {
        PassRecord::new(42, "Имя".to_owned(), T)
    }

    #[test]
    fn valid_for_thirty_days() {
        assert!(record().allows(T, None));
        assert!(record().allows(T + 30 * DAY, Some(42)));
        assert!(!record().allows(T + 30 * DAY + 1, None));
        assert!(record().permit(T).is_some_and(|permit| permit.uid() == 42));
        assert!(record().permit(T + 31 * DAY).is_none());
    }

    #[test]
    fn clock_moved_back_is_refused() {
        let mut seen = record();
        seen.seen = T + 10 * DAY;
        assert!(seen.allows(T + 10 * DAY - 300, None));
        assert!(!seen.allows(T + 10 * DAY - 301, None));
        assert!(!record().allows(T - DAY, None));
    }

    #[test]
    fn foreign_account_zero_fields_and_broken_record_are_refused() {
        assert!(!record().allows(T, Some(7)));
        for bad in [
            PassRecord { uid: 0, ..record() },
            PassRecord {
                checked: 0,
                seen: 0,
                ..record()
            },
        ] {
            assert!(!bad.allows(T, None));
        }
        assert_eq!(PassRecord::decode("не json"), None);
        assert_eq!(PassRecord::decode(r#"{"uid":1}"#), None);
        let text = record().encode().unwrap();
        assert_eq!(PassRecord::decode(&text), Some(record()));
    }

    #[test]
    fn seen_time_is_written_at_most_hourly() {
        let mut seen = record();
        assert!(!seen.touch(T + 3599));
        assert!(seen.touch(T + 3600));
        assert!(!seen.touch(T + 3601));
    }
}
