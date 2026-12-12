//! Звуковое устройство вывода: открывается в своём долгоживущем потоке,
//! переживает смену и пропажу (наушники, колонки) без участия пользователя.
//!
//! Открытие на Windows может ждать без срока, поэтому поток управления его
//! не ждёт: просит открыть и получает ответ сообщением. Поток устройства один
//! на всё время работы плеера: на Windows COM-объекты живут вместе с потоком,
//! поэтому на каждую попытку новый поток не создаётся. Если поток не ответил
//! за [`WATCHDOG`], его бросают и заводят новый, а запоздалый ответ с чужим
//! номером попытки игнорируют (пришедшее устройство просто удаляется).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use rodio::mixer::Mixer;
use rodio::{CpalError, CpalErrorKind, DeviceSinkBuilder, MixerDeviceSink};

/// Не чаще одной попытки открыть устройство в это время: после быстрой
/// повторной потери цикл не бешеный.
const MIN_GAP: Duration = Duration::from_secs(1);
/// Редкие попытки, когда устройства нет давно.
const SLOW_GAP: Duration = Duration::from_secs(3);
/// Сколько неудач подряд пробуем раз в секунду, потом реже.
const FAST_FAILURES: u32 = 10;
/// Поток устройства не отвечает так долго — бросаем его.
const WATCHDOG: Duration = Duration::from_secs(15);

/// Задержка перед следующей попыткой после `failures` неудач подряд: первая
/// попытка сразу, затем раз в секунду, после десяти неудач раз в три секунды.
pub fn retry_delay(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        1..FAST_FAILURES => MIN_GAP,
        _ => SLOW_GAP,
    }
}

/// Ошибка вывода, после которой поток звука надо открыть заново. Потерей
/// считаем всё, кроме безвредного: `Xrun` (глитч, поток жив), `RealtimeDenied`
/// (звук идёт, просто без приоритета) и `DeviceChanged` (cpal сам переключил
/// поток). На Linux `DeviceBusy` (EAGAIN) тоже безвреден: цикл ALSA повторяет
/// запрос сам. На Windows после любой ошибки поток cpal завершается.
pub fn is_loss(kind: CpalErrorKind) -> bool {
    match kind {
        CpalErrorKind::Xrun | CpalErrorKind::RealtimeDenied | CpalErrorKind::DeviceChanged => false,
        CpalErrorKind::DeviceBusy => cfg!(windows),
        _ => true,
    }
}

/// Открытое устройство вместе с флагом потери: у каждого свой, поэтому
/// запоздалая ошибка старого устройства новое не портит.
pub struct Device {
    sink: MixerDeviceSink,
    lost: Arc<AtomicBool>,
}

/// Ответ потока устройства. `device: None` — открыть не удалось.
pub struct Ready {
    pub attempt: u64,
    pub device: Option<Device>,
}

type Notify = Arc<dyn Fn(Ready) + Send + Sync>;

enum Request {
    /// Открыть устройство по умолчанию; ответ придёт с этим номером.
    Open(u64),
    /// Удалить устройство. Запросы идут по очереди, так что старое
    /// устройство всегда удаляется до открытия нового.
    Release(Device),
}

/// Состояние устройства для потока управления. Всё неблокирующее.
pub struct Devices {
    requests: mpsc::Sender<Request>,
    notify: Notify,
    current: Option<Device>,
    /// Номер последней попытки открыть.
    attempt: u64,
    /// Когда начата попытка, на которую ещё нет ответа.
    pending: Option<Instant>,
    /// Неудачи подряд с последнего успешного открытия.
    failures: u32,
    /// Раньше этого момента новую попытку не начинаем.
    next_try: Instant,
}

impl Devices {
    /// Запускает поток устройства. `notify` зовётся из него с ответом.
    pub fn new(
        notify: impl Fn(Ready) + Send + Sync + 'static,
        now: Instant,
    ) -> Result<Self, std::io::Error> {
        let notify: Notify = Arc::new(notify);
        let requests = spawn_thread(notify.clone())?;
        Ok(Self {
            requests,
            notify,
            current: None,
            attempt: 0,
            pending: None,
            failures: 0,
            next_try: now,
        })
    }

    /// Микшер живого устройства.
    pub fn mixer(&self) -> Option<Mixer> {
        self.current
            .as_ref()
            .filter(|device| !device.lost.load(Ordering::SeqCst))
            .map(|device| device.sink.mixer().clone())
    }

