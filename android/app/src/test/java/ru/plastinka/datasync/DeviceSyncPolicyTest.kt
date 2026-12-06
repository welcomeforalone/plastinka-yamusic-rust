package ru.plastinka.datasync

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DeviceSyncPolicyTest {
    private fun facts() = SyncFacts(
        enabled = true,
        busy = false,
        changed = false,
        sinceOkMs = null,
        waiting = false,
        denied = false,
    )

    @Test
    fun nothingRunsWhenDisabledOrBusy() {
        for (reason in SyncReason.entries) {
            assertFalse("выключено: $reason", shouldSync(reason, facts().copy(changed = true, enabled = false)))
            assertFalse("цикл уже идёт: $reason", shouldSync(reason, facts().copy(busy = true)))
        }
    }

    @Test
    fun startAndButtonAlwaysRunWhenAllowed() {
        val f = facts().copy(waiting = true, denied = true, sinceOkMs = 1_000)
        assertTrue(shouldSync(SyncReason.Start, f))
        assertTrue("кнопка не ждёт и повторяет после отказа", shouldSync(SyncReason.Button, f))
    }

    @Test
    fun timerNeedsChangesAndRespectsWaitingAndDenial() {
        assertFalse(shouldSync(SyncReason.Timer, facts()))
        val changed = facts().copy(changed = true)
        assertTrue(shouldSync(SyncReason.Timer, changed))
        assertFalse(shouldSync(SyncReason.Timer, changed.copy(waiting = true)))
        assertFalse(shouldSync(SyncReason.Timer, changed.copy(denied = true)))
    }

    @Test
    fun openingStatsRefreshesOnlyWhenStale() {
        assertTrue(shouldSync(SyncReason.OpenStats, facts()))
        assertFalse(shouldSync(SyncReason.OpenStats, facts().copy(sinceOkMs = 4 * 60_000)))
        assertFalse(shouldSync(SyncReason.OpenStats, facts().copy(sinceOkMs = 5 * 60_000)))
        val stale = facts().copy(sinceOkMs = 5 * 60_000 + 1)
        assertTrue(shouldSync(SyncReason.OpenStats, stale))
        assertFalse(shouldSync(SyncReason.OpenStats, stale.copy(waiting = true)))
        assertFalse(shouldSync(SyncReason.OpenStats, stale.copy(denied = true)))
    }

    @Test
    fun exitUploadsOnlyChangesWhenFree() {
        assertFalse(exitNeeded(facts()))
        val f = facts().copy(changed = true)
        assertTrue(exitNeeded(f))
        for (broken in listOf(f.copy(enabled = false), f.copy(busy = true), f.copy(waiting = true), f.copy(denied = true))) {
            assertFalse(exitNeeded(broken))
        }
    }

    @Test
    fun rowTextForEachState() {
        assertEquals("Ещё не синхронизировали · других устройств пока нет", rowText(false, null, 0, null))
        assertEquals("Обновлено 14:32 · других устройств пока нет", rowText(false, "14:32", 0, null))
        assertEquals("Обновлено 14:32 · устройств: 3", rowText(false, "14:32", 2, null))
        assertEquals("Синхронизируем…", rowText(true, "14:32", 2, null))
        // Ошибки — только текстом в этой строке.
        assertEquals("Яндекс не дал доступ к синхронизации", rowText(false, "14:32", 2, SyncError.Denied))
        assertEquals("Не удалось связаться с Яндексом, повторим позже", rowText(false, null, 0, SyncError.Unavailable))
        assertEquals("Данных слишком много для синхронизации", rowText(false, null, 0, SyncError.TooLarge))
        assertEquals("DataSync временно недоступен, повторим позже", rowText(false, null, 0, SyncError.RateLimited))
    }

    @Test
    fun platformNames() {
        assertEquals("Windows", platformTitle("windows"))
        assertEquals("Android", platformTitle("android"))
        assertEquals("macOS", platformTitle("macos"))
        assertEquals("haiku", platformTitle("haiku"))
    }

    @Test
    fun localTimeFormatsOnly() {
        val text = localText(1_764_870_316, "HH:mm")!!
        assertEquals(5, text.length)
        assertTrue(text.contains(':'))
        assertNull(localText(Long.MAX_VALUE, "HH:mm"))
    }
}
