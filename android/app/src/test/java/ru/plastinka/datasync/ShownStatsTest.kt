package ru.plastinka.datasync

import org.junit.Assert.assertEquals
import org.junit.Test
import ru.plastinka.data.Streak

class ShownStatsTest {
    private val own = statsOf(d(2026, 12, 4) to 100).copy(streak = Streak(1, 1, d(2026, 12, 4)))
    private val other = device(OTHER_ID, "Ноутбук", d(2026, 12, 2) to 5, d(2026, 12, 3) to 5)
        .let { it.copy(stats = it.stats.copy(streak = Streak(2, 2, d(2026, 12, 3)))) }

    @Test
    fun ownWithoutOtherDevices() {
        assertEquals(own, shownStats(own, true, true, ID, emptyList()))
    }

    @Test
    fun sumWhenSyncOnAndOthersPresent() {
        val shown = shownStats(own, true, true, ID, listOf(other))
        assertEquals(3L, shown.streak.count)
        assertEquals(combine(own, ID, listOf(other)), shown)
    }

    @Test
    fun ownWhenSyncOff() {
        assertEquals(own, shownStats(own, true, false, ID, listOf(other)))
    }
}
