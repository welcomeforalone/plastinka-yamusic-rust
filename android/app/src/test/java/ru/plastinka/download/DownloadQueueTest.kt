package ru.plastinka.download

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Порт тестов `queue.rs` десктопа и отмена. */
class DownloadQueueTest {
    @Test
    fun runsTwoAtATime() {
        val queue = DownloadQueue<Int>()
        for (n in 0 until 5) queue.push(n)
        assertEquals(listOf(0, 1), queue.startReady())
        // Пока оба идут, новых не запускаем.
        assertTrue(queue.startReady().isEmpty())
        queue.finish(DownloadDone.Saved)
        assertEquals(listOf(2), queue.startReady())
        queue.finish(DownloadDone.Existed)
        queue.finish(DownloadDone.Saved)
        assertEquals(listOf(3, 4), queue.startReady())
        assertFalse(queue.isIdle())
        repeat(2) { queue.finish(DownloadDone.Saved) }
        assertTrue(queue.isIdle())
        assertEquals(5 to 5, queue.counts())
    }

    @Test
    fun skippedTracksNeverStart() {
        val queue = DownloadQueue<String>()
        queue.skip()
        queue.push("a")
        queue.skip()
        assertEquals(listOf("a"), queue.startReady())
        assertEquals(2 to 3, queue.counts())
        assertEquals("Сохраняется 3 из 3…", queue.progressText())
        queue.finish(DownloadDone.Saved)
        assertEquals("Сохранено файлами: 1, пропущено: 2", queue.summary())
    }

    @Test
    fun summaryCountsExistingFilesAsSkipped() {
        val queue = DownloadQueue<Int>()
        for (n in 0 until 4) queue.push(n)
        queue.startReady()
        queue.finish(DownloadDone.Saved)
        queue.finish(DownloadDone.Existed)
        queue.startReady()
        queue.finish(DownloadDone.Failed, "нет сети")
        queue.finish(DownloadDone.Failed, "другая")
        assertEquals("Сохранено файлами: 1, пропущено: 1, не удалось 2 трека: нет сети", queue.summary())
    }

    @Test
    fun progressStartsAtOne() {
        val queue = DownloadQueue<Int>()
        queue.push(1)
        queue.push(2)
        assertEquals("Сохраняется 1 из 2…", queue.progressText())
    }

    @Test
    fun tracksCanJoinARunningQueue() {
        val queue = DownloadQueue<Int>()
        queue.push(1)
        assertEquals(listOf(1), queue.startReady())
        queue.push(2)
        queue.push(3)
        assertEquals(listOf(2), queue.startReady())
        queue.resetIfIdle()
        assertEquals(3, queue.counts().second)
        queue.finish(DownloadDone.Saved)
        queue.finish(DownloadDone.Saved)
        assertEquals(listOf(3), queue.startReady())
        queue.finish(DownloadDone.Saved)
        queue.resetIfIdle()
        assertEquals(0 to 0, queue.counts())
    }

    @Test
    fun clearingDropsOnlyWaiting() {
        val queue = DownloadQueue<Int>()
        for (n in 0 until 4) queue.push(n)
        queue.startReady()
        queue.clearWaiting()
        assertEquals(2, queue.counts().second)
        queue.finish(DownloadDone.Saved)
        queue.finish(DownloadDone.Saved)
        assertTrue(queue.isIdle())
    }

    @Test
    fun cancelDropsWaitingAndMarksSummary() {
        val queue = DownloadQueue<Int>()
        for (n in 0 until 5) queue.push(n)
        queue.startReady()
        queue.finish(DownloadDone.Saved)
        queue.cancel()
        assertTrue(queue.startReady().isEmpty())
        queue.finish(DownloadDone.Cancelled)
        assertTrue(queue.isIdle())
        assertEquals("Сохранение отменено. Сохранено файлами: 1, пропущено: 1", queue.summary())
        queue.resetIfIdle()
        assertEquals("Сохранено файлами: 0, пропущено: 0", queue.summary())
    }

    @Test
    fun pluralFormsFollowRussianRules() {
        val forms = listOf(1 to "трек", 2 to "трека", 4 to "трека", 5 to "треков", 11 to "треков", 12 to "треков", 21 to "трек", 22 to "трека", 111 to "треков", 0 to "треков")
        for ((n, word) in forms) assertEquals("$n", word, tracksWord(n))
    }
}
