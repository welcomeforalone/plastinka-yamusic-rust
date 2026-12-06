//! Карта прослушиваний «как на GitHub» для экрана «Статистика»: клетка — день,
//! столбец — неделя (с понедельника), строки 0..6 — Пн..Вс. Только логика, без
//! iced; те же правила, что у Android (`ListenHeatmap.kt`).

use std::collections::BTreeMap;

use crate::api::{Ymd, civil_from_days, days_from_civil};

/// Нарисованный день: столбец, строка, секунды и уровень 0..=4. Будущий день
/// (после сегодня) рисуется бледной пустой клеткой: без секунд и уровня, в
/// пороги и итог не входит, наведения нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeatCell {
    pub day: Ymd,
    pub col: usize,
    pub row: usize,
    pub secs: u64,
    pub level: u8,
    pub future: bool,
}

/// Подпись месяца над столбцом.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeatMonthLabel {
    pub col: usize,
    pub text: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeatGrid {
    pub columns: usize,
    pub cells: Vec<HeatCell>,
    pub labels: Vec<HeatMonthLabel>,
}

impl HeatGrid {
    /// Секунды всех прошедших дней года.
    pub fn total(&self) -> u64 {
        self.cells
            .iter()
            .fold(0_u64, |sum, cell| sum.saturating_add(cell.secs))
    }

    /// Клетка в столбце `col` и строке `row`.
    pub fn cell_at(&self, col: usize, row: usize) -> Option<&HeatCell> {
        self.cells
            .iter()
            .find(|cell| cell.col == col && cell.row == row)
    }

    /// Клетка дня `day`.
    pub fn cell_of(&self, day: Ymd) -> Option<&HeatCell> {
        self.cells.iter().find(|cell| cell.day == day)
    }
}

const MONTH_SHORT: [&str; 12] = [
    "янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
];
const MONTH_GENITIVE: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];
const WEEKDAY_SHORT: [&str; 7] = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];

/// Подписи строк слева: строки 0, 2, 4.
pub const ROW_LABELS: [(usize, &str); 3] = [(0, "Пн"), (2, "Ср"), (4, "Пт")];

/// Не меньше стольких столбцов до следующей подписи, чтобы подпись первого
/// столбца не налезала на неё.
const MIN_LABEL_GAP: usize = 3;

/// Номер дня недели: понедельник — 0 (1 января 1970 — четверг).
fn weekday(day_number: i64) -> i64 {
    (day_number + 3).rem_euclid(7)
}

fn month_short(month: u32) -> &'static str {
    usize::try_from(month.saturating_sub(1))
        .ok()
        .and_then(|index| MONTH_SHORT.get(index))
        .copied()
        .unwrap_or("")
}

/// Сетка года `year` на день `today`; `secs_of` — секунды за день (зовётся
/// только для прошедших дней). Столбцы — от понедельника на или до 1 января;
/// дни вне года не рисуются, будущие дни года рисуются как `future`.
pub fn heat_grid(secs_of: impl Fn(Ymd) -> u64, year: i32, today: Ymd) -> HeatGrid {
    let today_n = days_from_civil(today);
    let first = days_from_civil((year, 1, 1));
    let last = days_from_civil((year, 12, 31));
    let start = first - weekday(first);
    let drawn: Vec<(Ymd, bool, u64)> = (first..=last)
        .map(|n| {
            let day = civil_from_days(n);
            let future = n > today_n;
            let secs = if future { 0 } else { secs_of(day) };
            (day, future, secs)
        })
        .collect();
    let past: Vec<u64> = drawn
        .iter()
        .filter(|(_, future, _)| !future)
        .map(|(_, _, secs)| *secs)
        .collect();
    let thresholds = heat_thresholds(&past);
    let cells: Vec<HeatCell> = (first..=last)
        .zip(drawn)
        .filter_map(|(n, (day, future, secs))| {
            let offset = usize::try_from(n - start).ok()?;
            Some(HeatCell {
                day,
                col: offset / 7,
                row: offset % 7,
                secs,
                level: heat_level(secs, &thresholds),
                future,
            })
        })
        .collect();
    let columns = cells.last().map_or(0, |cell| cell.col + 1);
    let labels = month_labels(&cells);
    HeatGrid {
        columns,
        cells,
        labels,
    }
}