    /// Раз в тик и после каждого события. `wanted` — есть сеанс, которому
    /// нужен звук. Возвращает `true`, если открытое устройство только что
    /// потеряно: сеанс надо отключить от него.
    pub fn update(&mut self, wanted: bool, now: Instant) -> bool {
        let mut lost = false;
        if self
            .current
            .as_ref()
            .is_some_and(|device| device.lost.load(Ordering::SeqCst))
        {
            if let Some(device) = self.current.take() {
                self.send(Request::Release(device));
            }
            self.failures = 0;
            lost = true;
        }
        if let Some(started) = self.pending
            && hung(started, now)
        {
            // Поток завис в системном вызове: новый поток, номер попытки
            // сменится, и поздний ответ старого будет проигнорирован.
            if let Ok(requests) = spawn_thread(self.notify.clone()) {
                self.requests = requests;
            }
            self.fail(started);
        }
        if wanted && self.current.is_none() && self.pending.is_none() && now >= self.next_try {
            self.attempt = self.attempt.wrapping_add(1);
            self.pending = Some(now);
            self.next_try = now + MIN_GAP;
            if !self.send(Request::Open(self.attempt)) {
                self.fail(now);
            }
        }
        lost
    }

    /// Ответ потока устройства. Возвращает микшер, если устройство принято.
    pub fn on_ready(&mut self, ready: Ready) -> Option<Mixer> {
        let started = self.pending.filter(|_| ready.attempt == self.attempt);
        let Some(started) = started else {
            // Запоздалый ответ: устройство не нужно.
            if let Some(device) = ready.device {
                self.send(Request::Release(device));
            }
            return None;
        };
        self.pending = None;
        match ready.device {
            Some(device) => {
                self.failures = 0;
                let mixer = device.sink.mixer().clone();
                self.current = Some(device);
                Some(mixer)
            }
            None => {
                self.fail(started);
                None
            }
        }
    }

    /// Неудачная попытка, начатая в `started`.
    fn fail(&mut self, started: Instant) {
        self.pending = None;
        self.failures = self.failures.saturating_add(1);
        self.next_try = started + retry_delay(self.failures).max(MIN_GAP);
    }

    /// Отправляет запрос потоку устройства; умершему потоку заводит замену.
    /// `false` — отправить не удалось.
    fn send(&mut self, request: Request) -> bool {
        let Err(mpsc::SendError(request)) = self.requests.send(request) else {
            return true;
        };
        match spawn_thread(self.notify.clone()) {
            Ok(requests) => {
                self.requests = requests;
                self.requests.send(request).is_ok()
            }
            Err(_) => false,
        }
    }
}

/// Поток устройства не ответил слишком долго.
fn hung(started: Instant, now: Instant) -> bool {
    now.saturating_duration_since(started) >= WATCHDOG
}

fn spawn_thread(notify: Notify) -> Result<mpsc::Sender<Request>, std::io::Error> {
    let (requests, inbox) = mpsc::channel();
    std::thread::Builder::new()
        .name("plastinka-device".to_owned())
        .spawn(move || {
            while let Ok(request) = inbox.recv() {
                match request {
                    Request::Release(device) => drop(device),
                    Request::Open(attempt) => notify(Ready {
                        attempt,
                        device: open(),
                    }),
                }
            }
        })?;
    Ok(requests)
}

/// Открывает устройство по умолчанию. Причину неудачи не сообщаем: окну она
/// не нужна, попытки повторяются сами.
fn open() -> Option<Device> {
    let lost = Arc::new(AtomicBool::new(false));
    let flag = lost.clone();
    let mut sink = DeviceSinkBuilder::from_default_device()
        .and_then(|builder| {
            builder
                .with_error_callback(move |err: CpalError| {
                    if is_loss(err.kind()) {
                        flag.store(true, Ordering::SeqCst);
                    }
                })
                .open_sink_or_fallback()
        })
        .ok()?;
    sink.log_on_drop(false);
    Some(Device { sink, lost })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_immediately_then_every_second_then_slower() {
        assert_eq!(retry_delay(0), Duration::ZERO);
        for failures in 1..FAST_FAILURES {
            assert_eq!(retry_delay(failures), Duration::from_secs(1), "{failures}");
        }
        assert_eq!(retry_delay(FAST_FAILURES), Duration::from_secs(3));
        assert_eq!(retry_delay(1000), Duration::from_secs(3));
    }

    #[test]
    fn only_harmless_errors_keep_the_stream() {
        for harmless in [
            CpalErrorKind::Xrun,
            CpalErrorKind::RealtimeDenied,
            CpalErrorKind::DeviceChanged,
        ] {
            assert!(!is_loss(harmless), "{harmless:?}");
        }
        for loss in [
            CpalErrorKind::DeviceNotAvailable,
            CpalErrorKind::StreamInvalidated,
            CpalErrorKind::HostUnavailable,
            CpalErrorKind::BackendError,
            CpalErrorKind::ResourceExhausted,
            CpalErrorKind::PermissionDenied,
            CpalErrorKind::UnsupportedConfig,
            CpalErrorKind::Other,
        ] {
            assert!(is_loss(loss), "{loss:?}");
        }
        assert_eq!(is_loss(CpalErrorKind::DeviceBusy), cfg!(windows));
    }

    #[test]
    fn watchdog_fires_after_fifteen_seconds() {
        let started = Instant::now();
        assert!(!hung(started, started + Duration::from_secs(14)));
        assert!(hung(started, started + Duration::from_secs(15)));
    }
}
