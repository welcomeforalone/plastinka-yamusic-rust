//! Визуализатор спектра под плеером.
//!
//! Источник звука кладёт последние отсчёты в отвод ([`Tap`], только
//! память). На каждом кадре окно берёт копию, считает спектр (БПФ на 2048
//! отсчётов с окном Ханна), раскладывает его по [`BARS`] полосам в
//! логарифмической шкале, усиливает удары ([`PUNCH`]) и ведёт каждый столбик
//! пружиной: быстро вверх, мягче вниз. Нет звука (пауза, конец трека) — столбики плавно опускаются, и
//! кадры больше не нужны.

use std::time::Duration;

use iced::time::Instant;

use crate::player::{TAP_LEN, Tap};

/// Сколько столбиков.
pub const BARS: usize = 64;
/// Нижняя и верхняя частоты шкалы, Гц.
const LOW_HZ: f32 = 35.0;
const HIGH_HZ: f32 = 16_000.0;
/// Громкость полосы, которая даёт пустой и полный столбик, дБ.
const FLOOR_DB: f32 = -62.0;
const CEIL_DB: f32 = -12.0;
/// Наклон: высокие частоты в музыке тише, поднимаем их на столько дБ на
/// октаву выше 1 кГц.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// Частота пружины столбика вверх и вниз (чем больше, тем резче): удар виден
/// сразу, опадает столбик до половины за шестую долю секунды.
const RISE: f32 = 45.0;
const FALL: f32 = 10.0;
/// За сколько секунд столбик привыкает к громкости своей полосы. Плотная
/// музыка держит все полосы почти на одной высоте, поэтому видно не столько
/// громкость, сколько отклонение от привычной.
const HABIT: f32 = 0.5;
/// Во сколько раз это отклонение усилено.
const PUNCH: f32 = 1.8;
/// Отсчёты старше этого — уже не звук, а пауза или конец.
const FRESH: Duration = Duration::from_millis(150);
/// Ниже этой высоты столбик считается опустившимся.
const REST: f32 = 0.002;

/// Спектр и сглаженные столбики. Вся работа — в потоке окна, на кадре.
pub struct Analyzer {
    samples: Box<[f32; TAP_LEN]>,
    re: Vec<f32>,
    im: Vec<f32>,
    window: Vec<f32>,
    window_sum: f32,
    twiddles: Vec<(f32, f32)>,
    levels: [f32; BARS],
    /// Привычная громкость полос, 0..1.
    habit: [f32; BARS],
    /// Скорости столбиков, долей высоты в секунду.
    speeds: [f32; BARS],
    last: Option<Instant>,
    /// Отладочный хук `PLASTINKA_TEST_SPECTRUM`: вместо тишины поддельного
    /// потока — смесь синусов, чтобы столбики было видно.
    #[cfg(debug_assertions)]
    demo: Option<u32>,
}

