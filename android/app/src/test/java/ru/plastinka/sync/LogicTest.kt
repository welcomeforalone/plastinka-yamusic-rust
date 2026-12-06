package ru.plastinka.sync

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class ClockTest {
    @Test
    fun offsetFormula() {
        val c = ClockEstimator()
        assertNull(c.offsetMs)
        // rtt = 100, offset = 5050 - (1000 + 50) = 4000.
        c.addSample(1000, 5050, 1100)
        assertEquals(4000L, c.offsetMs)
        assertEquals(1050L, c.toLocal(5050))
    }

    @Test
    fun smallestRttWins() {
        val c = ClockEstimator()
        c.addSample(0, 1000, 400) // rtt 400, offset 800
        c.addSample(1000, 2010, 1020) // rtt 20, offset 1000
        c.addSample(2000, 3500, 2300) // rtt 300, offset 1350
        assertEquals(1000L, c.offsetMs)
    }

    @Test
    fun slowSamplesAreDropped() {
        val c = ClockEstimator()
        c.addSample(0, 5, 1001)
        assertNull(c.offsetMs)
        c.addSample(0, 5, -3)
        assertNull(c.offsetMs)
        c.addSample(0, 500, 1000)
        assertEquals(0L, c.offsetMs)
    }

    @Test
    fun onlyLastEightSamples() {
        val c = ClockEstimator()
        c.addSample(0, 11, 2) // rtt 2, offset 10: лучший, но самый старый
        repeat(8) { c.addSample(100L * (it + 1), 100L * (it + 1) + 500 + 5, 100L * (it + 1) + 10) } // rtt 10, offset 500
        assertEquals(500L, c.offsetMs)
    }

    @Test
    fun pingPongHelpers() {
        val a = ClockEstimator()
        val b = ClockEstimator()
        val ping = a.nextPing(100)
        val pong = b.answer(ping, 5_000)
        a.onPong(pong, 110)
        // rtt 10, offset = 5000 - (100 + 5) = 4895.
        assertEquals(4895L, a.offsetMs)
        assertEquals(1L, a.nextPing(200).n)
    }
}

class LogicTest {
    private val idA = "a".repeat(32)
    private val idB = "b".repeat(32)

    private fun st(by: String, rev: Long, track: Boolean, playing: Boolean, join: Boolean = false) =
        sampleState(rev = rev, by = by, track = if (track) sampleTrack() else null, playing = playing, initial = true, join = join)

    /** Обе стороны должны прийти к одному общему состоянию. */
    private fun choose(init: SyncState, resp: SyncState): InitialChoice {
        val fromI = SyncLogic.chooseInitial(init, resp, Role.Initiator)
        val fromR = SyncLogic.chooseInitial(resp, init, Role.Responder)
        // Local у инициатора = Remote у ответчика и наоборот.
        val expected = when (fromI) {
            InitialChoice.Local -> InitialChoice.Remote
            InitialChoice.Remote -> InitialChoice.Local
            InitialChoice.None -> InitialChoice.None
        }
        assertEquals(expected, fromR)
        return fromI
    }

    @Test
    fun rule1OnlyOneHasTrack() {
        assertEquals(InitialChoice.Local, choose(st(idA, 1, true, false), st(idB, 9, false, false)))
        assertEquals(InitialChoice.Remote, choose(st(idA, 9, false, false), st(idB, 1, true, false)))
    }

    @Test
    fun rule2OnlyOnePlaying() {
        assertEquals(InitialChoice.Remote, choose(st(idA, 9, true, false), st(idB, 1, true, true)))
        assertEquals(InitialChoice.Local, choose(st(idA, 1, true, true), st(idB, 9, true, false)))
    }

    @Test
    fun rule3JoinTakesResponder() {
        // Инициатор нажал «Подключить»: побеждает ответчик, даже если у инициатора rev больше.
        assertEquals(InitialChoice.Remote, choose(st(idA, 99, true, true, join = true), st(idB, 1, true, true)))
    }

    @Test
    fun rule4LargerRevThenBy() {
        assertEquals(InitialChoice.Local, choose(st(idA, 5, true, true), st(idB, 4, true, true)))
        assertEquals(InitialChoice.Remote, choose(st(idA, 4, true, true), st(idB, 5, true, true)))
        // rev равны — больше строка by.
        assertEquals(InitialChoice.Remote, choose(st(idA, 5, true, true), st(idB, 5, true, true)))
        assertEquals(InitialChoice.Local, choose(st(idB, 5, true, true), st(idA, 5, true, true)))
    }

    @Test
    fun rule5NoTracks() {
        assertEquals(InitialChoice.None, choose(st(idA, 1, false, false), st(idB, 2, false, false)))
    }

