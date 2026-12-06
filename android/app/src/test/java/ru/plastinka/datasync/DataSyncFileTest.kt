package ru.plastinka.datasync

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DataSyncFileTest {
    private val base = recordsOf(sample())

    // --------------------------------------------------------------- формат

    @Test
    fun deltaBodyIsByteForByteLikeDesktop() {
        val delta = Delta("id-1", listOf(Change.Set(deviceRecord(sample())), Change.Set(daysRecords(sample().info, sample().stats).first())))
        val expected = """{"changes":[{"change_type":"set","changes":[{"change_type":"set","field_id":"v","value":{"integer":1,"type":"integer"}},{"change_type":"set","field_id":"name","value":{"string":"Рабочий ПК","type":"string"}},{"change_type":"set","field_id":"platform","value":{"string":"windows","type":"string"}},{"change_type":"set","field_id":"updated","value":{"integer":1764870316,"type":"integer"}},{"change_type":"set","field_id":"streak","value":{"string":"{\"best\":20,\"count\":13,\"last\":\"2026-12-04\"}","type":"string"}}],"collection_id":"devices","record_id":"47f67e53787b47a7a1b8c5a51257f724"},{"change_type":"set","changes":[{"change_type":"set","field_id":"device","value":{"string":"47f67e53787b47a7a1b8c5a51257f724","type":"string"}},{"change_type":"set","field_id":"year","value":{"integer":2026,"type":"integer"}},{"change_type":"set","field_id":"days","value":{"string":"{\"12-03\":28758,\"12-04\":7950}","type":"string"}}],"collection_id":"days","record_id":"47f67e53787b47a7a1b8c5a51257f724_2026"}],"delta_id":"id-1"}"""
        assertEquals(expected, delta.toJson())
    }

    @Test
    fun deleteBodyAndEscaping() {
        val delta = Delta("x", listOf(Change.Delete("days", "abc_2026")))
        assertEquals(
            """{"changes":[{"change_type":"delete","collection_id":"days","record_id":"abc_2026"}],"delta_id":"x"}""",
            delta.toJson(),
        )
        assertEquals("\"a\\\"b\\\\c\\n\\t\\u0001\u007f\"", jsonQuote("a\"b\\c\n\t\u0001\u007f"))
    }

    @Test
    fun streakTextWithoutSeriesHasNoLast() {
        assertEquals("""{"best":0,"count":0}""", streakText(ru.plastinka.data.Streak()))
        assertEquals(
            """{"best":20,"count":13,"last":"2026-12-04"}""",
            streakText(sample().stats.streak),
        )
    }

    @Test
    fun daysAreSplitByYearAndOddYearsSkipped() {
        val dev = device(ID, "ПК", d(2025, 12, 31) to 5, d(2026, 1, 1) to 7, d(2026, 1, 2) to 9, d(10000, 1, 1) to 3)
        val records = daysRecords(dev.info, dev.stats)
        assertEquals(listOf("${ID}_2025", "${ID}_2026"), records.map { it.id })
        assertEquals("""{"01-01":7,"01-02":9}""", records[1].text("days"))
        assertEquals(2026L, records[1].int("year"))
    }

    // --------------------------------------------------------------- разбор

    @Test
    fun snapshotBuiltFromRecordsGivesTheSameDevice() {
        val snapshot = parseSnapshot(snapshotJson(base))
        assertEquals(7L, snapshot.revision)
        val decoded = decode(snapshot.records, OTHER_ID)
        assertEquals(sample(), decoded.others[ID])
        assertNull(decoded.own)
    }

    @Test
    fun roundTripThroughRecords() {
        val decoded = decode(base, OTHER_ID)
        assertEquals(sample(), decoded.others[ID])
    }

    @Test
    fun ownRecordsBecomeTheBackup() {
        val decoded = decode(base, ID)
        assertTrue(decoded.others.isEmpty())
        val own = decoded.own!!
        assertEquals(sample().stats.days, own.days)
        assertEquals(sample().stats.streak, own.streak)
        assertEquals(listOf("${ID}_2026"), decoded.ownDaysIds)
    }

    private fun others(records: List<Record>) = decode(records, OTHER_ID).others

    private fun editDevice(edit: (Record) -> Record): Map<String, DeviceStats> =
        others(base.mapIndexed { i, r -> if (i == 0) edit(r) else r })

    private fun editDays(edit: (Record) -> Record): Int? =
        others(base.mapIndexed { i, r -> if (i == 1) edit(r) else r })[ID]?.stats?.days?.size

    @Test
    fun brokenDeviceRecordsAreSkipped() {
        assertTrue(editDevice { it.with("v", FieldValue.Num(2)) }.isEmpty())
        assertTrue(editDevice { it.with("updated", FieldValue.Text("now")) }.isEmpty())
        assertTrue(editDevice { it.with("updated", FieldValue.Num(-1)) }.isEmpty())
        assertTrue(editDevice { it.with("streak", FieldValue.Text("не json")) }.isEmpty())
        assertTrue(
            editDevice { it.with("streak", FieldValue.Text("""{"count":1,"best":1,"last":"вчера"}""")) }.isEmpty(),
        )
        assertTrue(editDevice { it.copy(id = "short") }.isEmpty())
        assertTrue(editDevice { it.copy(id = ID.uppercase()) }.isEmpty())
        assertEquals(1, editDevice { it }.size)
    }

    @Test
    fun brokenDaysRecordsAreSkippedButDeviceStays() {
        assertEquals(2, editDays { it })
        assertEquals(0, editDays { it.with("days", FieldValue.Text("""{"13-40":5}""")) })
        assertEquals(0, editDays { it.with("days", FieldValue.Text("""{"02-30":5}""")) })
        assertEquals(0, editDays { it.with("days", FieldValue.Text("""{"12-04":-1}""")) })
        assertEquals(0, editDays { it.with("days", FieldValue.Text("""{"12-04":"x"}""")) })
        assertEquals(0, editDays { it.with("device", FieldValue.Text(OTHER_ID)) })
        assertEquals(0, editDays { it.with("year", FieldValue.Num(2025)) })
        assertEquals(0, editDays { it.with("days", FieldValue.Text("[]")) })
        // Запись больше 366 дней — не наша.
        val many = (1..12).flatMap { m -> (1..31).map { "\"%02d-%02d\":1".format(m, it) } }.joinToString(",", "{", "}")
        assertEquals(0, editDays { it.with("days", FieldValue.Text(many)) })
    }

    @Test
    fun oversizedFieldsAreSkipped() {
        val huge = "x".repeat(MAX_FIELD + 1)
        assertEquals(0, editDays { it.with("days", FieldValue.Text(huge)) })
        assertTrue(editDevice { it.with("streak", FieldValue.Text(huge)) }.isEmpty())
        // Многобайтные знаки считаются в байтах: 100 000 букв «я» — 200 000 байт, влезает; 150 000 — нет.
        val fits = "я".repeat(100_000)
        assertTrue(fitsField(fits))
        assertFalse(fitsField("я".repeat(150_000)))
    }

    @Test
    fun atMostFiftyDevices() {
        val records = (0 until 60).flatMap { n ->
            recordsOf(device("%032x".format(n), "Н", d(2026, 12, 4) to 1))
        }
        val decoded = decode(records, ID)
        assertEquals(MAX_DEVICES, decoded.others.size)
        // Отбор стабилен: первые по идентификатору.
        assertTrue(decoded.others.containsKey("%032x".format(0)))
        assertFalse(decoded.others.containsKey("%032x".format(59)))
    }

    @Test
    fun nameIsCleanedAndLimited() {
        var records = base
        records = records.mapIndexed { i, r ->
            if (i == 0) r.with("name", FieldValue.Text("а".repeat(200))).with("platform", FieldValue.Text("x".repeat(100))) else r
        }
        val device = decode(records, OTHER_ID).others.getValue(ID)
        assertEquals(MAX_NAME_CHARS, device.info.name.codePointCount(0, device.info.name.length))
        assertEquals(MAX_PLATFORM_CHARS, device.info.platform.length)
        // Управляющие и направляющие символы — пробелы, края обрезаны.
        assertEquals("а б в", cleanText("‮ а\u0007б в \n"))
        assertNull(cleanText(" \t"))
        val blank = base.mapIndexed { i, r -> if (i == 0) r.with("name", FieldValue.Text("  ")) else r }
        assertEquals(FALLBACK_NAME, decode(blank, OTHER_ID).others.getValue(ID).info.name)
    }

    @Test
    fun bestIsNotBelowCountAndLastIsOptional() {
        val records = base.mapIndexed { i, r ->
            if (i == 0) r.with("streak", FieldValue.Text("""{"count":13,"best":1}""")) else r
        }
        val streak = decode(records, OTHER_ID).others.getValue(ID).stats.streak
        assertEquals(Triple(13L, 13L, null), Triple(streak.count, streak.best, streak.last))
    }

    @Test
    fun fingerprintIgnoresUpdatedOnly() {
        var dev = sample()
        val before = fingerprint(deviceRecord(dev))
        dev = dev.copy(updated = dev.updated + 100)
        assertEquals(before, fingerprint(deviceRecord(dev)))
        dev = dev.copy(stats = dev.stats.copy(streak = dev.stats.streak.copy(count = dev.stats.streak.count + 1)))
        assertNotEquals(before, fingerprint(deviceRecord(dev)))
        val a = daysRecords(dev.info, dev.stats).first()
        val b = daysRecords(dev.info, dev.stats.add(d(2026, 12, 4), 1)).first()
        assertNotEquals(fingerprint(a), fingerprint(b))
    }
}
