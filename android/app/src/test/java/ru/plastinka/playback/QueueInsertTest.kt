package ru.plastinka.playback

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Track

class QueueInsertTest {
    private fun track(id: String) = Track(id, "П$id", emptyList(), null, null, null, true, null)

    @After
    fun reset() = QueueHolder.clear()

    @Test
    fun insertIndexNextAndEnd() {
        assertEquals(3, queueInsertIndex(next = true, current = 2, count = 10))
        assertEquals(10, queueInsertIndex(next = false, current = 2, count = 10))
        // Играет последний: «следующим» — это тоже конец.
        assertEquals(10, queueInsertIndex(next = true, current = 9, count = 10))
        assertEquals(0, queueInsertIndex(next = true, current = -1, count = 0))
    }

    @Test
    fun shuffleNextGoesRightAfterCurrent() {
        // Порядок 2, 0, 3, 1 (индексы окон); новый элемент 4 DefaultShuffleOrder положил куда попало.
        val order = intArrayOf(2, 0, 4, 3, 1)
        assertEquals(listOf(2, 0, 4, 3, 1), shuffleOrderAfterInsert(order, 4, after = 0).toList())
        assertEquals(listOf(2, 4, 0, 3, 1), shuffleOrderAfterInsert(order, 4, after = 2).toList())
        assertEquals(listOf(2, 0, 3, 1, 4), shuffleOrderAfterInsert(order, 4, after = 1).toList())
    }

    @Test
    fun shuffleEndGoesLast() {
        val order = intArrayOf(2, 4, 0, 3, 1)
        assertEquals(listOf(2, 0, 3, 1, 4), shuffleOrderAfterInsert(order, 4, after = null).toList())
    }

    @Test
    fun shuffleOrderStaysPermutationAndKeepsOthersInPlace() {
        val order = intArrayOf(5, 3, 6, 0, 2, 1, 4)
        val result = shuffleOrderAfterInsert(order, 6, after = 5)
        assertEquals((0..6).toList(), result.sorted())
        assertEquals(listOf(5, 6, 3, 0, 2, 1, 4), result.toList())
    }

    @Test
    fun unknownAfterAppendsToEnd() {
        val result = shuffleOrderAfterInsert(intArrayOf(0, 1, 2), 2, after = 9)
        assertEquals(listOf(0, 1, 2), result.toList())
    }

    @Test
    fun holderInsertShiftsCurrentOnlyWhenBehind() {
        QueueHolder.set(listOf(track("a"), track("b"), track("c")), 1, "Очередь")
        val queued = track("x").copy(userQueued = true)
        QueueHolder.insert(2, queued)
        val state = QueueHolder.state.value
        assertEquals(listOf("a", "b", "x", "c"), state.tracks.map { it.id })
        assertEquals(1, state.current)
        assertTrue(state.tracks[2].userQueued)
        assertFalse(state.tracks[1].userQueued)
        // Вставка перед играющим сдвигает индекс.
        QueueHolder.insert(0, track("y"))
        assertEquals(2, QueueHolder.state.value.current)
        assertEquals("b", QueueHolder.state.value.tracks[2].id)
        // Вставка в конец.
        QueueHolder.insert(99, track("z"))
        assertEquals("z", QueueHolder.state.value.tracks.last().id)
    }

    @Test
    fun waveSeedIsKeptOnlyForWave() {
        QueueHolder.set(listOf(track("a")), 0, "Моя волна по треку «П»", isWave = true, waveSeed = "track:5")
        assertEquals("track:5", QueueHolder.state.value.waveSeed)
        QueueHolder.set(listOf(track("a")), 0, "Список", isWave = false, waveSeed = "track:5")
        assertEquals(null, QueueHolder.state.value.waveSeed)
    }

    @Test
    fun snapshotKeepsUserMarkAndSeed() {
        val list = listOf(track("a"), track("b").copy(userQueued = true))
        val snap = QueueSnapshotStore.windowed(
            list, 0, 0, "Моя волна по треку «П»", HistoryContext.Wave, true, WaveSnap("s", "b", "f", "track:5"),
        )
        val back = QueueSnapshotStore.decode(QueueSnapshotStore.encode(requireNotNull(snap)))
        assertEquals("track:5", back?.wave?.seed)
        assertEquals(listOf(false, true), back?.tracks?.map { it.userQueued })
    }
}