    @Test
    fun revOrderingAndCounter() {
        assertTrue(Rev(2, "a") > Rev(1, "z"))
        assertTrue(Rev(1, "b") > Rev(1, "a"))
        val c = RevCounter(idA, 3)
        assertEquals(Rev(4, idA), c.next())
        c.observe(10)
        assertEquals(10L, c.current)
        c.observe(5)
        assertEquals(10L, c.current)
        assertEquals(Rev(11, idA), c.next())
        assertTrue(c.isNewer(Rev(1, "a"), null))
        assertFalse(c.isNewer(Rev(1, "a"), Rev(1, "a")))
        assertTrue(c.isNewer(Rev(1, "b"), Rev(1, "a")))
    }

    @Test
    fun positionNow() {
        // Играет: позиция + прошедшее. at собеседника 5000 = наши 1000 (offset 4000), сейчас 1500.
        assertEquals(10_500L, SyncLogic.positionNow(10_000, 5000, true, 4000, 1500))
        assertEquals(10_520L, SyncLogic.positionNow(10_000, 5000, true, 4000, 1500, delayMs = 20))
        assertEquals(10_000L, SyncLogic.positionNow(10_000, 5000, false, 4000, 1500))
        assertEquals(10_000L, SyncLogic.positionNow(10_000, 5000, true, null, 1500))
        assertEquals(0L, SyncLogic.positionNow(100, 5000, false, 0, 0, delayMs = -500))
    }

    @Test
    fun seekThreshold() {
        assertFalse(SyncLogic.needsSeek(1000, 1120))
        assertTrue(SyncLogic.needsSeek(1000, 1121))
        assertTrue(SyncLogic.needsSeek(1121, 1000))
    }

    private val speedEps = 0.0001f

    private fun assertSpeed(expected: Float, d: TickDecision) {
        val v = (d as? TickDecision.Speed)?.value
        assertTrue(v != null && kotlin.math.abs(v - expected) < speedEps, "ожидали скорость $expected, получили $d")
    }

    /** Три `tick` подряд с одним расхождением, каждый через секунду, начиная с [from]. */
    private fun ticks3(f: FollowerSync, drift: Long, from: Long): TickDecision {
        f.onTick(drift, from, false)
        f.onTick(drift, from + 1_000, false)
        return f.onTick(drift, from + 2_000, false)
    }

    @Test
    fun speedFollowsDriftSignAndLimits() {
        // Впереди на 300 — медленнее, позади — быстрее.
        assertTrue(FollowerSync.speedFor(300) < 1f)
        assertTrue(FollowerSync.speedFor(-300) > 1f)
        assertEquals(0.985f, FollowerSync.speedFor(300), speedEps)
        // Предел 0,96 / 1,04.
        assertEquals(0.96f, FollowerSync.speedFor(5_000), speedEps)
        assertEquals(1.04f, FollowerSync.speedFor(-5_000), speedEps)
        // Минимум отклонения 0,01, пока идёт подстройка.
        assertEquals(0.99f, FollowerSync.speedFor(100), speedEps)
        assertEquals(1.01f, FollowerSync.speedFor(-100), speedEps)
    }

    @Test
    fun hysteresisStartsAt250AndEndsBelow60() {
        val f = FollowerSync()
        f.noteAligned(0)
        // 200 мс — внутри мёртвой зоны: скорость 1,0.
        assertSpeed(1f, ticks3(f, 200, 2_000))
        // 300 мс — подстройка началась.
        assertSpeed(0.985f, ticks3(f, 300, 5_000))
        // Дальше она держится, пока не меньше 60 мс (100 мс ещё подстраиваем).
        assertSpeed(0.99f, ticks3(f, 100, 8_000))
        assertSpeed(1f, ticks3(f, 40, 11_000))
        // И снова не начинается внутри зоны.
        assertSpeed(1f, ticks3(f, 200, 14_000))
    }

    @Test
    fun medianDropsSingleOutlier() {
        val f = FollowerSync()
        assertEquals(TickDecision.Keep, f.onTick(10, 0, false))
        assertEquals(TickDecision.Keep, f.onTick(4_000, 1_000, false))
        // Выброс 4 с не двигает медиану: перемотки нет, скорость 1,0.
        assertSpeed(1f, f.onTick(20, 2_000, false))
    }

    @Test
    fun hardDriftAlignsOnceThenSpeedAtLimit() {
        val f = FollowerSync()
        assertEquals(TickDecision.Align, ticks3(f, 3_000, 0))
        // Сразу после выравнивания: 1,5 с без выборок, потом снова три `tick`; но рано (< 20 с).
        assertEquals(TickDecision.Keep, f.onTick(3_000, 1_000, false))
        assertSpeed(0.96f, ticks3(f, 3_000, 5_000))
        // Спустя 20 с с прошлого выравнивания — можно снова.
        assertEquals(TickDecision.Align, f.onTick(3_000, 22_000, false))
        // Отставание (минус) работает так же.
        val g = FollowerSync()
        assertEquals(TickDecision.Align, ticks3(g, -3_000, 0))
    }

