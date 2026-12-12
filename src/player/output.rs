//! Общее состояние сеанса трека и источник звука для микшера rodio.
//!
//! Декодер кладёт отсчёты в очередь, источник забирает их в звуковом потоке.
//! Источник никогда не ждёт: нет данных — отдаёт тишину. Пауза, громкость и
//! остановка меняются плавно, без щелчков. После тишины звук продолжается,
//! только когда в очереди есть запас: иначе он рвался бы на кусочки.
//!
//! Сеанс не привязан к звуковому устройству: к микшеру устройства его
//! подключает [`Outlet`]. Устройство пропало (сменили наушники) — розетка
//! отключает источник, очередь и позиция остаются, а новое устройство
//! подхватывает тот же сеанс с того же места.

use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rodio::Source;
use rodio::mixer::Mixer;

use super::buffer::StreamBuffer;
use super::eq::{EqControl, Equalizer};
use crate::api::StreamInfo;

/// Сколько отсчётов источник забирает из очереди за раз.
const TAKE: usize = 2048;
/// Тишина, пока нет данных или пауза: столько кадров за раз.
const SILENCE_FRAMES: usize = 256;
/// Время плавного изменения громкости.
const RAMP: f32 = 0.01;
/// Запас звука, с которым источник начинает играть или продолжает после
/// тишины, мс.
const PREBUFFER_MS: u32 = 400;

/// Громкость всех сеансов: биты `f32`, уже с учётом «без звука».
#[derive(Default)]
pub struct Volume(AtomicU32);

impl Volume {
    pub fn set(&self, gain: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.0.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Сколько последних отсчётов (моно) помнит отвод для визуализатора.
pub const TAP_LEN: usize = 2048;

/// Отвод звука для визуализатора: последние [`TAP_LEN`] отсчётов в памяти,
/// сведённые в моно. На диск ничего не пишется (правило 1). Источник кладёт
/// сюда каждую порцию, которую отдаёт микшеру, окно читает копию.
pub struct Tap {
    ring: Mutex<TapRing>,
}

struct TapRing {
    samples: Vec<f32>,
    /// Куда писать следующий отсчёт.
    next: usize,
    rate: u32,
    /// Когда пришла последняя порция звука (не тишины).
    fed_at: Option<std::time::Instant>,
}

impl Default for Tap {
    fn default() -> Self {
        Self {
            ring: Mutex::new(TapRing {
                samples: vec![0.0; TAP_LEN],
                next: 0,
                rate: 0,
                fed_at: None,
            }),
        }
    }
}

impl Tap {
    /// Порция отсчётов с `channels` каналами (кадры подряд).
    fn feed(&self, samples: &[f32], channels: usize, rate: u32) {
        let channels = channels.max(1);
        let mut ring = lock(&self.ring);
        ring.rate = rate;
        ring.fed_at = Some(std::time::Instant::now());
        let scale = 1.0 / channels as f32;
        for frame in samples.chunks_exact(channels) {
            let mono = frame.iter().sum::<f32>() * scale;
            let next = ring.next;
            if let Some(slot) = ring.samples.get_mut(next) {
                *slot = mono;
            }
            ring.next = (next + 1) % TAP_LEN;
        }
    }

    /// Копирует последние отсчёты в `out` по порядку (старые первыми) и
    /// возвращает частоту. `None` — звука не было последние `fresh`: пауза,
    /// конец трека или ожидание сети.
    pub fn snapshot(&self, out: &mut [f32; TAP_LEN], fresh: Duration) -> Option<u32> {
        let ring = lock(&self.ring);
        let recent = ring
            .fed_at
            .is_some_and(|at| at.elapsed() <= fresh && ring.rate > 0);
        if !recent {
            return None;
        }
        let (newer, older) = ring.samples.split_at(ring.next.min(TAP_LEN));
        for (slot, sample) in out.iter_mut().zip(older.iter().chain(newer)) {
            *slot = *sample;
        }
        Some(ring.rate)
    }

    /// Моно-отсчёты в отвод — для тестов визуализатора.
    #[cfg(test)]
    pub fn feed_for_tests(&self, samples: &[f32], rate: u32) {
        self.feed(samples, 1, rate);
    }
}

#[derive(Default)]
struct Queue {
    samples: VecDeque<f32>,
    /// Позиция первого отсчёта после последней перемотки.
    base: Duration,
    /// Сколько кадров источник забрал после `base`.
    frames: u64,
    /// Декодер дошёл до конца (или до ошибки): новых отсчётов не будет.
    finished: bool,
}

/// Состояние сеанса: общее для плеера, загрузчика, декодера и источника.
pub struct Shared {
    pub buffer: Arc<StreamBuffer>,
    volume: Arc<Volume>,
    tap: Arc<Tap>,
    /// Параметры эквалайзера: общие для всех сеансов плеера.
    eq: Arc<EqControl>,
    queue: Mutex<Queue>,
    /// Частота дискретизации, когда декодер её узнал.
    rate: AtomicU32,
    /// Кодек и битрейт потока, когда ссылка уже получена.
    stream: Mutex<Option<StreamInfo>>,
    /// Множитель нормализации громкости: биты `f32`.
    norm: AtomicU32,
    /// Перемотка, которую декодер ещё не выполнил.
    seek: Mutex<Option<Duration>>,
    /// Ошибка декодера (формат не читается).
    decode_error: Mutex<Option<String>>,
    paused: AtomicBool,
    stopped: AtomicBool,
    /// Источник отдал последний отсчёт и закончился.
    drained: AtomicBool,
    /// Декодер завершился, а источника так и не появилось.
    decoder_done: AtomicBool,
    /// Источник ждёт данных.
    starved: AtomicBool,
    /// Звук уже начался (хотя бы один настоящий отсчёт).
    started: AtomicBool,
    /// Декодер разобрал заголовок. До этого чтение не прерываем: перемотку
    /// он выполнит сам, когда начнёт декодировать.
    decoding: AtomicBool,
    /// Звукового устройства сейчас нет: трек ждёт, позиция стоит.
    no_device: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    pub fn new(
        buffer: Arc<StreamBuffer>,
        volume: Arc<Volume>,
        tap: Arc<Tap>,
        eq: Arc<EqControl>,
        start: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            buffer,
            volume,
            tap,
            eq,
            queue: Mutex::new(Queue {
                base: start,
                ..Queue::default()
            }),
            rate: AtomicU32::new(0),
            stream: Mutex::new(None),
            norm: AtomicU32::new(1.0_f32.to_bits()),
            seek: Mutex::new((start > Duration::ZERO).then_some(start)),
            decode_error: Mutex::new(None),
            paused: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            decoder_done: AtomicBool::new(false),
            starved: AtomicBool::new(true),
            started: AtomicBool::new(false),
            decoding: AtomicBool::new(false),
            no_device: AtomicBool::new(false),
        })
    }

