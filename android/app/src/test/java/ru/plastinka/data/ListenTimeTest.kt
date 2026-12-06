package ru.plastinka.data

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.time.LocalDate

class ListenTimeTest {
    private fun d(y: Int, m: Int, day: Int) = LocalDate.of(y, m, day)

    private lateinit var dir: File

    @Before
    fun setUp() {
        dir = Files.createTempDirectory("plastinka-listen").toFile()
    }

    @After
    fun tearDown() {
        dir.deleteRecursively()
    }

    // ------------------------------------------------------------ периоды

    @Test
    fun totalsAndWeekBoundaries() {
        // 2026-11-22 — воскресенье, неделя 16–22 ноября.
        val today = d(2026, 11, 22)
        val stats = ListenStats()
            .add(d(2026, 11, 15), 1) // воскресенье прошлой недели
            .add(d(2026, 11, 16), 10) // понедельник
            .add(today, 100)
            .add(d(2026, 11, 1), 1000)
            .add(d(2026, 10, 31), 10_000)
            .add(d(2025, 12, 31), 100_000)
            .add(d(2026, 11, 25), 1_000_000) // из будущего
        val totals = stats.totals(today)
        assertEquals(100, totals.day)
        assertEquals(110, totals.week)
        assertEquals(1111, totals.month)
        assertEquals(11_111, totals.year)
        assertEquals(1_111_111, totals.total)
        val week = stats.week(today)
        assertEquals(d(2026, 11, 16), week.monday)
        assertEquals(listOf(10L, 0, 0, 0, 0, 0, 100), week.days)
        assertEquals(110, week.total)
        // Понедельник: в неделе только он сам.
        assertEquals(10, stats.totals(d(2026, 11, 16)).week)
        assertEquals(10, stats.totals(d(2026, 11, 16)).day)
        assertEquals(listOf(10L, 0, 0, 0, 0, 0, 0), stats.week(d(2026, 11, 16)).days)
    }

    @Test
    fun weekCrossesMonthYearAndLeapDay() {
        // 2025-12-29 — понедельник, 2026-01-02 — пятница.
        val stats = ListenStats().add(d(2025, 12, 29), 1).add(d(2025, 12, 31), 2).add(d(2026, 1, 2), 4)
        val week = stats.week(d(2026, 1, 2))
        assertEquals(d(2025, 12, 29), week.monday)
        assertEquals(listOf(1L, 0, 2, 0, 4, 0, 0), week.days)
        val totals = stats.totals(d(2026, 1, 2))
        assertEquals(listOf(7L, 4, 4), listOf(totals.week, totals.month, totals.year))

        // Високосный 2024: 29 февраля — четверг, неделя 26 февраля — 3 марта.
        val leap = ListenStats().add(d(2024, 2, 29), 5).add(d(2024, 3, 1), 7)
        val leapWeek = leap.week(d(2024, 3, 1))
        assertEquals(d(2024, 2, 26), leapWeek.monday)
        assertEquals(listOf(0L, 0, 0, 5, 7, 0, 0), leapWeek.days)
        // В 2023 29 февраля нет: 1 марта — среда, понедельник — 27 февраля.
        assertEquals(d(2023, 2, 27), leap.week(d(2023, 3, 1)).monday)
    }

    @Test
    fun addIgnoresZeroAndSaturates() {
        val day = d(2026, 1, 1)
        assertTrue(ListenStats().add(day, 0).days.isEmpty())
        assertTrue(ListenStats().add(day, -5).days.isEmpty())
        val stats = ListenStats().add(day, Long.MAX_VALUE).add(day, 5)
        assertEquals(Long.MAX_VALUE, stats.days[day])
        assertEquals(Long.MAX_VALUE, stats.totals(day).total)
    }

    @Test
    fun resetKeepsStreak() {
        val day = d(2026, 1, 1)
        val stats = ListenStats(previousSession = 9, streak = Streak().visit(day)).add(day, 50).resetTime()
        assertTrue(stats.days.isEmpty())
        assertEquals(0, stats.previousSession)
        assertEquals(Streak(1, 1, day), stats.streak)
    }

    // ------------------------------------------------------------ серия

