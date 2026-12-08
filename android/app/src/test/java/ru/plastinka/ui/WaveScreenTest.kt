package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Track
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.togetherQueueTitle

class WaveScreenTest {
    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private val idle = QueueHolder.WaveLoad()

    @Test
    fun waitingShowsLoadingWaveEvenWithoutNext() {
        val next = waveNextLabel(null, QueueHolder.WaveLoad(waiting = true))
        assertEquals("Загружаем волну…", next.text)
        assertTrue(next.loading)
    }

    @Test
    fun nextTrackIsShownWhenKnown() {
        val next = waveNextLabel(track("b"), idle)
        assertTrue(next.text.startsWith("Далее: Песня b"))
        assertFalse(next.loading)
    }

    @Test
    fun blockedWithoutNextIsUnknown() {
        assertEquals("Далее: пока неизвестно", waveNextLabel(null, QueueHolder.WaveLoad(blocked = true)).text)
    }

    @Test
    fun noNextWhileLoadingSaysLoading() {
        val next = waveNextLabel(null, idle)
        assertEquals("Далее: загружаем…", next.text)
        assertFalse(next.loading)
    }

    @Test
    fun blockedDoesNotHideKnownNext() {
        assertTrue(waveNextLabel(track("b"), QueueHolder.WaveLoad(blocked = true)).text.startsWith("Далее: Песня b"))
    }

    @Test
    fun previousIsOffOnFirstWaveTrackOnly() {
        assertFalse(canGoPrevious(foreign = false, current = 0))
        assertTrue(canGoPrevious(foreign = false, current = 1))
        assertTrue(canGoPrevious(foreign = true, current = 0))
    }

    @Test
    fun togetherTitleNamesThePeer() {
        assertEquals("Слушаю с Аня", togetherQueueTitle("Аня"))
        assertEquals("Слушаю вместе", togetherQueueTitle(null))
        assertEquals("Слушаю вместе", togetherQueueTitle("  "))
    }

    @Test
    fun slaveQueueShowsTogetherTitleAsSource() {
        val title = togetherQueueTitle("Аня")
        val queue = QueueHolder.State(listOf(track("a")), 0, title, false, HistoryContext.Other(title))
        assertEquals("Слушаю с Аня", queueSourceLabel(queue))
    }

    @Test
    fun waveLoadFlagsFollowHolder() {
        QueueHolder.setWaveWaiting(true)
        assertEquals(QueueHolder.WaveLoad(waiting = true), QueueHolder.waveLoad.value)
        QueueHolder.setWaveBlocked()
        assertEquals(QueueHolder.WaveLoad(blocked = true), QueueHolder.waveLoad.value)
        // Новое ожидание снимает «ничего не нашлось».
        QueueHolder.setWaveWaiting(true)
        assertEquals(QueueHolder.WaveLoad(waiting = true), QueueHolder.waveLoad.value)
        QueueHolder.setWaveWaiting(false)
        assertEquals(QueueHolder.WaveLoad(), QueueHolder.waveLoad.value)
    }
}