    // ---------------------------------------------------------- плеер

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.buffer.cancel();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Прерывание ставится под замком перемотки: иначе декодер мог бы взять
    /// перемотку раньше и получить прерывание уже на новом месте.
    pub fn request_seek(&self, to: Duration) {
        let mut seek = lock(&self.seek);
        *seek = Some(to);
        if self.decoding.load(Ordering::SeqCst) {
            self.buffer.interrupt();
        }
    }

    /// Позиция: куда перематываем, если перемотка ещё идёт.
    pub fn position(&self) -> Duration {
        if let Some(target) = *lock(&self.seek) {
            return target;
        }
        let queue = lock(&self.queue);
        let rate = self.rate.load(Ordering::Relaxed);
        if rate == 0 {
            return queue.base;
        }
        let played = Duration::try_from_secs_f64(queue.frames as f64 / f64::from(rate));
        queue.base.saturating_add(played.unwrap_or_default())
    }

    /// Звука нет, хотя он должен идти: ждём сеть, перемотку или устройство.
    pub fn buffering(&self) -> bool {
        !self.paused.load(Ordering::SeqCst)
            && (self.no_device.load(Ordering::SeqCst)
                || lock(&self.seek).is_some()
                || !self.started.load(Ordering::SeqCst)
                || self.starved.load(Ordering::SeqCst))
    }

    /// Всё отыграно (или играть нечего).
    pub fn finished(&self) -> bool {
        self.drained.load(Ordering::SeqCst) || self.decoder_done.load(Ordering::SeqCst)
    }

    pub fn stream(&self) -> Option<StreamInfo> {
        *lock(&self.stream)
    }