    @Test
    fun streakTransitions() {
        var s = Streak().visit(d(2026, 2, 27))
        assertEquals(Streak(1, 1, d(2026, 2, 27)), s)
        // Тот же день и раньше — без изменений.
        assertEquals(s, s.visit(d(2026, 2, 27)))
        assertEquals(s, s.visit(d(2026, 2, 1)))
        // Следующий день, через конец месяца.
        s = s.visit(d(2026, 2, 28)).visit(d(2026, 3, 1))
        assertEquals(3, s.count)
        assertEquals(3, s.best)
        // Пропуск дня: серия заново, рекорд остаётся.
        s = s.visit(d(2026, 3, 3))
        assertEquals(1, s.count)
        assertEquals(3, s.best)
        // Високосный день и конец года.
        val leap = Streak().visit(d(2024, 2, 28)).visit(d(2024, 2, 29)).visit(d(2024, 3, 1))
        assertEquals(3, leap.count)
        assertEquals(2, Streak().visit(d(2025, 12, 31)).visit(d(2026, 1, 1)).count)
    }

    @Test
    fun brokenStreakIsNormalized() {
        val zero = Streak(0, 0, d(2026, 5, 1)).visit(d(2026, 5, 2))
        assertEquals(2, zero.count)
        assertEquals(2, zero.best)
        val lowBest = Streak(7, 3, d(2026, 5, 1))
        assertNotEquals(lowBest, lowBest.visit(d(2026, 5, 1)))
        assertEquals(7, lowBest.visit(d(2026, 5, 1)).best)
    }

    // ------------------------------------------------------------ слияние

    @Test
    fun mergeTakesMaxDaysAndLaterStreak() {
        val fresh = ListenStats(streak = Streak(7, 9, d(2026, 12, 3))).add(d(2026, 12, 3), 500).add(d(2026, 12, 2), 40)
        val old = ListenStats(previousSession = 33, streak = Streak(2, 2, d(2026, 12, 1)))
            .add(d(2026, 12, 3), 100).add(d(2026, 11, 1), 7)
        val merged = mergeListen(old, fresh)
        assertEquals(
            mapOf(d(2026, 11, 1) to 7L, d(2026, 12, 2) to 40L, d(2026, 12, 3) to 500L),
            merged.days,
        )
        assertEquals(Streak(7, 9, d(2026, 12, 3)), merged.streak)
        assertEquals(33, merged.previousSession)
    }

    @Test
    fun streakTieTakesLongerCount() {
        val a = ListenStats(streak = Streak(3, 3, d(2026, 1, 5)))
        val b = ListenStats(streak = Streak(5, 5, d(2026, 1, 5)))
        assertEquals(5, mergeListen(a, b).streak.count)
        assertEquals(5, mergeListen(b, a).streak.count)
    }

    // ------------------------------------------------------------ огонёк и тексты

    @Test
    fun flameLevels() {
        fun level(days: Long) = flame(days).level
        assertEquals(1, level(0))
        assertEquals(1, level(9))
        assertEquals(2, level(10))
        assertEquals(2, level(49))
        assertEquals(3, level(50))
        assertEquals(3, level(99))
        assertEquals(4, level(100))
        assertEquals(4, level(199))
        assertEquals(5, level(200))
        assertEquals(5, level(299))
        assertEquals(6, level(300))
        assertEquals(13, level(1000))
        assertEquals(Int.MAX_VALUE, level(Long.MAX_VALUE))
        assertEquals(Rgb(128, 128, 128), flame(0).color)
        val colors = listOf(1L, 10, 50, 100, 200, 300, 400).map { flame(it).color }
        assertEquals(colors.size, colors.toSet().size)
        // Сердцевина светлее основного цвета на всех уровнях.
        for (days in listOf(1L, 10, 50, 100, 200, 300, 400)) {
            val f = flame(days)
            assertTrue("$days", f.core.r + f.core.g + f.core.b > f.color.r + f.color.g + f.color.b)
        }
    }

