package ru.plastinka.download

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DownloadPlanningTest {
    @Test
    fun sentenceCapitalizesAndEndsWithPeriod() {
        assertEquals("Нет соединения.", sentence("нет соединения"))
        assertEquals("Уже готово.", sentence("Уже готово."))
        assertEquals("", sentence("  "))
        assertEquals("Сохранено файлами: 3, пропущено: 1.", sentence("Сохранено файлами: 3, пропущено: 1"))
    }

    @Test
    fun dedupRejectsSameIdOrSameName() {
        val dedup = DownloadDedup()
        assertTrue(dedup.accept("1", "A — B"))
        assertFalse(dedup.accept("1", "A — C"))
        // Другой номер, но то же имя: дал бы занятый .part.
        assertFalse(dedup.accept("2", "A — B"))
        assertTrue(dedup.accept("3", "A — D"))
        dedup.clear()
        assertTrue(dedup.accept("1", "A — B"))
    }

    @Test
    fun singleSkippedTrackGetsItsOwnText() {
        assertEquals("«Песня» нельзя скачать: у трека нет звука для скачивания", finalText("Сохранено файлами: 0, пропущено: 1", "Песня"))
        assertEquals("Сохранено файлами: 2, пропущено: 1.", finalText("Сохранено файлами: 2, пропущено: 1", null))
        assertEquals("Нечего скачивать: у этих треков нет звука для скачивания", nothingToDownloadText(listOf("А", "Б")))
        assertEquals("«А» нельзя скачать: у трека нет звука для скачивания", nothingToDownloadText(listOf("А")))
    }

    @Test
    fun noFolderAsksOnceAndPendingWaitsForPick() {
        val gate = DownloadGate<String>()
        gate.add(listOf("a"))
        assertEquals(GateAction.AskFolder, gate.afterRequest(hasFolder = false))
        assertTrue(gate.picking)
        // Пока выбор открыт, новые запросы только добавляются.
        gate.add(listOf("b"))
        assertEquals(GateAction.None, gate.afterRequest(hasFolder = false))
        assertEquals(GateAction.CheckFolder, gate.onPicked(chosen = true))
        assertFalse(gate.picking)
        assertEquals(GateAction.Begin, gate.onChecked(ok = true))
        assertEquals(listOf("a", "b"), gate.take().first)
        assertFalse(gate.hasPending)
    }

    @Test
    fun cancelledPickDropsPending() {
        val gate = DownloadGate<String>()
        gate.add(listOf("a"), skipped = 2)
        gate.afterRequest(false)
        assertEquals(GateAction.None, gate.onPicked(chosen = false))
        assertFalse(gate.hasPending)
        assertEquals(emptyList<String>() to 0, gate.take())
    }

    @Test
    fun badFolderAsksAgainAndGoodFolderBegins() {
        val gate = DownloadGate<String>()
        gate.add(listOf("a"), skipped = 1)
        assertEquals(GateAction.CheckFolder, gate.afterRequest(hasFolder = true))
        assertEquals(GateAction.AskFolder, gate.onChecked(ok = false))
        assertEquals(GateAction.CheckFolder, gate.onPicked(true))
        assertEquals(GateAction.Begin, gate.onChecked(true))
        assertEquals(listOf("a") to 1, gate.take())
        // Нечего ждать: проверка ничего не начинает.
        assertEquals(GateAction.None, gate.onChecked(true))
    }

    @Test
    fun pickFromSettingsWithoutPendingDoesNothingAfterwards() {
        val gate = DownloadGate<String>()
        assertEquals(GateAction.AskFolder, gate.requestPick())
        assertEquals(GateAction.None, gate.requestPick())
        assertEquals(GateAction.None, gate.onPicked(true))
    }

    @Test
    fun folderLabelReadsExternalStorageIds() {
        val base = "content://com.android.externalstorage.documents/tree/"
        assertEquals("Внутренняя память › Music/Plastinka", folderLabel(base + "primary%3AMusic%2FPlastinka", null))
        assertEquals("Внутренняя память", folderLabel(base + "primary%3A", null))
        assertEquals("Карта памяти › Музыка", folderLabel(base + "1A2B-3C4D%3A%D0%9C%D1%83%D0%B7%D1%8B%D0%BA%D0%B0", null))
        assertEquals("Выбранная папка", folderLabel(base + "unknown%3AX", null))
        assertEquals("Скачанное", folderLabel("content://com.cloud.docs/tree/abc", "Скачанное"))
        assertEquals("Выбранная папка", folderLabel("content://com.cloud.docs/tree/abc", " "))
    }
}