    pub fn decode_error(&self) -> Option<String> {
        lock(&self.decode_error).clone()
    }

    pub fn set_stream(&self, info: StreamInfo) {
        *lock(&self.stream) = Some(info);
    }

    /// Множитель нормализации громкости трека (1 — без поправки).
    pub fn set_norm(&self, norm: f32) {
        let norm = if norm.is_finite() && norm > 0.0 {
            norm
        } else {
            1.0
        };
        self.norm.store(norm.to_bits(), Ordering::Relaxed);
    }

    fn norm(&self) -> f32 {
        f32::from_bits(self.norm.load(Ordering::Relaxed))
    }

    // ---------------------------------------------------------- декодер

    pub fn set_rate(&self, rate: u32) {
        self.rate.store(rate, Ordering::Relaxed);
    }

    /// Заголовок разобран: с этого момента перемотка прерывает ожидание
    /// данных.
    pub fn start_decoding(&self) {
        let _seek = lock(&self.seek);
        self.decoding.store(true, Ordering::SeqCst);
    }

    pub fn take_seek(&self) -> Option<Duration> {
        let mut seek = lock(&self.seek);
        let target = seek.take();
        if target.is_some() {
            self.buffer.clear_interrupt();
        }
        target
    }

    pub fn seek_pending(&self) -> bool {
        lock(&self.seek).is_some()
    }

    /// Очередь после перемотки: старые отсчёты выбрасываем.
    pub fn reset(&self, base: Duration) {
        let mut queue = lock(&self.queue);
        queue.samples.clear();
        queue.base = base;
        queue.frames = 0;
        queue.finished = false;
    }

    pub fn push(&self, samples: &[f32]) {
        lock(&self.queue).samples.extend(samples.iter().copied());
    }

    pub fn queued(&self) -> usize {
        lock(&self.queue).samples.len()
    }

    pub fn finish(&self) {
        lock(&self.queue).finished = true;
    }

    pub fn fail_decode(&self, text: String) {
        lock(&self.decode_error).get_or_insert(text);
        self.finish();
    }

    /// Декодер завершился. Если источника нет, сеанс закончен.
    pub fn decoder_exited(&self, with_output: bool) {
        self.finish();
        if !with_output {
            self.decoder_done.store(true, Ordering::SeqCst);
        }
    }
}

/// Источник для микшера: один на трек, с постоянными каналами и частотой.
pub struct Output {
    shared: Arc<Shared>,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
    local: Vec<f32>,
    equalizer: Equalizer,
    pos: usize,
    /// Номер канала следующего отсчёта: громкость меняется между кадрами.
    channel: u16,
    gain: f32,
    step: f32,
    /// В `local` тишина, а не отсчёты трека.
    silent: bool,
    /// Запас набран: играем всё, что есть в очереди.
    ready: bool,
    /// Сколько отсчётов нужно в очереди, чтобы начать.
    prebuffer: usize,
    /// Розетка отключила источник (устройство пропало): он заканчивается,
    /// не трогая очередь, а сеанс подхватит новый источник.
    detached: Arc<AtomicBool>,
}