    @Test
    fun hslPrimaryColors() {
        assertEquals(Rgb(255, 0, 0), hslToRgb(0.0, 1.0, 0.5))
        assertEquals(Rgb(0, 255, 0), hslToRgb(120.0, 1.0, 0.5))
        assertEquals(Rgb(0, 0, 255), hslToRgb(240.0, 1.0, 0.5))
        assertEquals(Rgb(255, 255, 255), hslToRgb(0.0, 0.0, 1.0))
    }

    @Test
    fun formatting() {
        assertEquals("1ч 5м 03с", formatShort(3903, true))
        assertEquals("1ч 5м", formatShort(3903, false))
        assertEquals("5м 03с", formatShort(303, true))
        assertEquals("03с", formatShort(3, true))
        assertEquals("0м", formatShort(0, false))
        assertEquals("1ч 0м 00с", formatShort(3600, true))
        assertEquals("01 ч 05 м 03 с", formatLong(3903))
        assertEquals("00 ч 00 м 00 с", formatLong(0))
        assertEquals("100 ч 00 м 00 с", formatLong(360_000))
        assertEquals("1 день", daysText(1))
        assertEquals("3 дня", daysText(3))
        assertEquals("11 дней", daysText(11))
        assertEquals("12 дней", daysText(12))
        assertEquals("21 день", daysText(21))
        assertEquals("0 дней", daysText(0))
    }

    @Test
    fun shareTextHasPeriodsAndStreak() {
        val today = d(2026, 11, 22)
        val stats = ListenStats(streak = Streak().visit(today)).add(today, 3903)
        val text = shareText(stats.totals(today), stats.week(today), stats.streak)
        assertTrue(text.startsWith("Моя статистика прослушиваний в Plastinka"))
        assertTrue(text.contains("Сегодня: 01 ч 05 м 03 с"))
        assertTrue(text.contains("Вс 1ч 5м"))
        assertTrue(text.contains("Серия: 1 день, рекорд: 1 день"))
        assertFalse(text.contains("Яндекс"))
    }

    // ------------------------------------------------------------ формат файла

    @Test
    fun jsonIsByteForByteLikeDesktop() {
        val day = d(2026, 12, 4)
        val stats = ListenStats(streak = Streak(1, 1, day)).add(day, 100)
        assertEquals(
            """{"days":{"2026-12-04":100},"prev":0,"streak":{"best":1,"count":1,"last":"2026-12-04"},"v":1}""",
            encodeListen(stats),
        )
        // Серии нет — `last` пропущен; пустой файл.
        assertEquals("""{"days":{},"prev":0,"streak":{"best":0,"count":0},"v":1}""", encodeListen(ListenStats()))
        // Ключи дней по порядку, годы вне 0000–9999 не пишутся.
        val many = ListenStats(previousSession = 7)
            .add(d(2026, 12, 4), 1).add(d(2024, 2, 29), 2).add(d(10000, 1, 1), 3)
        assertEquals(
            """{"days":{"2024-02-29":2,"2026-12-04":1},"prev":7,"streak":{"best":0,"count":0},"v":1}""",
            encodeListen(many),
        )
    }

    @Test
    fun desktopFileIsParsedAndRoundTrips() {
        val desktop = """{
            "v": 1,
            "days": {"2026-11-22": 3600, "2024-02-29": 7},
            "prev": 123,
            "streak": {"count": 5, "best": 10, "last": "2026-11-22"}
        }"""
        val stats = decodeListen(desktop)
        assertEquals(
            ListenStats(
                mapOf(d(2024, 2, 29) to 7L, d(2026, 11, 22) to 3600L),
                123,
                Streak(5, 10, d(2026, 11, 22)),
            ),
            stats,
        )
        assertEquals(stats, decodeListen(encodeListen(stats!!)))
    }

    @Test
    fun badDayEntriesAreSkipped() {
        val body = """{"v":1,"days":{
            "2026-11-22":60,"2026-13-01":5,"2026-02-30":6,"мусор":7,
            "2026-11-23":"x","2026-11-24":-1,"2026-11-25xx":9,"2026-11-26":2
        },"prev":4,"streak":{"count":3,"best":2,"last":"2026-11-22"}}"""
        val stats = decodeListen(body)!!
        assertEquals(mapOf(d(2026, 11, 22) to 60L, d(2026, 11, 26) to 2L), stats.days)
        assertEquals(4, stats.previousSession)
        // Рекорд подтянут до серии.
        assertEquals(3, stats.streak.count)
        assertEquals(3, stats.streak.best)
        // Неверная дата серии: серия заново, рекорд остаётся.
        val bad = decodeListen("""{"v":1,"streak":{"count":3,"best":8,"last":"2026-02-30"}}""")!!
        assertEquals(Streak(0, 8, null), bad.streak)
    }

