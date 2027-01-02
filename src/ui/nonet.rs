//! Режим «без сети»: когда в него входить и выходить и чем кончается запуск
//! без сети. Только чистая логика; сеть и окно — в `ui` и `ui::library`.

use super::{Failure, FailureKind};
use crate::api::{AccountStatus, OfflinePermit, PassRecord};

/// Что показала проверка `account/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Plus,
    /// Плюса нет, регион или сведений не прислали.
    NoPlus,
    Unauthorized,
    /// Соединение, DNS, таймаут.
    NoNetwork,
    /// Сервер ответил ошибкой (в том числе 5xx) или непонятно.
    Other,
}

pub(super) fn answer(result: &Result<AccountStatus, Failure>) -> Answer {
    match result {
        Ok(status) if status.playback_permit().is_some() => Answer::Plus,
        Ok(_) => Answer::NoPlus,
        Err(failure) if failure.kind == FailureKind::Unauthorized => Answer::Unauthorized,
        Err(failure) if failure.kind == FailureKind::Offline => Answer::NoNetwork,
        Err(_) => Answer::Other,
    }
}

/// Что делать окну после проверки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Nothing,
    /// Включить режим «без сети».
    Enter,
    /// Остаться в нём и проверить позже.
    Stay,
    /// Сеть и Плюс на месте: выйти из режима.
    Leave,
    Paywall,
    Login,
    /// 30 дней прошли: остановить и показать экран «нет сети».
    Expired,
}

/// `mode` — режим включён; `copies` — есть хоть одна копия; `pass` — запись о
/// проверке ещё годится.
pub(super) fn step(mode: bool, answer: Answer, copies: bool, pass: bool) -> Step {
    match answer {
        Answer::Unauthorized => Step::Login,
        Answer::NoPlus => Step::Paywall,
        Answer::Plus if mode => Step::Leave,
        Answer::NoNetwork | Answer::Other if mode => {
            if pass {
                Step::Stay
            } else {
                Step::Expired
            }
        }
        Answer::NoNetwork if copies && pass => Step::Enter,
        _ => Step::Nothing,
    }
}

/// Что есть на диске и в хранилище паролей на случай запуска без сети.
#[derive(Debug, Clone, Default)]
pub struct StartData {
    pub record: Option<PassRecord>,
    /// Есть хоть одна копия аккаунта из записи.
    pub copies: bool,
}

#[derive(Debug)]
pub(super) enum Start {
    /// Открыть главное окно: только копии.
    Open(OfflinePermit, PassRecord),
    /// Копии есть, но проверка Плюса давно: экран «нет сети» с пояснением.
    Expired,
    No,
}

pub(super) fn start(data: StartData, now: u64) -> Start {
    match data.record {
        Some(record) if data.copies => match record.permit(now) {
            Some(permit) => Start::Open(permit, record),
            None => Start::Expired,
        },
        _ => Start::No,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_700_000_000;

    fn data(copies: bool) -> StartData {
        StartData {
            record: Some(PassRecord::new(42, "Имя".to_owned(), T)),
            copies,
        }
    }

    #[test]
    fn answers_are_told_apart() {
        let failure = |kind| {
            Err(Failure {
                kind,
                text: String::new(),
            })
        };
        assert_eq!(answer(&Ok(crate::api::sample_plus_status())), Answer::Plus);
        assert_eq!(
            answer(&Ok(crate::api::sample_no_plus_status())),
            Answer::NoPlus
        );
        assert_eq!(answer(&failure(FailureKind::Offline)), Answer::NoNetwork);
        assert_eq!(
            answer(&failure(FailureKind::Unauthorized)),
            Answer::Unauthorized
        );
        assert_eq!(answer(&failure(FailureKind::Other)), Answer::Other);
    }

    #[test]
    fn mode_is_entered_only_by_network_error_with_copies_and_pass() {
        assert_eq!(step(false, Answer::NoNetwork, true, true), Step::Enter);
        assert_eq!(step(false, Answer::NoNetwork, false, true), Step::Nothing);
        assert_eq!(step(false, Answer::NoNetwork, true, false), Step::Nothing);
        assert_eq!(step(false, Answer::Other, true, true), Step::Nothing);
        assert_eq!(step(false, Answer::Plus, true, true), Step::Nothing);
    }

    #[test]
    fn mode_is_left_or_ended() {
        assert_eq!(step(true, Answer::Plus, true, false), Step::Leave);
        assert_eq!(step(true, Answer::NoNetwork, true, true), Step::Stay);
        assert_eq!(step(true, Answer::Other, true, true), Step::Stay);
        assert_eq!(step(true, Answer::NoNetwork, true, false), Step::Expired);
        for mode in [false, true] {
            assert_eq!(step(mode, Answer::NoPlus, true, true), Step::Paywall);
            assert_eq!(step(mode, Answer::Unauthorized, true, true), Step::Login);
        }
    }

    #[test]
    fn start_without_network_needs_record_copies_and_term() {
        assert!(matches!(start(data(true), T), Start::Open(..)));
        assert!(matches!(start(data(false), T), Start::No));
        assert!(matches!(start(StartData::default(), T), Start::No));
        assert!(matches!(
            start(data(true), T + 31 * 24 * 60 * 60),
            Start::Expired
        ));
    }
}