impl Output {
    pub fn new(shared: Arc<Shared>, channels: NonZero<u16>, rate: NonZero<u32>) -> Self {
        // Отсчёты кадрами, без потерь: частота меньше 2^24.
        let step = 1.0 / (rate.get() as f32 * RAMP);
        let prebuffer = usize::try_from(rate.get() / 1000 * PREBUFFER_MS)
            .unwrap_or(usize::MAX)
            .saturating_mul(usize::from(channels.get()));
        let equalizer = Equalizer::new(usize::from(channels.get()), rate.get(), &shared.eq);
        Self {
            shared,
            channels,
            rate,
            local: Vec::with_capacity(TAKE),
            equalizer,
            pos: 0,
            channel: 0,
            gain: 0.0,
            step,
            silent: true,
            ready: false,
            prebuffer,
            detached: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Источник кончится, когда флаг поднимут.
    fn with_detach(mut self, detached: Arc<AtomicBool>) -> Self {
        self.detached = detached;
        self
    }

    fn target(&self) -> f32 {
        if self.shared.paused.load(Ordering::Relaxed) || self.shared.stopped.load(Ordering::Relaxed)
        {
            0.0
        } else {
            self.shared.volume.get()
        }
    }

    fn silence(&mut self) {
        self.local.clear();
        self.local
            .resize(SILENCE_FRAMES * usize::from(self.channels.get()), 0.0);
        self.silent = true;
    }

    /// Новая порция. `false` — источник закончился.
    fn refill(&mut self) -> bool {
        self.pos = 0;
        // Устройство пропало: очередь остаётся для нового источника.
        if self.detached.load(Ordering::SeqCst) {
            return false;
        }
        // Трек остановили: доигрываем остаток очереди, пока звук затихает.
        let stopped = self.shared.stopped.load(Ordering::Relaxed);
        if stopped && (self.gain <= 0.0 || self.silent) {
            return false;
        }
        // На паузе, когда звук уже затих, очередь не трогаем.
        if self.shared.paused.load(Ordering::Relaxed) && self.gain <= 0.0 {
            self.silence();
            return true;
        }
        let channels = usize::from(self.channels.get());
        let mut queue = lock(&self.shared.queue);
        let enough =
            self.ready || stopped || queue.finished || queue.samples.len() >= self.prebuffer;
        let take = if enough {
            queue.samples.len().min(TAKE) / channels * channels
        } else {
            0
        };
        if take == 0 {
            let finished = queue.finished && queue.samples.is_empty();
            drop(queue);
            if stopped {
                return false;
            }
            if finished {
                self.shared.drained.store(true, Ordering::SeqCst);
                return false;
            }
            // Данные кончились: ждём запас, потом звук плавно нарастает.
            self.ready = false;
            self.gain = 0.0;
            self.shared.starved.store(true, Ordering::Relaxed);
            self.silence();
            return true;
        }
        if !self.ready {
            trace!(self.shared.buffer, "звук пошёл");
        }
        self.ready = true;
        self.local.clear();
        self.local.extend(queue.samples.drain(..take));
        queue.frames = queue.frames.saturating_add((take / channels) as u64);
        drop(queue);
        // Эквалайзер — до отвода: спектр показывает то, что слышно.
        self.equalizer.process(&self.shared.eq, &mut self.local);
        // Визуализатору — то же, что уходит в микшер, без громкости.
        self.shared.tap.feed(&self.local, channels, self.rate.get());
        self.silent = false;
        self.shared.starved.store(false, Ordering::Relaxed);
        self.shared.started.store(true, Ordering::Relaxed);
        true
    }
}

impl Iterator for Output {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        // Остановленный трек затих: заканчиваем на границе кадра.
        if self.channel == 0 && self.gain <= 0.0 && self.shared.stopped.load(Ordering::Relaxed) {
            return None;
        }
        if self.pos >= self.local.len() && !self.refill() {
            return None;
        }
        let sample = self.local.get(self.pos).copied().unwrap_or(0.0);
        self.pos += 1;
        if self.channel == 0 {
            let target = self.target();
            self.gain = if self.gain < target {
                (self.gain + self.step).min(target)
            } else {
                (self.gain - self.step).max(target)
            };
        }
        self.channel = (self.channel + 1) % self.channels.get();
        if self.silent {
            Some(0.0)
        } else {
            // Поправка нормализации не выводит отсчёт за пределы шкалы.
            Some((sample * self.gain * self.gain * self.shared.norm()).clamp(-1.0, 1.0))
        }
    }
}

impl Source for Output {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZero<u16> {
        self.channels
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Розетка сеанса: связывает его со звуковым устройством, которое может
/// появляться и пропадать. Декодер сообщает формат ([`Outlet::announce`]),
/// плеер подключает микшер устройства ([`Outlet::connect`]) и отключает его
/// при потере ([`Outlet::disconnect`]). В микшере живёт не больше одного
/// источника сеанса. Если трек уже доигран или остановлен, источник не
/// создаётся.
pub struct Outlet {
    shared: Arc<Shared>,
    state: Mutex<OutletState>,
}

#[derive(Default)]
struct OutletState {
    mixer: Option<Mixer>,
    /// Каналы и частота, когда декодер их узнал.
    format: Option<(NonZero<u16>, NonZero<u32>)>,
    /// Флаг отключения текущего источника в микшере.
    attached: Option<Arc<AtomicBool>>,
}

impl OutletState {
    /// Прежний источник заканчивается.
    fn detach(&mut self) {
        if let Some(flag) = self.attached.take() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Добавляет источник в микшер, если есть что и куда добавлять.
    fn attach(&mut self, shared: &Arc<Shared>) {
        self.detach();
        let (Some(mixer), Some((channels, rate))) = (&self.mixer, self.format) else {
            return;
        };
        if shared.drained.load(Ordering::SeqCst) || shared.stopped.load(Ordering::SeqCst) {
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        mixer.add(Output::new(shared.clone(), channels, rate).with_detach(flag.clone()));
        self.attached = Some(flag);
    }
}

impl Outlet {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            state: Mutex::new(OutletState::default()),
        }
    }

