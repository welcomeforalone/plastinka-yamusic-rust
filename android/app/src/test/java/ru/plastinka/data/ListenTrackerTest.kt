package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.LocalDate

class ListenTrackerTest {
    private val day = LocalDate.of(2026, 11, 22)

    private fun on(): ListenTracker = ListenTracker().apply {
        setEnabled(true, 0, day)
        loaded(ListenStats())
        appOpen = true
    }

    @Test
    fun wholeSecondsMoveAndRemainderStays() {
        val t = on()
        t.sync(true, 0, day)
        t.sync(true, 2_700, day)
        assertEquals(2L, t.stats.days[day])
        assertEquals(2L, t.session)
        assertEquals(0L, t.snapshot().live(2_700))
        // Остаток 0,7 с не потерян: ещё 0,4 с дают третью секунду.
        t.sync(true, 3_100, day)
        assertEquals(3L, t.stats.days[day])
        // Остановка переносит целые секунды и сбрасывает отсчёт.
        t.sync(false, 4_200, day)
        assertEquals(4L, t.stats.days[day])
        assertNull(t.sinceMs)
        // Пока звука нет, ничего не копится.
        t.sync(false, 60_000, day)
        assertEquals(4L, t.session)
        assertTrue(t.dirty)
    }

    @Test
    fun nothingCountsWhenDisabledOrSubSecond() {
        val off = ListenTracker()
        off.sync(true, 0, day)
        off.sync(true, 5_000, day)
        assertTrue(off.stats.days.isEmpty())
        assertNull(off.sinceMs)

        val t = on()
        t.sync(true, 0, day)
        t.sync(false, 900, day)
        assertTrue("меньше секунды не пишем", t.stats.days.isEmpty())
        assertFalse(t.dirty)
    }

    @Test
    fun disablingMovesPendingSeconds() {
        val t = on()
        t.sync(true, 0, day)
        t.setEnabled(false, 3_500, day)
        assertEquals(3L, t.stats.days[day])
        assertNull(t.sinceMs)
        assertTrue(t.dirty)
        assertTrue(t.takeNow(3_500))
        assertFalse(t.takeNow(3_500))
    }

    @Test
    fun secondsBeforeLoadAreAddedToTheFile() {
        val t = ListenTracker()
        t.setEnabled(true, 0, day)
        t.appOpen = true
        t.sync(true, 0, day)
        t.sync(true, 5_000, day)
        assertFalse("до чтения не пишем", t.takeNow(5_000))
        // Серию до чтения не отмечаем.
        t.visit(day)
        assertEquals(0L, t.stats.streak.count)

        val disk = ListenStats(previousSession = 77, streak = Streak().visit(day.minusDays(1))).add(day, 100)
        t.loaded(disk)
        assertEquals(105L, t.stats.days[day])
        assertEquals(77L, t.stats.previousSession)
        t.visit(day)
        assertEquals(2L, t.stats.streak.count)
        assertTrue(t.dirty)
        // Идущее время продолжает копиться после чтения.
        t.sync(true, 6_000, day)
        assertEquals(106L, t.stats.days[day])
    }

    @Test
    fun longGapIsNotCounted() {
        val t = on()
        t.sync(true, 0, day)
        // Сон устройства: два часа между отметками не засчитываются.
        t.sync(true, 7_200_000, day)
        assertTrue(t.stats.days.isEmpty())
        assertEquals(0L, t.session)
        assertEquals(7_200_000L, t.sinceMs)
        t.sync(true, 7_203_000, day)
        assertEquals(3L, t.stats.days[day])
        // Ровно две минуты ещё считаются.
        t.sync(true, 7_203_000 + 120_000, day)
        assertEquals(123L, t.stats.days[day])
        // Чуть больше двух минут — уже нет.
        t.sync(true, 7_323_000 + 120_001, day)
        assertEquals(123L, t.stats.days[day])
    }

    @Test
    fun snapshotWritesSessionAsPrevious() {
        val t = on()
        t.loaded(ListenStats(previousSession = 50))
        assertEquals(50L, t.persistSnapshot().previousSession)
        t.sync(true, 0, day)
        t.sync(true, 9_000, day)
        assertEquals(9L, t.persistSnapshot().previousSession)
        // Показываемое значение остаётся прочитанным из файла.
        assertEquals(50L, t.stats.previousSession)
    }

