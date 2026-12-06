package ru.plastinka.datasync

import org.junit.Assert.assertEquals
import org.junit.Test
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Streak

class CombineTest {
    @Test
    fun secondsAreSummedPerDay() {
        val local = statsOf(d(2026, 12, 3) to 100, d(2026, 12, 4) to 50)
        val other = device(OTHER_ID, "Ноутбук", d(2026, 12, 4) to 70, d(2026, 12, 5) to 5)
        val third = device(THIRD_ID, "Телефон", d(2026, 12, 4) to 1)
        val all = combine(local, ID, listOf(other, third))
        assertEquals(100L, all.days[d(2026, 12, 3)])
        assertEquals(121L, all.days[d(2026, 12, 4)])
        assertEquals(5L, all.days[d(2026, 12, 5)])
    }

    @Test
    fun ownRecordInTheBaseIsNotCountedTwice() {
        val local = statsOf(d(2026, 12, 4) to 100)
        val stale = device(ID, "Это устройство", d(2026, 12, 4) to 60)
        val staleWithStreak = stale.copy(stats = stale.stats.copy(streak = Streak(30, 30, d(2026, 12, 4))))
        val all = combine(local, ID, listOf(staleWithStreak))
        assertEquals(100L, all.days[d(2026, 12, 4)])
        // Рекорд чужой копии (30) не учитывается: серия — один день.
        assertEquals(1L, all.streak.best)
        assertEquals(1L, all.streak.count)
    }

    @Test
    fun streaksOfOverlappingDevicesJoin() {
        val local = statsOf(d(2026, 12, 1) to 10, d(2026, 12, 2) to 10, d(2026, 12, 3) to 10)
            .copy(streak = Streak(3, 3, d(2026, 12, 3)))
        val other = device(OTHER_ID, "Ноутбук", d(2026, 12, 3) to 5, d(2026, 12, 4) to 5, d(2026, 12, 5) to 5)
        val withStreak = other.copy(stats = other.stats.copy(streak = Streak(3, 8, d(2026, 12, 5))))
        val all = combine(local, ID, listOf(withStreak))
        assertEquals(5L, all.streak.count)
        assertEquals(d(2026, 12, 5), all.streak.last)
        assertEquals(8L, all.streak.best)
    }

    @Test
    fun gapBreaksStreakAndBestIsKept() {
        val local = statsOf(d(2026, 12, 4) to 10).copy(streak = Streak(1, 12, d(2026, 12, 4)))
        val other = device(OTHER_ID, "Ноутбук", d(2026, 12, 1) to 10)
        val all = combine(local, ID, listOf(other))
        assertEquals(1L, all.streak.count)
        assertEquals(d(2026, 12, 4), all.streak.last)
        assertEquals(12L, all.streak.best)
    }

    @Test
    fun streakSegmentCountsEvenWithoutDays() {
        val other = device(OTHER_ID, "Ноутбук")
        val withStreak = other.copy(stats = other.stats.copy(streak = Streak(4, 4, d(2026, 12, 4))))
        val all = combine(ListenStats(), ID, listOf(withStreak))
        assertEquals(4L, all.streak.count)
        assertEquals(d(2026, 12, 4), all.streak.last)
    }

    @Test
    fun nothingGivesEmptyAndLocalIsUnchanged() {
        val local = ListenStats(previousSession = 77)
        assertEquals(local, combine(local, ID, emptyList()))
        val before = local.copy()
        combine(local, ID, listOf(device(OTHER_ID, "Н", d(2026, 1, 1) to 1)))
        assertEquals(before, local)
        // «Прошлая сессия» всегда своя.
        assertEquals(77L, combine(local, ID, listOf(device(OTHER_ID, "Н", d(2026, 1, 1) to 1))).previousSession)
    }

    @Test
    fun hugeStreakCountDoesNotHang() {
        val other = device(OTHER_ID, "Н")
        val huge = other.copy(stats = other.stats.copy(streak = Streak(Long.MAX_VALUE, Long.MAX_VALUE, d(2026, 12, 4))))
        val all = combine(ListenStats(), ID, listOf(huge))
        assertEquals(true, all.streak.count > 0)
    }
}
