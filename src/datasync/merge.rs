//! Сложение статистики устройств для показа (спека, §5). Локальный
//! `listen_time.json` и его копии остаются данными только этого устройства:
//! сюда они попадают лишь на чтение.

use crate::api::{civil_from_days, days_from_civil};
use crate::plugins::listen_time::{ListenStats, Streak};

use super::file::DeviceStats;

/// Свои данные плюс данные остальных устройств. Запись «своего» устройства из
/// `others` (по `own_id`) игнорируется: свои данные всегда из `local`.
pub fn combine(local: &ListenStats, own_id: &str, others: &[DeviceStats]) -> ListenStats {
    let mut days = local.days.clone();
    let mut spans = Vec::new();
    add_spans(&mut spans, local);
    let mut best = local.streak.best;
    for device in others.iter().filter(|device| device.info.id != own_id) {
        for (&day, &secs) in &device.stats.days {
            let total = days.entry(day).or_insert(0);
            *total = total.saturating_add(secs);
        }
        add_spans(&mut spans, &device.stats);
        best = best.max(device.stats.streak.best);
    }
    let streak = streak_from_spans(spans, best);
    ListenStats {
        days,
        previous_session: local.previous_session,
        streak,
    }
}

/// Отрезки дней (номера дней, обе границы включены), когда слушали на
/// устройстве: дни с секундами и отрезок серии `[last − count + 1, last]`.
fn add_spans(spans: &mut Vec<(i64, i64)>, stats: &ListenStats) {
    for (&day, &secs) in &stats.days {
        if secs > 0 {
            let n = days_from_civil(day);
            spans.push((n, n));
        }
    }
    if let Some(last) = stats.streak.last {
        let end = days_from_civil(last);
        // Серия с известным днём не короче одного дня.
        let len = i64::try_from(stats.streak.count.max(1)).unwrap_or(i64::MAX);
        spans.push((end.saturating_sub(len - 1), end));
    }
}

/// Серия — склеенный отрезок, который кончается в самый поздний день.
fn streak_from_spans(mut spans: Vec<(i64, i64)>, best: u64) -> Streak {
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some((_, last_end)) if start <= last_end.saturating_add(1) => {
                *last_end = (*last_end).max(end);
            }
            _ => merged.push((start, end)),
        }
    }
    match merged.last() {
        Some(&(start, end)) => {
            let count = u64::try_from(end.saturating_sub(start).saturating_add(1)).unwrap_or(0);
            Streak {
                count,
                best: best.max(count),
                last: Some(civil_from_days(end)),
            }
        }
        None => Streak {
            count: 0,
            best,
            last: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::fixtures::{ID, OTHER_ID, device};

    const THIRD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn stats(days: &[((i32, u32, u32), u64)]) -> ListenStats {
        let mut stats = ListenStats::default();
        for &(day, secs) in days {
            stats.add(day, secs);
        }
        stats
    }

    #[test]
    fn seconds_are_summed_per_day() {
        let local = stats(&[((2026, 12, 3), 100), ((2026, 12, 4), 50)]);
        let other = device(
            OTHER_ID,
            "Ноутбук",
            &[((2026, 12, 4), 70), ((2026, 12, 5), 5)],
        );
        let third = device(THIRD, "Телефон", &[((2026, 12, 4), 1)]);
        let all = combine(&local, ID, &[other, third]);
        assert_eq!(all.days.get(&(2026, 12, 3)), Some(&100));
        assert_eq!(all.days.get(&(2026, 12, 4)), Some(&121));
        assert_eq!(all.days.get(&(2026, 12, 5)), Some(&5));
    }

    #[test]
    fn own_record_in_the_base_is_not_counted_twice() {
        let local = stats(&[((2026, 12, 4), 100)]);
        let mut stale_copy = device(ID, "Это устройство", &[((2026, 12, 4), 60)]);
        stale_copy.stats.streak.count = 30;
        stale_copy.stats.streak.best = 30;
        stale_copy.stats.streak.last = Some((2026, 12, 4));
        let all = combine(&local, ID, &[stale_copy]);
        assert_eq!(all.days.get(&(2026, 12, 4)), Some(&100));
        // Рекорд чужой копии (30) не учитывается: серия — один день.
        assert_eq!(all.streak.best, 1);
        assert_eq!(all.streak.count, 1);
    }

    #[test]
    fn streaks_of_overlapping_devices_join() {
        // Здесь слушали 1–3 декабря, на другом — 3–5: вместе пять дней подряд.
        let mut local = stats(&[
            ((2026, 12, 1), 10),
            ((2026, 12, 2), 10),
            ((2026, 12, 3), 10),
        ]);
        local.streak = Streak {
            count: 3,
            best: 3,
            last: Some((2026, 12, 3)),
        };
        let mut other = device(
            OTHER_ID,
            "Ноутбук",
            &[((2026, 12, 3), 5), ((2026, 12, 4), 5), ((2026, 12, 5), 5)],
        );
        other.stats.streak = Streak {
            count: 3,
            best: 8,
            last: Some((2026, 12, 5)),
        };
        let all = combine(&local, ID, &[other]);
        assert_eq!(all.streak.count, 5);
        assert_eq!(all.streak.last, Some((2026, 12, 5)));
        // Рекорд — максимум.
        assert_eq!(all.streak.best, 8);
    }

    #[test]
    fn gap_breaks_streak_and_best_is_kept() {
        let mut local = stats(&[((2026, 12, 4), 10)]);
        local.streak = Streak {
            count: 1,
            best: 12,
            last: Some((2026, 12, 4)),
        };
        // Другое устройство слушало только 1 декабря: 2–3 декабря — разрыв.
        let other = device(OTHER_ID, "Ноутбук", &[((2026, 12, 1), 10)]);
        let all = combine(&local, ID, &[other]);
        assert_eq!(all.streak.count, 1);
        assert_eq!(all.streak.last, Some((2026, 12, 4)));
        assert_eq!(all.streak.best, 12);
    }

    #[test]
    fn streak_segment_counts_even_without_days() {
        // Серия известна только по счётчику: отрезок [last − count + 1, last].
        let mut other = device(OTHER_ID, "Ноутбук", &[]);
        other.stats.streak = Streak {
            count: 4,
            best: 4,
            last: Some((2026, 12, 4)),
        };
        let all = combine(&ListenStats::default(), ID, &[other]);
        assert_eq!(all.streak.count, 4);
        assert_eq!(all.streak.last, Some((2026, 12, 4)));
    }

    #[test]
    fn nothing_gives_empty_and_local_is_unchanged() {
        let local = ListenStats {
            previous_session: 77,
            ..ListenStats::default()
        };
        let all = combine(&local, ID, &[]);
        assert_eq!(all, local);
        let before = local.clone();
        let _ = combine(&local, ID, &[device(OTHER_ID, "Н", &[((2026, 1, 1), 1)])]);
        assert_eq!(local, before);
    }

    #[test]
    fn huge_streak_count_does_not_hang() {
        let mut other = device(OTHER_ID, "Н", &[]);
        other.stats.streak.count = u64::MAX;
        other.stats.streak.last = Some((2026, 12, 4));
        let all = combine(&ListenStats::default(), ID, &[other]);
        assert!(all.streak.count > 0);
    }
}
