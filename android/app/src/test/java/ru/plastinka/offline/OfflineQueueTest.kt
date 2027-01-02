package ru.plastinka.offline

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.AudioQuality
import ru.plastinka.data.Track

class OfflineQueueTest {
    private var now = 1_000_000L
    private val queue = OfflineQueue { now }
    private val wifi = Conditions(paused = false, wifiOnly = true, online = true, unmetered = true)
    private val mobile = wifi.copy(unmetered = false)

    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, 60_000, true, null)

    private val likes = listOf("a", "b", "c", "d").map(::track)

    private fun input(
        index: OfflineIndex = OfflineIndex(),
        cap: Long = 100_000_000,
        signedIn: Boolean = true,
        likesOn: Boolean = true,
    ) = QueueInput(
        index,
        likes,
        OfflineSettings(likes = likesOn, likesLimit = 0, capBytes = cap),
        AudioQuality.Normal,
        signedIn,
        null,
    )

    private fun ids(plan: QueuePlan) = plan.start.map { it.id }

    private fun manual(vararg ids: String) =
        OfflineIndex(wanted = ids.associateWith { Wanted(it, setOf(Reason.Manual), track(it)) })

    @Test
    fun twoAtOnceInOrderManualFirst() {
        val first = queue.plan(input(manual("m")), wifi)
        assertEquals(listOf("m", "a"), ids(first))
        assertEquals(5, first.queued)
        assertTrue(queue.plan(input(manual("m")), wifi).start.isEmpty())
        queue.finish(first.start.last(), DownloadResult.Saved)
        // Сохранённый уже в индексе, поэтому дальше следующий.
        val saved = OfflineIndex(mapOf("a" to OfflineEntry("a", setOf(Reason.Like), 10)), manual("m").wanted)
        assertEquals(listOf("b"), ids(queue.plan(input(saved), wifi)))
    }

    @Test
    fun nothingWithoutPlusAndNothingOnPauseOrMobile() {
        assertEquals(QueuePlan(), queue.plan(input(manual("m"), signedIn = false), wifi))
        assertTrue(queue.plan(input(), wifi.copy(paused = true)).start.isEmpty())
        assertTrue(queue.plan(input(), wifi.copy(online = false)).start.isEmpty())
        assertEquals(OfflineBlock.Wifi, queue.block(mobile))
        assertEquals(listOf("a", "b"), ids(queue.plan(input(), mobile.copy(wifiOnly = false))))
    }

    @Test
    fun lostWifiCancelsAndReturnContinues() {
        queue.plan(input(), wifi)
        val lost = queue.plan(input(), mobile)
        assertTrue(lost.cancelAll)
        assertTrue(queue.running.isEmpty())
        queue.resetHolds()
        assertEquals(listOf("a", "b"), ids(queue.plan(input(), wifi)))
    }

    @Test
    fun stopsAtTheLimitAndDoesNotPromiseMore() {
        val size = estimateBytes(60_000, AudioQuality.Normal)
        val full = OfflineIndex(mapOf("a" to OfflineEntry("a", setOf(Reason.Like), size, likeRank = 0)))
        val plan = queue.plan(input(full, cap = size), wifi)
        assertTrue(plan.start.isEmpty())
        assertTrue(queue.full)
        assertEquals(0, plan.queued)
    }

    @Test
    fun manualWithoutRoomIsDropped() {
        val plan = queue.plan(input(manual("m"), cap = 1, likesOn = false), wifi)
        assertEquals(listOf("m"), plan.noRoom.map { it.id })
        assertTrue(plan.start.isEmpty())
        assertEquals(0, plan.queued)
        assertTrue(queue.plan(input(manual("m"), likesOn = false), wifi).start.isEmpty())
    }

    @Test
    fun noRoomAfterDownloadLowersTheFloor() {
        val plan = queue.plan(input(), wifi)
        val second = plan.start.last()
        queue.finish(second, DownloadResult.NoRoom)
        // Всё, что не важнее, уже не качаем.
        assertTrue(queue.plan(input(), wifi).start.isEmpty())
        queue.roomChanged()
        assertEquals(listOf("c"), ids(queue.plan(input(), wifi)))
    }

    @Test
    fun secondFailureSkipsTheTrack() {
        val first = queue.plan(input(), wifi).start.first()
        assertNull(queue.finish(first, DownloadResult.Failed("нет связи")).pauseMs)
        assertEquals(listOf("a"), ids(queue.plan(input(), wifi)))
        queue.finish(first, DownloadResult.Failed("нет связи"))
        assertEquals(listOf("c"), ids(queue.plan(input(), wifi)))
    }

    @Test
    fun seriesOfFailuresAndTooManyRequestsPauseLonger() {
        val start = queue.plan(input(), wifi).start
        val (a, b) = start
        assertNull(queue.finish(a, DownloadResult.Failed("x")).pauseMs)
        assertNull(queue.finish(b, DownloadResult.Failed("x")).pauseMs)
        assertEquals(30_000L, queue.finish(a, DownloadResult.Failed("x")).pauseMs)
        assertEquals(OfflineBlock.Backoff, queue.block(wifi))
        assertTrue(queue.plan(input(), wifi).cancelAll)
        now += 30_000
        queue.resume()
        assertNull(queue.block(wifi))
        val again = queue.plan(input(), wifi).start.first()
        assertEquals(60_000L, queue.finish(again, DownloadResult.Failed("код 429")).pauseMs)
    }

    @Test
    fun skippedManualIsDroppedAndUnauthorizedStopsAll() {
        val plan = queue.plan(input(manual("m")), wifi)
        assertNotNull(queue.finish(plan.start.first(), DownloadResult.Skipped).drop)
        assertTrue(queue.finish(plan.start.last(), DownloadResult.Unauthorized).unauthorized)
        assertTrue(queue.running.isEmpty())
    }

    @Test
    fun removeAllDuringDownloadLeavesNothingQueued() {
        queue.plan(input(manual("m")), wifi)
        queue.removeAll()
        assertTrue(queue.running.isEmpty())
        // После «Удалить всё» переключатели выключены и очередь пуста.
        val plan = queue.plan(input(likesOn = false), wifi)
        assertTrue(plan.start.isEmpty())
        assertEquals(0, plan.queued)
    }

    @Test
    fun bufferingHoldsNewDownloadsButKeepsRunning() {
        val first = queue.plan(input(), wifi).start.first()
        queue.buffering = true
        queue.finish(first, DownloadResult.Saved)
        val held = queue.plan(input(), wifi)
        assertFalse(held.cancelAll)
        assertTrue(held.start.isEmpty())
        assertEquals(setOf("b"), queue.running)
        queue.buffering = false
        assertEquals(1, queue.plan(input(), wifi).start.size)
    }

    @Test
    fun downloadedListIsNewestFirstWithNumbersForUnknown() {
        val index = OfflineIndex(
            mapOf(
                "1" to OfflineEntry("1", setOf(Reason.Manual), 10, savedAt = 1, track = track("1")),
                "2" to OfflineEntry("2", setOf(Reason.Manual), 10, savedAt = 2),
            ),
        )
        assertEquals(listOf("Трек 2", "Песня 1"), downloadedTracks(index).map { it.sourceTitle })
    }
}