impl Default for Analyzer {
    fn default() -> Self {
        let n = TAP_LEN;
        let window: Vec<f32> = (0..n)
            .map(|i| {
                let phase = std::f32::consts::TAU * i as f32 / (n - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        let window_sum = window.iter().sum();
        let twiddles = (0..n / 2)
            .map(|k| {
                let angle = -std::f32::consts::TAU * k as f32 / n as f32;
                (angle.cos(), angle.sin())
            })
            .collect();
        Self {
            samples: Box::new([0.0; TAP_LEN]),
            re: vec![0.0; n],
            im: vec![0.0; n],
            window,
            window_sum,
            twiddles,
            levels: [0.0; BARS],
            habit: [0.0; BARS],
            speeds: [0.0; BARS],
            last: None,
            #[cfg(debug_assertions)]
            demo: demo_hook().then_some(0),
        }
    }
}

impl Analyzer {
    /// Новый кадр. `tap` — отвод звука, если плеер есть и визуализатор
    /// включён. Без него столбики опускаются.
    pub fn frame(&mut self, tap: Option<&Tap>, now: Instant) {
        let dt = self
            .last
            .map_or(0.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
            .min(0.1);
        self.last = Some(now);
        let rate = tap.and_then(|tap| tap.snapshot(&mut self.samples, FRESH));
        let mut targets = [0.0; BARS];
        if let Some(rate) = rate {
            #[cfg(debug_assertions)]
            self.fill_demo(rate);
            self.spectrum(rate, &mut targets);
        }
        let adapt = 1.0 - (-dt / HABIT).exp();
        for (target, habit) in targets.iter_mut().zip(&mut self.habit) {
            *habit += (*target - *habit) * adapt;
            *target = punch(*target, *habit);
        }
        let targets = blend(&targets);
        for ((level, speed), target) in self.levels.iter_mut().zip(&mut self.speeds).zip(targets) {
            (*level, *speed) = spring(*level, *speed, target, dt);
        }
    }

    /// Столбики ещё не опустились: нужны кадры.
    pub fn moving(&self) -> bool {
        self.levels.iter().any(|level| *level > REST)
    }

    /// Визуализатор выключили: столбики пропадают сразу.
    pub fn clear(&mut self) {
        self.levels = [0.0; BARS];
        self.habit = [0.0; BARS];
        self.speeds = [0.0; BARS];
        self.last = None;
    }

    /// Смесь синусов с меняющейся громкостью вместо настоящих отсчётов.
    #[cfg(debug_assertions)]
    fn fill_demo(&mut self, rate: u32) {
        let Some(frame) = self.demo.as_mut() else {
            return;
        };
        *frame = frame.wrapping_add(1);
        let t = *frame as f32 / 30.0;
        let tones = [55.0, 110.0, 220.0, 440.0, 880.0, 1760.0, 3520.0, 7040.0];
        let rate = rate.max(1) as f32;
        for (i, sample) in self.samples.iter_mut().enumerate() {
            let x = i as f32 / rate;
            *sample = tones
                .iter()
                .enumerate()
                .map(|(k, hz)| {
                    let beat = 0.5 + 0.5 * (t * (0.7 + 0.37 * k as f32)).sin();
                    0.12 * beat * (std::f32::consts::TAU * hz * x).sin()
                })
                .sum();
        }
    }

    pub fn levels(&self) -> [f32; BARS] {
        self.levels
    }

    /// Высоты полос 0..1 для отсчётов в `self.samples`.
    fn spectrum(&mut self, rate: u32, out: &mut [f32; BARS]) {
        for ((re, im), (sample, weight)) in self
            .re
            .iter_mut()
            .zip(self.im.iter_mut())
            .zip(self.samples.iter().zip(&self.window))
        {
            *re = sample * weight;
            *im = 0.0;
        }
        fft(&mut self.re, &mut self.im, &self.twiddles);
        let n = self.re.len();
        let bin_hz = rate as f32 / n as f32;
        // Амплитуда синуса полной громкости даёт 1.
        let norm = 2.0 / self.window_sum.max(1.0);
        let nyquist = (n / 2).saturating_sub(1);
        let ratio = HIGH_HZ / LOW_HZ;
        for (band, slot) in out.iter_mut().enumerate() {
            let low = LOW_HZ * ratio.powf(band as f32 / BARS as f32);
            let high = LOW_HZ * ratio.powf((band + 1) as f32 / BARS as f32);
            // Номера полос малы и неотрицательны: потерь при переводе нет.
            let first = ((low / bin_hz) as usize).clamp(1, nyquist);
            let last = ((high / bin_hz) as usize).clamp(first, nyquist);
            let peak = (first..=last)
                .filter_map(|bin| Some((*self.re.get(bin)?, *self.im.get(bin)?)))
                .map(|(re, im)| (re * re + im * im).sqrt() * norm)
                .fold(0.0_f32, f32::max);
            let center = (low * high).sqrt();
            let db = 20.0 * (peak + 1e-9).log10() + TILT_DB_PER_OCTAVE * (center / 1000.0).log2();
            let level = (db - FLOOR_DB) / (CEIL_DB - FLOOR_DB);
            // Битые отсчёты (бесконечность, NaN) не должны ломать столбик.
            *slot = if level.is_nan() {
                0.0
            } else {
                level.clamp(0.0, 1.0)
            };
        }
    }
}

/// Высота столбика по громкости полосы и её привычному уровню: тихое ниже,
/// всплески выше.
fn punch(volume: f32, habit: f32) -> f32 {
    (volume * volume + PUNCH * (volume - habit)).clamp(0.0, 1.0)
}

/// Чуть сближает соседние столбики, чтобы ряд не рябил.
fn blend(bands: &[f32; BARS]) -> [f32; BARS] {
    std::array::from_fn(|i| {
        let own = bands.get(i).copied().unwrap_or(0.0);
        let left = i.checked_sub(1).and_then(|i| bands.get(i)).copied();
        let right = bands.get(i + 1).copied();
        (left.unwrap_or(own) + 10.0 * own + right.unwrap_or(own)) / 12.0
    })
}

/// Шаг пружины без колебаний за `dt` секунд: новая высота и скорость. Решение
/// точное, поэтому движение не зависит от частоты кадров.
fn spring(level: f32, speed: f32, target: f32, dt: f32) -> (f32, f32) {
    // Ещё летит вверх — тормозит жёстко, иначе проскочит цель.
    let rate = if target > level || speed > 0.0 {
        RISE
    } else {
        FALL
    };
    let away = level - target;
    let push = (speed + rate * away) * dt;
    let decay = (-rate * dt).exp();
    (
        (target + (away + push) * decay).clamp(0.0, 1.0),
        (speed - rate * push) * decay,
    )
}

/// Быстрое преобразование Фурье по основанию 2 на месте. Длина — степень
/// двойки, `twiddles` — `e^(-2πik/n)` для `k < n/2`.
fn fft(re: &mut [f32], im: &mut [f32], twiddles: &[(f32, f32)]) {
    let n = re.len().min(im.len());
    if n < 2 || !n.is_power_of_two() {
        return;
    }
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let step = n / len;
        for (re_block, im_block) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
            let (re_low, re_high) = re_block.split_at_mut(half);
            let (im_low, im_high) = im_block.split_at_mut(half);
            for (k, ((ar, ai), (br, bi))) in re_low
                .iter_mut()
                .zip(im_low.iter_mut())
                .zip(re_high.iter_mut().zip(im_high.iter_mut()))
                .enumerate()
            {
                let (wr, wi) = twiddles.get(k * step).copied().unwrap_or((1.0, 0.0));
                let tr = *br * wr - *bi * wi;
                let ti = *br * wi + *bi * wr;
                *br = *ar - tr;
                *bi = *ai - ti;
                *ar += tr;
                *ai += ti;
            }
        }
        len *= 2;
    }
}

/// Включён ли отладочный хук: только вместе с фальшивым токеном.
#[cfg(debug_assertions)]
fn demo_hook() -> bool {
    let set = |var: &str| std::env::var_os(var).is_some_and(|value| !value.is_empty());
    set("PLASTINKA_TEST_SPECTRUM") && set("PLASTINKA_TEST_TOKEN")
}

mod surface;
pub use surface::{backdrop, bars};

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: u32, amplitude: f32) -> Tap {
        let tap = Tap::default();
        let samples: Vec<f32> = (0..TAP_LEN)
            .map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
            .collect();
        tap.feed_for_tests(&samples, rate);
        tap
    }

