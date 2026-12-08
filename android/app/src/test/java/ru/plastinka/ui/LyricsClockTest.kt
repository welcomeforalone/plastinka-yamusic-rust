package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.LyricLine

class LyricsClockTest {
    private val lines = listOf(LyricLine(1000, "a"), LyricLine(3000, "b"), LyricLine(5000, "c"))

    @Test
    fun playingPositionAdvancesWithLead() {
        val a = LyricsAnchor(positionMs = 2000, atMs = 10_000, playing = true)
        assertEquals(2000 + LEAD_MS, positionAt(a, 10_000))
        assertEquals(2000 + 500 + LEAD_MS, positionAt(a, 10_500))
        // Часы назад (не должно быть) не отматывают позицию.
        assertEquals(2000 + LEAD_MS, positionAt(a, 9_000))
    }

    @Test
    fun pausedPositionStandsWithoutLead() {
        val a = LyricsAnchor(positionMs = 2000, atMs = 10_000, playing = false)
        assertEquals(2000L, positionAt(a, 10_000))
        assertEquals(2000L, positionAt(a, 99_000))
    }

    @Test
    fun untilNext() {
        assertEquals(1000L, untilNextMs(lines, 0))
        assertEquals(400L, untilNextMs(lines, 600))
        // Ровно на метке: следующая строка, а не эта.
        assertEquals(2000L, untilNextMs(lines, 1000))
        assertEquals(1L, untilNextMs(lines, 4999))
        assertNull(untilNextMs(lines, 5000))
        assertNull(untilNextMs(lines, 9000))
        assertNull(untilNextMs(emptyList(), 0))
    }

    @Test
    fun activeLineLightsEarlierByLead() {
        // Метка 3000: за 180 мс до неё уже горит строка «b», на паузе — ещё «a».
        // Прошло 100 мс от якоря 2720: 2720 + 100 + 180 = 3000 — «b» горит ровно на метке.
        assertEquals(1, activeAt(lines, LyricsAnchor(2720, 0, true), 100))
        assertEquals(0, activeAt(lines, LyricsAnchor(2720, 0, true), 99))
        assertEquals(1, activeAt(lines, LyricsAnchor(2820, 0, true), 0))
        assertEquals(0, activeAt(lines, LyricsAnchor(2819, 0, true), 0))
        assertEquals(0, activeAt(lines, LyricsAnchor(2820, 0, false), 0))
        // До первой метки строки нет.
        assertEquals(-1, activeAt(lines, LyricsAnchor(0, 0, false), 0))
        assertEquals(-1, activeAt(lines, LyricsAnchor(819, 0, true), 0))
        assertEquals(0, activeAt(lines, LyricsAnchor(820, 0, true), 0))
    }

    @Test
    fun anchorIsRefreshedOnlyOnChangeOrDrift() {
        val a = LyricsAnchor(2000, 10_000, true)
        // Позиция идёт по прогнозу: якорь не трогаем.
        assertFalse(anchorStale(a, 10_200, 2200, true))
        assertFalse(anchorStale(a, 10_200, 2250, true))
        // Перемотка или срыв буфера.
        assertTrue(anchorStale(a, 10_200, 2300, true))
        assertTrue(anchorStale(a, 10_200, 9000, true))
        assertTrue(anchorStale(a, 10_200, 2100, true))
        // Смена «играет».
        assertTrue(anchorStale(a, 10_200, 2200, false))
        val paused = LyricsAnchor(2000, 10_000, false)
        assertFalse(anchorStale(paused, 20_000, 2000, false))
        assertTrue(anchorStale(paused, 20_000, 2100, false))
        assertTrue(anchorStale(paused, 20_000, 2000, true))
    }
}
