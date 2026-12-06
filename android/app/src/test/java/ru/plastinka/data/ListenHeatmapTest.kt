package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.DayOfWeek
import java.time.LocalDate

class ListenHeatmapTest {
    // Четверг, 12 ноября 2026.
    private val today = LocalDate.of(2026, 11, 12)

    @Test
    fun yearGridStartsOnMondayAndEndsOnSunday() {
        // 2026: 1 января — четверг, 31 декабря — четверг.
        val g26 = heatGrid(emptyMap(), 2026, today)
        assertEquals(53, g26.columns)
        assertEquals(LocalDate.of(2026, 1, 1), g26.cells.first().date)
        assertEquals(0, g26.cells.first().col)
        assertEquals(3, g26.cells.first().row)
        assertEquals(LocalDate.of(2026, 12, 31), g26.cells.last().date)
        assertEquals(52, g26.cells.last().col)
        assertEquals(3, g26.cells.last().row)
        assertEquals(365, g26.cells.size)
        // 2024 (високосный): 1 января — понедельник, 31 декабря — вторник.
        val g24 = heatGrid(emptyMap(), 2024, today)
        assertEquals(53, g24.columns)
        assertEquals(0, g24.cells.first().row)
        assertEquals(366, g24.cells.size)
        assertEquals(1, g24.cells.last().row)
        // 2012 (високосный): 1 января — воскресенье, 31 декабря — понедельник: 54 столбца.
        assertEquals(54, heatGrid(emptyMap(), 2012, today).columns)
    }

    @Test
    fun futureDaysAreMarkedAndExcluded() {
        val days = mapOf(
            LocalDate.of(2026, 1, 5) to 100L,
            today to 200L,
            today.plusDays(1) to 99_999L,
        )
        val grid = heatGrid(days, 2026, today)
        assertTrue(grid.cells.filter { it.date > today }.all { it.future && it.secs == 0L && it.level == 0 })
        assertTrue(grid.cells.filter { it.date <= today }.none { it.future })
        // Итог и пороги без будущего: 100 → 1, 200 → 2.
        assertEquals(300L, grid.total)
        assertEquals(1, grid.cells.first { it.date == LocalDate.of(2026, 1, 5) }.level)
        assertEquals(2, grid.cells.first { it.date == today }.level)
        // Прошлый год целиком прошедший.
        assertTrue(heatGrid(days, 2025, today).cells.none { it.future })
    }

    @Test
    fun levelsFollowQuartiles() {
        val values = listOf(60L, 120, 180, 240, 300, 360, 420, 480)
        val t = heatThresholds(values)
        assertEquals(listOf(180L, 300L, 420L), t)
        assertEquals(listOf(1, 1, 1, 2, 2, 3, 3, 4), values.map { heatLevel(it, t) })
        assertEquals(0, heatLevel(0, t))
    }

    @Test
    fun levelEdgeCases() {
        assertEquals(emptyList<Long>(), heatThresholds(listOf(0, 0)))
        assertEquals(0, heatLevel(0, heatThresholds(listOf(0, 0))))
        // Один ненулевой: все пороги равны ему, уровень 1.
        val one = heatThresholds(listOf(0, 500))
        assertEquals(listOf(500L, 500L, 500L), one)
        assertEquals(1, heatLevel(500, one))
        // Одинаковые значения — уровень 1.
        val same = heatThresholds(listOf(100, 100, 100, 100))
        assertEquals(1, heatLevel(100, same))
    }

    @Test
    fun levelsComeFromShownYearOnly() {
        val days = mapOf(today to 100L, today.minusDays(1) to 200L, LocalDate.of(2020, 1, 1) to 99_999L)
        val cells = heatGrid(days, 2026, today).cells.filter { it.secs > 0 }
        assertEquals(listOf(2, 1), cells.sortedBy { it.date }.map { it.level })
    }

    @Test
    fun monthLabels() {
        val grid = heatGrid(emptyMap(), 2026, today)
        assertEquals(HeatMonthLabel(0, "янв"), grid.labels.first())
        assertEquals(12, grid.labels.size)
        assertEquals(1, grid.labels.count { it.col == 0 })
        // 1 февраля 2026 — воскресенье, столбец 4 (с 29 декабря).
        assertEquals(HeatMonthLabel(4, "фев"), grid.labels[1])
        assertEquals("дек", grid.labels.last().text)
    }

    @Test
    fun yearsList() {
        val days = mapOf(
            LocalDate.of(2024, 3, 1) to 10L,
            LocalDate.of(2022, 5, 5) to 0L,
            LocalDate.of(2026, 1, 1) to 5L,
        )
        assertEquals(listOf(2026, 2025, 2024), heatYears(days, today))
        // Один год — список из одного (карточка скрывает кнопки).
        assertEquals(listOf(2026), heatYears(mapOf(today to 0L), today))
        assertEquals(listOf(2026), heatYears(mapOf(LocalDate.of(2026, 2, 1) to 5L), today))
        assertEquals(listOf(2026, 2025), heatYears(mapOf(LocalDate.of(2025, 2, 1) to 5L), today))
    }

    @Test
    fun summaryAndDayInfoTexts() {
        assertEquals("За 2026 год: 53 ч 6 мин", heatSummary(2026, 53 * 3600L + 6 * 60 + 20))
        assertEquals("За 2025 год: 45 мин", heatSummary(2025, 45 * 60L))
        assertEquals("12 ноября 2026, чт: 1 ч 20 мин", heatDayInfo(today, 4800))
        assertEquals("12 ноября 2026, чт: нет прослушиваний", heatDayInfo(today, 0))
        assertEquals("Нажмите на день", heatDayInfo(null, 0))
    }
}
