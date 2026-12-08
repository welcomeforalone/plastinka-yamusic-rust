package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.time.LocalDate

/** «Экспортировать» и «Восстановить из файла»: разбор копии, замена данных, тексты. */
class ListenBackupTest {
    private val today = LocalDate.of(2026, 12, 4)

    // Файл, как его пишет десктоп (`to_vec_pretty`): отступы, `v` первым ключом.
    private val desktopFile = """{
  "v": 1,
  "days": {
    "2026-12-03": 3600,
    "2026-12-04": 125
  },
  "prev": 900,
  "streak": {
    "count": 3,
    "best": 11,
    "last": "2026-12-04"
  }
}"""

    private fun parse(text: String) = parseBackup(text.toByteArray(Charsets.UTF_8))

    @Test
    fun desktopFileWithIndentsIsParsed() {
        val ok = parse(desktopFile) as BackupParse.Ok
        assertEquals(3600L, ok.stats.days[LocalDate.of(2026, 12, 3)])
        assertEquals(125L, ok.stats.days[today])
        assertEquals(900L, ok.stats.previousSession)
        assertEquals(Streak(3, 11, today), ok.stats.streak)
    }

    @Test
    fun foreignFilesAreRefused() {
        for (text in listOf(
            "", "мусор", "{}", "[]", """{"v":2,"days":{}}""", """{"v":1,"prev":-1}""",
            """{"v":1,"prev":1.5}""", """{"v":1,"days":[]}""", """{"v":1,"streak":{"count":"3"}}""",
        )) {
            assertEquals(text, BackupParse.NotOurs, parse(text))
        }
    }

    @Test
    fun brokenDaysAreSkippedNotRefused() {
        val ok = parse("""{"v":1,"days":{"2026-12-04":10,"вчера":5,"2026-02-30":7,"2026-12-03":0}}""") as BackupParse.Ok
        assertEquals(mapOf(today to 10L), ok.stats.days)
    }

    @Test
    fun emptyDaysAreAllowed() {
        val ok = parse("""{"v":1,"days":{}}""") as BackupParse.Ok
        assertTrue(ok.stats.days.isEmpty())
    }

    @Test
    fun bigFileIsRefused() {
        assertEquals(BackupParse.TooBig, parseBackup(null))
        assertEquals(BackupParse.TooBig, parseBackup(ByteArray(LISTEN_BACKUP_MAX.toInt() + 1)))
        assertNull(readBackupBytes(ByteArrayInputStream(ByteArray(LISTEN_BACKUP_MAX.toInt() + 1))))
        assertEquals(10, readBackupBytes(ByteArrayInputStream(ByteArray(10)))?.size)
    }

    @Test
    fun bomIsTolerated() {
        assertTrue(parse("﻿" + desktopFile) is BackupParse.Ok)
    }

    @Test
    fun restoreReplacesInsteadOfAdding() {
        val t = ListenTracker().apply {
            setEnabled(true, 0, today)
            loaded(ListenStats(days = mapOf(today to 500L, LocalDate.of(2026, 1, 1) to 99L), streak = Streak(9, 20, today)))
            appOpen = true
        }
        val copy = (parse(desktopFile) as BackupParse.Ok).stats
        t.restore(copy, 1_000, today)
        assertEquals(copy.days, t.stats.days)
        assertEquals(0L, t.session)
        // Серия и рекорд — из файла; сегодня уже отмечено, число не растёт.
        assertEquals(Streak(3, 11, today), t.stats.streak)
        assertTrue(t.takeNow(2_000))
    }

    @Test
    fun restoreThenVisitContinuesStreak() {
        val t = ListenTracker().apply {
            setEnabled(true, 0, today)
            loaded(ListenStats())
            appOpen = true
        }
        val copy = ListenStats(days = mapOf(today.minusDays(1) to 60L), streak = Streak(4, 7, today.minusDays(1)))
        t.restore(copy, 0, today)
        assertEquals(Streak(5, 7, today), t.stats.streak)
        val old = ListenStats(streak = Streak(4, 7, today.minusDays(5)))
        t.restore(old, 0, today)
        assertEquals(Streak(1, 7, today), t.stats.streak)
    }

    @Test
    fun restoreKeepsCountingWhenSounding() {
        val t = ListenTracker().apply {
            setEnabled(true, 0, today)
            loaded(ListenStats())
            appOpen = true
            sync(true, 0, today)
        }
        t.restore(ListenStats(), 5_000, today)
        assertEquals(5_000L, t.sinceMs)
    }

    @Test
    fun exportThenParseRoundTripWithPrev() {
        val t = ListenTracker().apply {
            setEnabled(true, 0, today)
            loaded(ListenStats(days = mapOf(today to 100L), previousSession = 40, streak = Streak(2, 5, today)))
            appOpen = true
            sync(true, 0, today)
            sync(true, 30_000, today)
        }
        // Текущая сессия (30 с) попадает в `prev`, как в файле на диске.
        val bytes = encodeListen(t.persistSnapshot()).toByteArray(Charsets.UTF_8)
        val back = (parseBackup(bytes) as BackupParse.Ok).stats
        assertEquals(130L, back.days[today])
        assertEquals(30L, back.previousSession)
        assertEquals(Streak(2, 5, today), back.streak)
    }

    @Test
    fun texts() {
        assertEquals("plastinka-listen-time-2026-12-04.json", exportFileName(today))
        val copy = (parse(desktopFile) as BackupParse.Ok).stats
        assertEquals(
            "Текущие данные заменятся данными из файла: всего 01 ч 02 м 05 с, серия 3 дня, рекорд 11 дней. Отменить нельзя.",
            restoreConfirmText(copy, today),
        )
        assertEquals(
            "Статистика восстановлена из резервной копии от 04.12.2026",
            restoredFromText(today),
        )
    }
}
