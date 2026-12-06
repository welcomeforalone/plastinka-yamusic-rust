package ru.plastinka.data

import java.time.LocalDate

/**
 * Карта прослушиваний «как на GitHub» за год: клетка — день, столбец — неделя
 * (с понедельника), строки 0..6 — Пн..Вс. Только логика, без Compose; те же
 * правила, что у десктопа.
 */

/**
 * Нарисованный день: столбец, строка, секунды и уровень 0..4. [future] — день
 * после сегодняшнего: пустая бледная клетка, не выбирается, в пороги и итог не входит.
 */
data class HeatCell(
    val date: LocalDate,
    val col: Int,
    val row: Int,
    val secs: Long,
    val level: Int,
    val future: Boolean = false,
)

/** Подпись месяца над столбцом. */
data class HeatMonthLabel(val col: Int, val text: String)

data class HeatGrid(val columns: Int, val cells: List<HeatCell>, val labels: List<HeatMonthLabel>) {
    /** Секунды прошедших дней года. */
    val total: Long get() = cells.fold(0L) { acc, cell -> if (cell.future) acc else satAdd(acc, cell.secs) }
}

private val MONTH_SHORT = listOf("янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек")
private val MONTH_GENITIVE = listOf(
    "января", "февраля", "марта", "апреля", "мая", "июня",
    "июля", "августа", "сентября", "октября", "ноября", "декабря",
)
private val WEEKDAY_SHORT = listOf("пн", "вт", "ср", "чт", "пт", "сб", "вс")

/** Подписи строк слева: строки 0, 2, 4. */
val HEAT_ROW_LABELS: List<Pair<Int, String>> = listOf(0 to "Пн", 2 to "Ср", 4 to "Пт")

/** Наименьшее число столбцов до следующей подписи, при котором подпись первого столбца не налезает. */
private const val MIN_LABEL_GAP = 3

/**
 * Сетка года [year] на день [today] по секундам [days]: столбцы от понедельника
 * на или до 1 января до воскресенья на или после 31 декабря (53 или 54).
 * Дни вне года не рисуются; дни после [today] помечены [HeatCell.future].
 */
fun heatGrid(days: Map<LocalDate, Long>, year: Int, today: LocalDate): HeatGrid {
    val jan1 = LocalDate.of(year, 1, 1)
    val dec31 = LocalDate.of(year, 12, 31)
    val start = jan1.minusDays(weekdayIndex(jan1))
    val end = dec31.plusDays(6 - weekdayIndex(dec31))
    val columns = ((end.toEpochDay() - start.toEpochDay()) / 7).toInt() + 1
    val secsOf = { date: LocalDate -> (days[date] ?: 0L).coerceAtLeast(0L) }
    val drawn = ArrayList<LocalDate>()
    var day = jan1
    while (day <= dec31) {
        drawn += day
        day = day.plusDays(1)
    }
    val thresholds = heatThresholds(drawn.filter { it <= today }.map(secsOf))
    val cells = drawn.map { date ->
        val offset = date.toEpochDay() - start.toEpochDay()
        val future = date > today
        val secs = if (future) 0L else secsOf(date)
        HeatCell(date, (offset / 7).toInt(), (offset % 7).toInt(), secs, heatLevel(secs, thresholds), future)
    }
    return HeatGrid(columns, cells, monthLabels(cells))
}

/** Пороги q1, q2, q3 по ненулевым значениям; без ненулевых — пусто. */
fun heatThresholds(values: List<Long>): List<Long> {
    val v = values.filter { it > 0 }.sorted()
    val n = v.size
    if (n == 0) return emptyList()
    return listOf(1, 2, 3).map { v.getOrElse(n * it / 4) { v.last() } }
}

/** Уровень 0..4: ноль секунд — 0, иначе 1 + число порогов строго меньше значения. */
fun heatLevel(secs: Long, thresholds: List<Long>): Int =
    if (secs <= 0) 0 else 1 + thresholds.count { it < secs }

/** Подписи месяцев: столбец с 1-м числом месяца; первый столбец — если не налезает на следующую подпись. */
private fun monthLabels(cells: List<HeatCell>): List<HeatMonthLabel> {
    val labels = ArrayList<HeatMonthLabel>()
    val seen = HashSet<Int>()
    for (cell in cells) {
        if (cell.date.dayOfMonth == 1 && seen.add(cell.col)) {
            labels += HeatMonthLabel(cell.col, MONTH_SHORT.getOrElse(cell.date.monthValue - 1) { "" })
        }
    }
    val firstCell = cells.firstOrNull() ?: return labels
    if (labels.firstOrNull()?.col != firstCell.col) {
        val next = labels.firstOrNull()?.col
        if (next == null || next >= MIN_LABEL_GAP) {
            labels.add(0, HeatMonthLabel(0, MONTH_SHORT.getOrElse(firstCell.date.monthValue - 1) { "" }))
        }
    }
    return labels
}

/**
 * Годы с данными: от текущего до года самого раннего ненулевого дня, по убыванию.
 * Без данных — только текущий.
 */
fun heatYears(days: Map<LocalDate, Long>, today: LocalDate): List<Int> {
    val earliest = days.filter { it.value > 0 }.keys.minOrNull()?.year ?: return listOf(today.year)
    return (today.year downTo minOf(earliest, today.year)).toList()
}

/** Длительность «120 ч 30 мин», «45 мин»; меньше минуты — «меньше минуты», ноль — «0 мин». */
fun heatDuration(secs: Long): String {
    val minutes = secs / 60
    val hours = minutes / 60
    return when {
        hours > 0 -> "$hours ч ${minutes % 60} мин"
        minutes > 0 -> "$minutes мин"
        secs > 0 -> "меньше минуты"
        else -> "0 мин"
    }
}

/** Итог над картой: «За 2026 год: …». */
fun heatSummary(year: Int, total: Long): String = "За $year год: ${heatDuration(total)}"

/** Строка сведений о выбранном дне; без выбора — подсказка. */
fun heatDayInfo(date: LocalDate?, secs: Long): String {
    if (date == null) return "Нажмите на день"
    val month = MONTH_GENITIVE.getOrElse(date.monthValue - 1) { "" }
    val weekday = WEEKDAY_SHORT.getOrElse(date.dayOfWeek.value - 1) { "" }
    val text = if (secs > 0) heatDuration(secs) else "нет прослушиваний"
    return "${date.dayOfMonth} $month ${date.year}, $weekday: $text"
}
