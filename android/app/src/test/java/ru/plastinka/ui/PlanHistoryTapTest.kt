package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Track
import ru.plastinka.playback.QueueHolder

class PlanHistoryTapTest {
    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private val queue = QueueHolder.State(listOf("a", "b", "c").map(::track), 0, "Мне нравится", false, HistoryContext.Liked)

    @Test
    fun trackInQueueSeeksToIt() {
        val tap = planHistoryTap(track("c"), queue, slave = false) { false }
        assertEquals(2, (tap as HistoryTap.Seek).index)
    }

    @Test
    fun trackOutsideQueueStartsNewQueue() {
        assertTrue(planHistoryTap(track("z"), queue, slave = false) { true } is HistoryTap.Replace)
    }

    @Test
    fun unavailableTrackOutsideQueueShowsHint() {
        assertTrue(planHistoryTap(track("z"), queue, slave = false) { false } is HistoryTap.Unavailable)
    }

    @Test
    fun slaveNeverSeeksInRemoteQueue() {
        assertTrue(planHistoryTap(track("a"), queue, slave = true) { true } is HistoryTap.Replace)
    }
}