    @Test
    fun foreignFilesAreRejected() {
        for (body in listOf(
            "не json", "", "{}", """{"v":2,"days":{}}""", """{"v":1,"days":5}""",
            """{"v":1,"prev":"x"}""", """{"v":1,"streak":{"count":"a"}}""", "[1,2,3]",
        )) {
            assertNull(body, decodeListen(body))
        }
    }

    // ------------------------------------------------------------ хранилище

    private val today = d(2026, 12, 4)

    private fun store() = ListenTimeStore(File(dir, "listen_time.json"), File(dir, "backup"))

    private fun sample(day: LocalDate, secs: Long, streak: Long, last: LocalDate) =
        ListenStats(streak = Streak(streak, streak, last)).add(day, secs)

    private fun readCopy(file: File): ListenStats? = if (file.isFile) decodeListen(file.readText()) else null

    private val main get() = File(dir, "listen_time.json")
    private val backup get() = File(dir, "backup")
    private val latest get() = File(backup, "listen_time-latest.json")

    @Test
    fun saveWritesMirrorAndDailyCopyOncePerDay() {
        val store = store()
        var stats = sample(today, 10, 1, today)
        assertTrue(store.save(stats, today))
        val daily = File(backup, "listen_time-2026-12-04.json")
        assertEquals(stats, readCopy(latest))
        assertEquals(stats, readCopy(daily))
        // Второе сохранение в тот же день: зеркало новое, дневная — первая.
        stats = stats.add(today, 5)
        assertTrue(store.save(stats, today))
        assertEquals(stats, readCopy(latest))
        assertEquals(10L, readCopy(daily)!!.days[today])
        assertEquals(stats, readCopy(main))
        assertFalse(File(backup, "listen_time-latest.json.tmp").exists())
        assertFalse(File(dir, "listen_time.json.tmp").exists())
    }

    @Test
    fun rotationKeepsThirtyDailyCopiesAndForeignFiles() {
        val store = store()
        val stats = sample(d(2026, 1, 1), 1, 1, d(2026, 1, 1))
        backup.mkdirs()
        File(backup, "notes.txt").writeText("моё")
        File(backup, "listen_time-abc.json").writeText("x")
        for (n in 0L until 40L) assertTrue(store.save(stats, d(2026, 1, 1).plusDays(n)))
        val copies = store.dailyCopies()
        assertEquals(ListenTimeStore.KEEP_DAILY, copies.size)
        assertEquals(d(2026, 1, 11), copies.first().first)
        assertEquals(d(2026, 2, 9), copies.last().first)
        assertTrue(File(backup, "notes.txt").exists())
        assertTrue(File(backup, "listen_time-abc.json").exists())
        assertTrue(latest.exists())
    }

    @Test
    fun missingMainIsRestoredFromMirror() {
        val store = store()
        val stats = sample(d(2026, 12, 3), 99, 4, d(2026, 12, 3))
        store.save(stats, today)
        main.delete()
        val loaded = store.load(today)
        assertEquals(stats, loaded.stats)
        assertTrue(loaded.restoredFrom != null)
        // Основной файл записан снова.
        assertEquals(stats, readCopy(main))
    }

    @Test
    fun brokenMainIsSetAsideAndRestored() {
        val store = store()
        val stats = sample(d(2026, 12, 3), 99, 4, d(2026, 12, 3))
        store.save(stats, today)
        main.writeText("мусор")
        val loaded = store.load(today)
        assertEquals(stats, loaded.stats)
        assertTrue(loaded.restoredFrom != null)
        assertEquals("мусор", File(dir, "listen_time.broken.json").readText())
        assertEquals(stats, readCopy(main))
    }