    /// Декодер узнал формат: запоминаем, а если устройство уже подключено,
    /// сразу начинаем играть.
    pub fn announce(&self, channels: NonZero<u16>, rate: NonZero<u32>) {
        let mut state = lock(&self.state);
        state.format = Some((channels, rate));
        if state.mixer.is_some() {
            state.attach(&self.shared);
        }
    }

    /// Подключено устройство: сеанс играет в его микшер с того же места.
    pub fn connect(&self, mixer: Mixer) {
        let mut state = lock(&self.state);
        state.detach();
        state.mixer = Some(mixer);
        self.shared.no_device.store(false, Ordering::SeqCst);
        state.attach(&self.shared);
    }

    /// Устройства нет: сеанс ждёт, очередь и позиция сохраняются.
    pub fn disconnect(&self) {
        let mut state = lock(&self.state);
        state.detach();
        state.mixer = None;
        self.shared.no_device.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Arc<Shared> {
        let volume = Arc::new(Volume::default());
        volume.set(1.0);
        Shared::new(
            StreamBuffer::new(),
            volume,
            Arc::new(Tap::default()),
            Arc::new(EqControl::default()),
            Duration::ZERO,
        )
    }

    #[test]
    fn tap_keeps_latest_mono_samples_in_order() {
        let tap = Tap::default();
        let mut out = [9.0; TAP_LEN];
        assert_eq!(tap.snapshot(&mut out, Duration::from_secs(1)), None);
        // Стерео: левый 1, правый 3 → моно 2; больше длины кольца.
        let frames = TAP_LEN + 10;
        let samples: Vec<f32> = (0..frames)
            .flat_map(|i| [i as f32, i as f32 + 2.0])
            .collect();
        tap.feed(&samples, 2, 44_100);
        assert_eq!(tap.snapshot(&mut out, Duration::from_secs(1)), Some(44_100));
        assert_eq!(out[0], 10.0 + 1.0);
        assert_eq!(out[TAP_LEN - 1], (frames - 1) as f32 + 1.0);
        assert!(out.windows(2).all(|pair| pair[1] > pair[0]));
        // Звук давно не приходил — снимка нет.
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(tap.snapshot(&mut out, Duration::from_millis(1)), None);
    }

    fn output(shared: &Arc<Shared>) -> Output {
        Output::new(
            shared.clone(),
            NonZero::new(2).unwrap(),
            NonZero::new(1000).unwrap(),
        )
    }

    #[test]
    fn silence_while_starved_then_samples_then_end() {
        let shared = shared();
        shared.set_rate(1000);
        let mut out = output(&shared);
        assert_eq!(out.next(), Some(0.0));
        assert!(shared.buffering());
        shared.push(&vec![1.0; 2000]);
        // Остаток тишины, потом нарастающие отсчёты.
        let samples: Vec<f32> = out.by_ref().take(4000).collect();
        assert!(samples.iter().any(|s| *s > 0.99));
        shared.finish();
        assert_eq!(out.by_ref().filter(|s| *s > 0.0).count(), 0);
        assert!(shared.finished());
        assert_eq!(shared.position(), Duration::from_secs(1));
    }

    #[test]
    fn pause_stops_consuming_after_fade() {
        let shared = shared();
        shared.set_rate(1000);
        shared.push(&vec![1.0; 20_000]);
        let mut out = output(&shared);
        out.by_ref().take(2000).count();
        shared.set_paused(true);
        out.by_ref().take(6000).count();
        let before = shared.queued();
        out.by_ref().take(6000).count();
        assert_eq!(shared.queued(), before);
        assert!(!shared.buffering());
    }

    #[test]
    fn stop_ends_source_and_seek_reports_target() {
        let shared = shared();
        shared.request_seek(Duration::from_secs(30));
        assert_eq!(shared.position(), Duration::from_secs(30));
        assert_eq!(shared.take_seek(), Some(Duration::from_secs(30)));
        shared.reset(Duration::from_secs(29));
        assert_eq!(shared.position(), Duration::from_secs(29));
        let mut out = output(&shared);
        shared.stop();
        assert_eq!(out.next(), None);
    }

    /// Остановка не обрывает звук: он затихает за [`RAMP`] и только потом
    /// источник кончается.
    #[test]
    fn stop_fades_out() {
        let shared = shared();
        shared.set_rate(1000);
        shared.push(&vec![1.0; 4000]);
        let mut out = output(&shared);
        out.by_ref().take(100).count();
        shared.stop();
        let tail: Vec<f32> = out.by_ref().take(1000).collect();
        assert!(tail.len() > 2 && tail.len() < 100, "{}", tail.len());
        assert!(tail.first().unwrap() > tail.last().unwrap());
        assert!(tail.windows(2).all(|pair| pair[0] >= pair[1]));
    }

    /// После тишины звук не продолжается кусочками: источник ждёт запас.
    #[test]
    fn waits_for_prebuffer_after_starving() {
        let shared = shared();
        shared.set_rate(1000);
        let mut out = output(&shared);
        // 0,1 с при запасе 0,4 с: пока тишина.
        shared.push(&vec![1.0; 200]);
        assert!(out.by_ref().take(2000).all(|s| s == 0.0));
        assert_eq!(shared.queued(), 200);
        shared.push(&vec![1.0; 800]);
        assert!(out.by_ref().take(2000).any(|s| s > 0.0));
        // Конец трека играет и без запаса.
        shared.push(&vec![1.0; 100]);
        shared.finish();
        out.by_ref().count();
        assert!(shared.finished());
    }

    /// Порция проходит через эквалайзер: предусилитель −6 дБ уменьшает звук.
    #[test]
    fn samples_go_through_equalizer() {
        let shared = shared();
        shared.set_rate(1000);
        shared.eq.set(crate::player::eq::EqSettings {
            enabled: true,
            preamp: -60,
            ..Default::default()
        });
        shared.push(&vec![1.0; 6000]);
        let mut out = output(&shared);
        let samples: Vec<f32> = out.by_ref().take(5000).collect();
        let last = samples.last().copied().unwrap_or(0.0);
        assert!((last - 0.501).abs() < 0.01, "{last}");
    }

    fn nz16(value: u16) -> NonZero<u16> {
        NonZero::new(value).unwrap()
    }

    fn nz32(value: u32) -> NonZero<u32> {
        NonZero::new(value).unwrap()
    }

    /// Микшер «устройства» с заданной частотой и его источник.
    fn device(rate: u32) -> (Mixer, rodio::mixer::MixerSource) {
        rodio::mixer::mixer(nz16(2), nz32(rate))
    }

    /// Забирает звук из «устройства», пока не выполнится условие.
    fn pull(source: &mut rodio::mixer::MixerSource, limit: usize, done: impl Fn() -> bool) {
        for _ in 0..limit {
            if done() {
                return;
            }
            let _ = source.next();
        }
    }

    /// Устройство сменилось на другое (с другой частотой): позиция не
    /// сбросилась, трек доигрывает до конца.
    #[test]
    fn session_survives_device_change() {
        let shared = shared();
        shared.set_rate(1000);
        shared.push(&vec![1.0; 20_000]);
        shared.finish();
        let outlet = Outlet::new(shared.clone());
        let (first, mut first_source) = device(1000);
        outlet.connect(first);
        outlet.announce(nz16(2), nz32(1000));
        pull(&mut first_source, 6000, || {
            shared.position() >= Duration::from_secs(2)
        });
        let before = shared.position();
        assert!(before >= Duration::from_secs(2), "{before:?}");
        assert!(!shared.buffering());
        // Устройство пропало: источник заканчивается, трек ждёт.
        outlet.disconnect();
        assert!(shared.buffering());
        pull(&mut first_source, 5000, || false);
        let stuck = shared.position();
        assert!(stuck >= before && stuck < before + Duration::from_millis(100));
        assert!(!shared.finished());
        pull(&mut first_source, 5000, || false);
        assert_eq!(shared.position(), stuck);
        // Появилось другое устройство с другой частотой.
        let (second, mut second_source) = device(2000);
        outlet.connect(second);
        pull(&mut second_source, 100_000, || shared.finished());
        assert!(shared.finished());
        assert!(shared.position() >= stuck);
        assert!(shared.position() >= Duration::from_secs(9));
    }

    /// Формат объявлен до подключения микшера и наоборот: источник один.
    #[test]
    fn format_and_mixer_in_any_order() {
        for announce_first in [true, false] {
            let shared = shared();
            shared.set_rate(1000);
            shared.push(&vec![1.0; 4000]);
            let outlet = Outlet::new(shared.clone());
            let (mixer, mut source) = device(1000);
            if announce_first {
                outlet.announce(nz16(2), nz32(1000));
                assert!(lock(&outlet.state).attached.is_none());
                outlet.connect(mixer);
            } else {
                outlet.connect(mixer);
                assert!(lock(&outlet.state).attached.is_none());
                outlet.announce(nz16(2), nz32(1000));
            }
            assert!(lock(&outlet.state).attached.is_some());
            pull(&mut source, 3000, || shared.queued() < 4000);
            assert!(shared.queued() < 4000, "{announce_first}");
        }
    }

    /// Без устройства трек ждёт, на паузе — нет.
    #[test]
    fn buffering_without_device_but_not_when_paused() {
        let shared = shared();
        shared.set_rate(1000);
        shared.push(&vec![1.0; 4000]);
        let outlet = Outlet::new(shared.clone());
        let (mixer, mut source) = device(1000);
        outlet.connect(mixer);
        outlet.announce(nz16(2), nz32(1000));
        pull(&mut source, 3000, || {
            shared.position() > Duration::from_millis(500)
        });
        assert!(!shared.buffering());
        outlet.disconnect();
        assert!(shared.buffering());
        shared.set_paused(true);
        assert!(!shared.buffering());
        shared.set_paused(false);
        assert!(shared.buffering());
    }

    /// Устройство вернулось после конца декодирования с остатком очереди:
    /// остаток доигрывается, трек заканчивается, а не виснет.
    #[test]
    fn device_returns_after_decoder_finished() {
        let shared = shared();
        shared.set_rate(1000);
        let outlet = Outlet::new(shared.clone());
        outlet.announce(nz16(2), nz32(1000));
        shared.push(&vec![1.0; 600]);
        shared.finish();
        outlet.disconnect();
        assert!(!shared.finished());
        assert_eq!(shared.queued(), 600);
        let (mixer, mut source) = device(1000);
        outlet.connect(mixer);
        pull(&mut source, 10_000, || shared.finished());
        assert!(shared.finished());
        assert_eq!(shared.queued(), 0);
        assert_eq!(shared.position(), Duration::from_millis(300));
    }

    /// Пустая очередь и конец данных: новый источник сам ставит «доиграно».
    #[test]
    fn device_returns_with_empty_finished_queue() {
        let shared = shared();
        shared.set_rate(1000);
        let outlet = Outlet::new(shared.clone());
        outlet.announce(nz16(2), nz32(1000));
        shared.finish();
        let (mixer, mut source) = device(1000);
        outlet.connect(mixer);
        pull(&mut source, 1000, || shared.finished());
        assert!(shared.finished());
    }

    /// Доигранному или остановленному сеансу источник не добавляется.
    #[test]
    fn no_source_for_drained_or_stopped_session() {
        let shared = shared();
        let outlet = Outlet::new(shared.clone());
        outlet.announce(nz16(2), nz32(1000));
        shared.drained.store(true, Ordering::SeqCst);
        let (mixer, _source) = device(1000);
        outlet.connect(mixer);
        assert!(lock(&outlet.state).attached.is_none());
        let shared = self::shared();
        let outlet = Outlet::new(shared.clone());
        outlet.announce(nz16(2), nz32(1000));
        shared.stop();
        let (mixer, _source) = device(1000);
        outlet.connect(mixer);
        assert!(lock(&outlet.state).attached.is_none());
    }

    #[test]
    fn volume_is_clamped() {
        let volume = Volume::default();
        volume.set(f32::NAN);
        assert_eq!(volume.get(), 0.0);
        volume.set(7.0);
        assert_eq!(volume.get(), 1.0);
    }
}