    @Test
    fun bufferingAndSettleTimeGiveNoSamples() {
        val f = FollowerSync()
        f.noteAligned(1_000)
        // 1,5 с после выравнивания выборок нет.
        assertEquals(TickDecision.Keep, f.onTick(3_000, 1_500, false))
        assertEquals(TickDecision.Keep, f.onTick(3_000, 2_400, false))
        // Буферизация сбрасывает накопленное: после неё снова нужны три выборки.
        f.onTick(3_000, 3_000, false)
        f.onTick(3_000, 4_000, false)
        assertEquals(TickDecision.Keep, f.onTick(3_000, 5_000, true))
        assertEquals(TickDecision.Keep, f.onTick(3_000, 6_000, false))
        assertEquals(TickDecision.Keep, f.onTick(3_000, 7_000, false))
        assertEquals(TickDecision.Align, f.onTick(3_000, 8_000, false))
    }

    @Test
    fun stateDriftSetsSpeedAtOnce() {
        val f = FollowerSync()
        assertEquals(0.985f, f.speedNow(300), speedEps)
        assertEquals(1f, FollowerSync().speedNow(200), speedEps)
    }

    @Test
    fun readyAfterStartWaitsOrRetriesOrPlaysNow() {
        val f = FollowerSync()
        assertEquals(1_500L, f.startLeadMs)
        assertEquals(400L, f.seekLeadMs)
        // Запас остался: ждём.
        assertEquals(ReadyAction.PlayAfter(700), f.decideReady(FollowerSync.Kind.Start, 700, 0))
        assertEquals(ReadyAction.PlayAfter(0), f.decideReady(FollowerSync.Kind.Start, 0, 0))
        // Не хватило: запас растёт на недостачу, два повтора, потом сразу.
        assertEquals(ReadyAction.Retry, f.decideReady(FollowerSync.Kind.Start, -300, 0))
        assertEquals(1_800L, f.startLeadMs)
        assertEquals(ReadyAction.Retry, f.decideReady(FollowerSync.Kind.Start, -200, 1))
        assertEquals(2_000L, f.startLeadMs)
        assertEquals(ReadyAction.PlayNow, f.decideReady(FollowerSync.Kind.Start, -100, 2))
        assertEquals(2_000L, f.startLeadMs)
        // Запас перемотки живёт отдельно.
        assertEquals(400L, f.seekLeadMs)
    }

    @Test
    fun leadFollowsPrepareTimeAndIsClamped() {
        val f = FollowerSync()
        // p = 1000: цель 1,3·1000 + 250 = 1550; (1500 + 1550) / 2 = 1525.
        f.noteLead(FollowerSync.Kind.Start, 1_000)
        assertEquals(1_525L, f.startLeadMs)
        // p = 200: цель 510; (400 + 510) / 2 = 455.
        f.noteLead(FollowerSync.Kind.Seek, 200)
        assertEquals(455L, f.seekLeadMs)
        repeat(20) { f.noteLead(FollowerSync.Kind.Start, 100_000) }
        assertEquals(FollowerSync.START_LEAD_MAX_MS, f.startLeadMs)
        repeat(20) { f.noteLead(FollowerSync.Kind.Start, 0) }
        assertEquals(FollowerSync.START_LEAD_MIN_MS, f.startLeadMs)
        repeat(20) { f.noteLead(FollowerSync.Kind.Seek, 0) }
        // Мгновенная подготовка даёт цель 250 мс: запас сходится к ней (выше минимума 150).
        assertEquals(250L, f.seekLeadMs)
    }

    @Test
    fun ruleRestoredOwnerKeepsMaster() {
        // Связь восстановилась: оба называют ведущим A. Побеждает A, даже если у B rev больше и играет только B.
        val a = sampleState(rev = 1, by = idA, track = sampleTrack(), playing = false, initial = true)
        val b = sampleState(rev = 9, by = idB, track = sampleTrack("b"), playing = true, initial = true).copy(owner = idA)
        assertEquals(InitialChoice.Local, SyncLogic.chooseInitial(a, b, Role.Initiator))
        assertEquals(InitialChoice.Remote, SyncLogic.chooseInitial(b, a, Role.Responder))
        // Ведущий B — наоборот.
        val b2 = b.copy(owner = idB)
        val a2 = a.copy(owner = idB)
        assertEquals(InitialChoice.Remote, SyncLogic.chooseInitial(a2, b2, Role.Initiator))
        assertEquals(InitialChoice.Local, SyncLogic.chooseInitial(b2, a2, Role.Responder))
        // Общий владелец — не из сторон: правило не действует (дальше по остальным).
        val a3 = a.copy(owner = "x".repeat(32))
        val b3 = b.copy(owner = "x".repeat(32))
        assertEquals(InitialChoice.Remote, SyncLogic.chooseInitial(a3, b3, Role.Initiator))
        // «Трек только у одной» важнее.
        val none = b.copy(owner = idA, track = null)
        assertEquals(InitialChoice.Local, SyncLogic.chooseInitial(a, none, Role.Initiator))
    }
}