    @Test
    fun staleMainIsMergedWithMirror() {
        val store = store()
        val fresh = sample(d(2026, 12, 3), 500, 7, d(2026, 12, 3)).add(d(2026, 12, 2), 40)
            .let { it.copy(streak = it.streak.copy(best = 9)) }
        store.save(fresh, today)
        // Основной файл подменили старой копией.
        val old = sample(d(2026, 12, 3), 100, 2, d(2026, 12, 1)).add(d(2026, 11, 1), 7).copy(previousSession = 33)
        main.writeText(encodeListen(old))
        val loaded = store.load(today)
        assertEquals(
            mapOf(d(2026, 11, 1) to 7L, d(2026, 12, 2) to 40L, d(2026, 12, 3) to 500L),
            loaded.stats.days,
        )
        assertEquals(Streak(7, 9, d(2026, 12, 3)), loaded.stats.streak)
        assertEquals(33, loaded.stats.previousSession)
        assertTrue(loaded.restoredFrom != null)
        assertEquals(loaded.stats, readCopy(main))
    }

    @Test
    fun mirrorWithoutLossesGivesNoRestoreNotice() {
        val store = store()
        val stats = sample(d(2026, 12, 3), 99, 4, d(2026, 12, 3))
        store.save(stats, today)
        // Основной новее зеркала: слияние ничего не добавляет.
        val newer = stats.add(d(2026, 12, 3), 1)
        main.writeText(encodeListen(newer))
        val loaded = store.load(today)
        assertEquals(newer, loaded.stats)
        assertNull(loaded.restoredFrom)
        // Нет файлов вообще — тихо, ничего не создаётся.
        val empty = ListenTimeStore(File(dir, "x/listen_time.json"), File(dir, "x/backup"))
        assertEquals(ListenTimeStore.Loaded(), empty.load(today))
        assertFalse(File(dir, "x").exists())
    }

    @Test
    fun brokenMirrorFallsBackToNewestValidDailyCopy() {
        val store = store()
        val old = sample(d(2026, 12, 1), 10, 1, d(2026, 12, 1))
        val newer = sample(d(2026, 12, 2), 20, 2, d(2026, 12, 2))
        store.save(old, d(2026, 12, 1))
        store.save(newer, d(2026, 12, 2))
        store.save(newer, d(2026, 12, 3))
        latest.writeText("битое")
        File(backup, "listen_time-2026-12-03.json").writeText("битое")
        main.delete()
        val loaded = store.load(today)
        assertEquals(newer, loaded.stats)
        assertEquals(d(2026, 12, 2), loaded.restoredFrom)
        assertEquals(newer, readCopy(main))
    }

    @Test
    fun userRestoreOfSmallerCopySurvivesRestart() {
        val store = store()
        store.save(sample(d(2026, 12, 3), 5000, 9, d(2026, 12, 3)), today)
        // Меньшие данные после обычного сохранения не откатываются слиянием.
        val small = sample(d(2026, 12, 3), 60, 2, d(2026, 12, 3))
        store.save(small, today)
        val loaded = store.load(today)
        assertEquals(small, loaded.stats)
        assertNull(loaded.restoredFrom)
        // Сброс времени тоже.
        val reset = small.resetTime()
        store.save(reset, today)
        assertEquals(reset, store.load(today).stats)
    }

    @Test
    fun failedMirrorWriteRemovesStaleMirror() {
        val store = store()
        val big = sample(d(2026, 12, 3), 5000, 9, d(2026, 12, 3))
        store.save(big, today)
        // Временный файл зеркала занят каталогом: запись не удастся.
        File(backup, "listen_time-latest.json.tmp").mkdirs()
        val reset = big.resetTime()
        assertTrue(store.save(reset, today))
        assertFalse(latest.exists())
        assertEquals(reset, store.load(today).stats)
    }

    @Test
    fun hugeMainFileIsSetAside() {
        val store = store()
        main.writeBytes(ByteArray((ListenTimeStore.MAX_FILE + 1).toInt()) { ' '.code.toByte() })
        assertEquals(ListenStats(), store.load(today).stats)
        assertTrue(File(dir, "listen_time.broken.json").exists())
        assertFalse(main.exists())
    }
}
