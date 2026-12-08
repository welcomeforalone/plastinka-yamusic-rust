package ru.plastinka.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.Track
import ru.plastinka.ui.queueCommandsAllowed

class QueueReconcileTest {
    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private val list = listOf(track("a"), track("b"), track("c"))

    @Test
    fun matchingIndexStays() {
        assertEquals(1, reconcileIndex(list, 1, "b"))
    }

    @Test
    fun mismatchIsFoundById() {
        assertEquals(2, reconcileIndex(list, 0, "c"))
    }

    @Test
    fun unknownIdGivesNull() {
        assertNull(reconcileIndex(list, 1, "zzz"))
    }

    @Test
    fun duplicatesTakeNearest() {
        val dup = listOf(track("a"), track("b"), track("a"), track("c"), track("a"))
        assertEquals(2, reconcileIndex(dup, 3, "a"))
        assertEquals(0, reconcileIndex(dup, 1, "a"))
    }

    @Test
    fun emptyListAndNoId() {
        assertNull(reconcileIndex(emptyList(), 0, "a"))
        assertEquals(0, reconcileIndex(emptyList(), 0, null))
    }

    @Test
    fun indexOutOfRangeFallsBackToSearch() {
        assertEquals(1, reconcileIndex(list, 7, "b"))
    }

    @Test
    fun clearResetsQueueAndWaveLoad() {
        QueueHolder.set(list, 1, "x", isWave = true)
        QueueHolder.setWaveWaiting(true)
        QueueHolder.chosenId = "b"
        QueueHolder.clear()
        assertTrue(QueueHolder.state.value.tracks.isEmpty())
        assertEquals(-1, QueueHolder.state.value.current)
        assertFalse(QueueHolder.state.value.isWave)
        assertNull(QueueHolder.currentTrack())
        assertEquals(QueueHolder.WaveLoad(), QueueHolder.waveLoad.value)
        assertNull(QueueHolder.chosenId)
    }

    @Test
    fun snapshotMarksDivergenceOnly() {
        val same = queueSnapshot(track("a"), 0, 3, "a", 0, 3)
        assertFalse(same.contains("РАСХОЖДЕНИЕ"))
        val diff = queueSnapshot(track("a"), 0, 3, "b", 1, 3)
        assertTrue(diff.contains("РАСХОЖДЕНИЕ"))
        assertFalse(queueSnapshot(null, -1, 0, null, 0, 0).contains("РАСХОЖДЕНИЕ"))
        // Названий в строке нет.
        assertFalse(diff.contains("Песня"))
    }

    @Test
    fun disconnectedControllerBlocksQueue() {
        assertFalse(queueCommandsAllowed(false))
        assertTrue(queueCommandsAllowed(true))
    }
}