/// Пороги q1, q2, q3 по ненулевым значениям (`v[n*k/4]`); без ненулевых — пусто.
pub fn heat_thresholds(values: &[u64]) -> Vec<u64> {
    let mut sorted: Vec<u64> = values.iter().copied().filter(|&v| v > 0).collect();
    sorted.sort_unstable();
    let n = sorted.len();
    if n == 0 {
        return Vec::new();
    }
    (1..=3)
        .filter_map(|k| sorted.get(n * k / 4).or_else(|| sorted.last()).copied())
        .collect()
}

/// Уровень 0..=4: ноль секунд — 0, иначе 1 + число порогов строго меньше значения.
pub fn heat_level(secs: u64, thresholds: &[u64]) -> u8 {
    if secs == 0 {
        return 0;
    }
    let below = thresholds.iter().filter(|&&t| t < secs).count();
    u8::try_from(below).map_or(4, |below| below.saturating_add(1).min(4))
}

/// Подписи месяцев: столбец с 1-м числом месяца; подпись первого столбца — если
/// она не налезает на следующую.
fn month_labels(cells: &[HeatCell]) -> Vec<HeatMonthLabel> {
    let mut labels: Vec<HeatMonthLabel> = Vec::new();
    for cell in cells {
        if cell.day.2 == 1 && labels.last().is_none_or(|label| label.col != cell.col) {
            labels.push(HeatMonthLabel {
                col: cell.col,
                text: month_short(cell.day.1),
            });
        }
    }
    let Some(first) = cells.first() else {
        return labels;
    };
    if labels.first().map(|label| label.col) != Some(first.col) {
        let next = labels.first().map(|label| label.col);
        if next.is_none_or(|col| col >= MIN_LABEL_GAP) {
            labels.insert(
                0,
                HeatMonthLabel {
                    col: 0,
                    text: month_short(first.day.1),
                },
            );
        }
    }
    labels
}

/// Годы с ненулевыми днями: от года самого раннего такого дня до текущего, по убыванию.
pub fn heat_years(days: &BTreeMap<Ymd, u64>, today: Ymd) -> Vec<i32> {
    let Some(earliest) = days
        .iter()
        .find(|(_, secs)| **secs > 0)
        .map(|(day, _)| day.0)
    else {
        return Vec::new();
    };
    (earliest..=today.0).rev().collect()
}

/// Длительность «120 ч 30 мин», «45 мин»; меньше минуты — «меньше минуты», ноль — «0 мин».
pub fn heat_duration(secs: u64) -> String {
    let minutes = secs / 60;
    let hours = minutes / 60;
    if hours > 0 {
        format!("{hours} ч {} мин", minutes % 60)
    } else if minutes > 0 {
        format!("{minutes} мин")
    } else if secs > 0 {
        "меньше минуты".to_owned()
    } else {
        "0 мин".to_owned()
    }
}

/// Итог над картой: «За 2026 год: 53 ч 6 мин».
pub fn heat_summary(year: i32, total: u64) -> String {
    format!("За {year} год: {}", heat_duration(total))
}

/// Год для показа: выбранный, если по нему есть данные или это текущий год,
/// иначе текущий.
pub fn heat_year_or_current(chosen: i32, years: &[i32], today: Ymd) -> i32 {
    if chosen == today.0 || years.contains(&chosen) {
        chosen
    } else {
        today.0
    }
}