    #[test]
    fn fft_finds_a_sine() {
        let n = 64;
        let mut analyzer = Analyzer::default();
        let twiddles: Vec<(f32, f32)> = (0..n / 2)
            .map(|k| {
                let angle = -std::f32::consts::TAU * k as f32 / n as f32;
                (angle.cos(), angle.sin())
            })
            .collect();
        let mut re: Vec<f32> = (0..n)
            .map(|i| (std::f32::consts::TAU * 5.0 * i as f32 / n as f32).cos())
            .collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im, &twiddles);
        let magnitude = |k: usize| (re[k] * re[k] + im[k] * im[k]).sqrt();
        assert!((magnitude(5) - n as f32 / 2.0).abs() < 1e-3);
        assert!(magnitude(4) < 1e-3 && magnitude(6) < 1e-3);
        analyzer.clear();
        assert!(!analyzer.moving());
    }

    #[test]
    fn loud_tone_raises_its_band_and_silence_lets_bars_fall() {
        let mut analyzer = Analyzer::default();
        let tap = tone(1000.0, 44_100, 0.5);
        let start = Instant::now();
        for frame in 0..20 {
            analyzer.frame(Some(&tap), start + Duration::from_millis(16 * frame));
        }
        let levels = analyzer.levels();
        let (loudest, _) =
            levels.iter().enumerate().fold(
                (0, 0.0),
                |best, (i, l)| if *l > best.1 { (i, *l) } else { best },
            );
        let ratio = HIGH_HZ / LOW_HZ;
        let band_hz = LOW_HZ * ratio.powf((loudest as f32 + 0.5) / BARS as f32);
        assert!((700.0..1400.0).contains(&band_hz), "{band_hz}");
        assert!(levels[loudest] > 0.8);
        assert!(analyzer.moving());
        // Звука нет: за пару секунд всё опускается.
        let later = start + Duration::from_secs(1);
        for frame in 0..200 {
            analyzer.frame(None, later + Duration::from_millis(16 * frame));
        }
        assert!(!analyzer.moving());
    }

    #[test]
    fn bars_fall_softly_at_any_frame_rate() {
        let fall = |frames: u16, seconds: f32| {
            let dt = seconds / f32::from(frames);
            (0..frames).fold((1.0, 0.0), |(level, speed), _| {
                spring(level, speed, 0.0, dt)
            })
        };
        // Трогается с места мягко, за шестую долю секунды доходит до половины.
        assert!(fall(2, 0.016).0 > 0.97);
        let (half, _) = fall(10, 0.167);
        assert!((0.45..0.55).contains(&half), "{half}");
        // 30 и 120 кадров в секунду дают одно и то же.
        assert!((fall(9, 0.3).0 - fall(36, 0.3).0).abs() < 1e-3);
        assert!(fall(120, 2.0).0 < REST);
        // Вверх — быстро и без перелёта.
        let (mut level, mut speed) = (0.0, 0.0);
        for _ in 0..8 {
            (level, speed) = spring(level, speed, 0.5, 1.0 / 60.0);
            assert!(level <= 0.5 + 1e-4);
        }
        assert!(level > 0.47, "{level}");
    }

    /// Уронит: на плотной музыке столбики стоят ровным забором.
    #[test]
    fn hits_stand_out_of_a_steady_wall() {
        // Полоса давно гудит на 0.6; удар поднимает её всего до 0.75.
        let wall = punch(0.6, 0.6);
        let hit = punch(0.75, 0.6);
        assert!((wall - 0.36).abs() < 1e-3, "{wall}");
        assert!(hit - wall > 2.0 * (0.75 - 0.6), "{hit}");
        // Сразу после удара столбик проседает ниже обычного.
        assert!(punch(0.5, 0.6) < wall - 0.2);
        assert!(punch(0.0, 0.6).abs() < 1e-6);
    }

    #[test]
    fn odd_input_does_not_break() {
        let mut analyzer = Analyzer::default();
        let tap = tone(30_000.0, 8_000, f32::MAX);
        analyzer.frame(Some(&tap), Instant::now());
        assert!(analyzer.levels().iter().all(|l| (0.0..=1.0).contains(l)));
        let tap = Tap::default();
        tap.feed_for_tests(&[f32::NAN; TAP_LEN], 44_100);
        analyzer.frame(Some(&tap), Instant::now());
        assert!(analyzer.levels().iter().all(|l| (0.0..=1.0).contains(l)));
        let mut re = vec![1.0; 3];
        let mut im = vec![0.0; 3];
        fft(&mut re, &mut im, &[]);
        assert_eq!(re, vec![1.0; 3]);
    }
}