    @Test
    fun savingIsThrottled() {
        val t = on()
        t.sync(true, 0, day)
        t.sync(true, 2_000, day)
        assertFalse(t.takeDue(29_000))
        assertTrue(t.takeDue(30_000))
        assertFalse("изменений нет", t.takeDue(61_000))
        t.sync(true, 31_000, day)
        assertFalse(t.takeDue(40_000))
        assertTrue(t.takeDue(60_000))
    }

    @Test
    fun closedAppDoesNotMarkTheStreak() {
        val t = on()
        t.appOpen = false
        t.visit(day)
        assertEquals(0L, t.stats.streak.count)
        t.appOpen = true
        t.visit(day)
        assertEquals(1L, t.stats.streak.count)
        // Плагин выключен — тоже нет.
        val off = ListenTracker().apply { loaded(ListenStats()); appOpen = true }
        off.visit(day)
        assertEquals(0L, off.stats.streak.count)
    }

    @Test
    fun resetKeepsStreakAndRestartsCounting() {
        val t = on()
        t.visit(day)
        t.loaded(t.stats.copy(previousSession = 40))
        t.sync(true, 0, day)
        t.sync(true, 5_500, day)
        t.reset(5_900, day)
        assertTrue(t.stats.days.isEmpty())
        assertEquals(0L, t.session)
        assertEquals(0L, t.stats.previousSession)
        assertEquals(1L, t.stats.streak.count)
        assertEquals(1L, t.stats.streak.best)
        assertTrue(t.dirty)
        // Звук продолжает идти: счёт с момента сброса.
        t.sync(true, 7_000, day)
        assertEquals(1L, t.stats.days[day])
        assertEquals(1L, t.session)
    }

    @Test
    fun viewIncludesLiveSeconds() {
        val t = on()
        // 2026-11-22 — воскресенье.
        t.loaded(ListenStats().add(LocalDate.of(2026, 11, 16), 100).add(day, 60))
        t.sync(true, 0, day)
        val view = t.snapshot().view(2_500, day)
        assertEquals(62L, view.totals.day)
        assertEquals(162L, view.totals.week)
        assertEquals(162L, view.totals.total)
        assertEquals(162L, view.week.total)
        assertEquals(6, view.todayIndex)
        assertEquals(listOf(100L, 0, 0, 0, 0, 0, 62), view.week.days)
        assertEquals(2L, view.session)
        assertEquals(0L, t.snapshot().view(0, day).session)
    }

    @Test
    fun viewShowsGivenStatsButKeepsOwnSessions() {
        val t = on()
        t.loaded(ListenStats(previousSession = 40).add(day, 60))
        t.sync(true, 0, day)
        val shown = ListenStats(previousSession = 40, streak = Streak(5, 9, day))
            .add(day, 460)
        val view = t.snapshot().view(2_500, day, shown)
        // Числа и серия — из показываемых данных плюс живые секунды; сессии — свои.
        assertEquals(462L, view.totals.day)
        assertEquals(5L, view.streak)
        assertEquals(9L, view.best)
        assertEquals(2L, view.session)
        assertEquals(40L, view.previous)
    }

    @Test
    fun revGrowsOnlyOnOwnChanges() {
        val t = on()
        val start = t.rev
        t.visit(day)
        val afterVisit = t.rev
        assertNotEquals(start, afterVisit)
        t.visit(day)
        assertEquals("повторная отметка ничего не меняет", afterVisit, t.rev)
        t.sync(true, 0, day)
        t.sync(true, 3_000, day)
        assertNotEquals(afterVisit, t.rev)
        val afterFold = t.rev
        t.reset(3_000, day)
        assertNotEquals(afterFold, t.rev)
        // Чужие дни: максимум по дню, версия растёт, только если что-то изменилось.
        val before = t.rev
        assertFalse(t.applyRestored(ListenStats()))
        assertEquals(before, t.rev)
        assertTrue(t.applyRestored(ListenStats().add(day, 50)))
        assertNotEquals(before, t.rev)
        assertEquals(50L, t.stats.days[day])
    }

    @Test
    fun failedSaveIsRetried() {
        val t = on()
        t.sync(true, 0, day)
        t.sync(true, 2_000, day)
        assertTrue(t.takeNow(2_000))
        assertFalse(t.takeNow(2_500))
        t.markSaveFailed()
        assertTrue(t.takeNow(3_000))
    }
}