/// Строка сведений о дне под курсором; без дня — подсказка.
pub fn heat_day_info(day: Option<Ymd>, secs: u64) -> String {
    let Some(day) = day else {
        return "Наведите на день".to_owned();
    };
    let month = usize::try_from(day.1.saturating_sub(1))
        .ok()
        .and_then(|index| MONTH_GENITIVE.get(index))
        .copied()
        .unwrap_or("");
    let weekday = usize::try_from(weekday(days_from_civil(day)))
        .ok()
        .and_then(|index| WEEKDAY_SHORT.get(index))
        .copied()
        .unwrap_or("");
    let text = if secs > 0 {
        heat_duration(secs)
    } else {
        "нет прослушиваний".to_owned()
    };
    format!("{} {month} {}, {weekday}: {text}", day.2, day.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Четверг, 12 ноября 2026.
    const TODAY: Ymd = (2026, 11, 12);

    fn none(_: Ymd) -> u64 {
        0
    }

    fn day_n(day: Ymd) -> i64 {
        days_from_civil(day)
    }

    #[test]
    fn year_grid_current_year() {
        let grid = heat_grid(none, 2026, TODAY);
        // 1 января 2026 — четверг: первый столбец с понедельника 29 декабря.
        let first = grid.cells.first().copied().unwrap();
        assert_eq!(first.day, (2026, 1, 1));
        assert_eq!((first.col, first.row), (0, 3));
        // 31 декабря 2026 — четверг: последний столбец до воскресенья.
        let last = grid.cells.last().copied().unwrap();
        assert_eq!(last.day, (2026, 12, 31));
        assert_eq!(last.row, 3);
        assert_eq!(grid.columns, 53);
        assert_eq!(grid.cells.len(), 365);
    }

    #[test]
    fn year_grid_column_counts() {
        // 2024: високосный, 1 января — понедельник, 31 декабря — вторник.
        let leap = heat_grid(none, 2024, TODAY);
        assert_eq!(leap.cells.len(), 366);
        assert_eq!(leap.cells.first().map(|c| (c.col, c.row)), Some((0, 0)));
        assert_eq!(leap.columns, 53);
        // 2012: високосный, 1 января — воскресенье (строка 6): 54 столбца.
        let wide = heat_grid(none, 2012, TODAY);
        assert_eq!(wide.cells.first().map(|c| (c.col, c.row)), Some((0, 6)));
        assert_eq!(wide.columns, 54);
    }

    #[test]
    fn future_days_are_marked_and_excluded() {
        let days: BTreeMap<Ymd, u64> = BTreeMap::from([(TODAY, 100), ((2026, 11, 11), 200)]);
        let grid = heat_grid(|day| days.get(&day).copied().unwrap_or(0), 2026, TODAY);
        let tomorrow = grid.cell_of((2026, 11, 13)).copied().unwrap();
        assert!(tomorrow.future);
        assert_eq!((tomorrow.secs, tomorrow.level), (0, 0));
        assert!(!grid.cell_of(TODAY).unwrap().future);
        assert_eq!(grid.cells.iter().filter(|c| c.future).count(), 49);
        // Пороги и итог — только по прошедшим дням.
        assert_eq!(grid.total(), 300);
        assert_eq!(grid.cell_of(TODAY).map(|c| c.level), Some(1));
        assert_eq!(grid.cell_of((2026, 11, 11)).map(|c| c.level), Some(2));
        // Прошлый год целиком прошедший.
        assert!(heat_grid(none, 2025, TODAY).cells.iter().all(|c| !c.future));
        // Будущий год целиком «будущий».
        assert!(heat_grid(none, 2027, TODAY).cells.iter().all(|c| c.future));
    }

    #[test]
    fn levels_follow_quartiles() {
        let values = [60, 120, 180, 240, 300, 360, 420, 480];
        let t = heat_thresholds(&values);
        assert_eq!(t, [180, 300, 420]);
        let levels: Vec<u8> = values.iter().map(|&v| heat_level(v, &t)).collect();
        assert_eq!(levels, [1, 1, 1, 2, 2, 3, 3, 4]);
        assert_eq!(heat_level(0, &t), 0);
    }

    #[test]
    fn level_edge_cases() {
        assert!(heat_thresholds(&[0, 0]).is_empty());
        assert_eq!(heat_level(0, &heat_thresholds(&[0, 0])), 0);
        // Один ненулевой: все пороги равны ему, уровень 1.
        let one = heat_thresholds(&[0, 500]);
        assert_eq!(one, [500, 500, 500]);
        assert_eq!(heat_level(500, &one), 1);
        // Одинаковые значения — уровень 1.
        let same = heat_thresholds(&[100, 100, 100, 100]);
        assert_eq!(heat_level(100, &same), 1);
    }

    #[test]
    fn levels_come_from_the_shown_year_only() {
        let days: BTreeMap<Ymd, u64> = BTreeMap::from([
            (TODAY, 100),
            (civil_from_days(day_n(TODAY) - 1), 200),
            ((2020, 1, 1), 99_999),
        ]);
        let grid = heat_grid(|day| days.get(&day).copied().unwrap_or(0), 2026, TODAY);
        let mut cells: Vec<&HeatCell> = grid.cells.iter().filter(|c| c.secs > 0).collect();
        cells.sort_by_key(|c| c.day);
        let levels: Vec<u8> = cells.iter().map(|c| c.level).collect();
        assert_eq!(levels, [2, 1]);
    }

    #[test]
    fn month_labels_of_a_year() {
        let grid = heat_grid(none, 2026, TODAY);
        assert_eq!(
            grid.labels.first(),
            Some(&HeatMonthLabel {
                col: 0,
                text: "янв"
            })
        );
        assert_eq!(grid.labels.iter().filter(|l| l.col == 0).count(), 1);
        assert_eq!(grid.labels.len(), 12);
        assert_eq!(grid.labels.last().map(|l| l.text), Some("дек"));
        // Подписи идут по возрастанию столбцов.
        assert!(grid.labels.windows(2).all(|w| w[0].col < w[1].col));
    }

    #[test]
    fn years_list_and_choice() {
        let days: BTreeMap<Ymd, u64> =
            BTreeMap::from([((2024, 3, 1), 10), ((2022, 5, 5), 0), ((2026, 1, 1), 5)]);
        let years = heat_years(&days, TODAY);
        assert_eq!(years, [2026, 2025, 2024]);
        assert!(heat_years(&BTreeMap::from([(TODAY, 0)]), TODAY).is_empty());
        // Один год с данными — список из одного (кнопки скрываются в виде).
        assert_eq!(
            heat_years(&BTreeMap::from([((2026, 2, 2), 5)]), TODAY),
            [2026]
        );
        assert_eq!(heat_year_or_current(2025, &years, TODAY), 2025);
        assert_eq!(heat_year_or_current(2020, &years, TODAY), 2026);
        assert_eq!(heat_year_or_current(2026, &[], TODAY), 2026);
    }

    #[test]
    fn summary_and_day_info_texts() {
        assert_eq!(
            heat_summary(2026, 53 * 3600 + 6 * 60 + 20),
            "За 2026 год: 53 ч 6 мин"
        );
        assert_eq!(heat_summary(2025, 45 * 60), "За 2025 год: 45 мин");
        assert_eq!(
            heat_day_info(Some(TODAY), 4800),
            "12 ноября 2026, чт: 1 ч 20 мин"
        );
        assert_eq!(
            heat_day_info(Some(TODAY), 0),
            "12 ноября 2026, чт: нет прослушиваний"
        );
        assert_eq!(heat_day_info(None, 0), "Наведите на день");
    }

    #[test]
    fn duration_texts() {
        assert_eq!(heat_duration(0), "0 мин");
        assert_eq!(heat_duration(59), "меньше минуты");
        assert_eq!(heat_duration(60), "1 мин");
        assert_eq!(heat_duration(3599), "59 мин");
        assert_eq!(heat_duration(3600), "1 ч 0 мин");
    }

    #[test]
    fn total_sums_drawn_days() {
        let days: BTreeMap<Ymd, u64> =
            BTreeMap::from([(TODAY, 100), (civil_from_days(day_n(TODAY) - 730), 5000)]);
        let grid = heat_grid(|day| days.get(&day).copied().unwrap_or(0), 2026, TODAY);
        assert_eq!(grid.total(), 100);
    }

    #[test]
    fn cell_lookup() {
        let grid = heat_grid(none, 2026, TODAY);
        let today = grid.cell_of(TODAY).copied().unwrap();
        assert_eq!(
            grid.cell_at(today.col, today.row).map(|c| c.day),
            Some(TODAY)
        );
        assert!(grid.cell_at(0, 0).is_none());
    }
}
