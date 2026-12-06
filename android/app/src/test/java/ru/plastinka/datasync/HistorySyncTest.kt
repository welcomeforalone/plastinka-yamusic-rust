package ru.plastinka.datasync

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.HistoryDay
import ru.plastinka.data.HistoryGroup
import ru.plastinka.data.LocalPlay
import ru.plastinka.data.Track
import ru.plastinka.data.mergeHistory
import java.nio.file.Files
import java.time.LocalDate
import java.time.ZoneId
import java.util.TreeMap

private const val NOW = 1_800_000_000L
private const val HTOKEN = "y0_super-secret-token"
private const val REFERENCE =
    """[{"t":"12345","a":"678","at":1764870316,"c":{"k":"liked"}},{"t":"999","at":1764870500,"c":{"k":"playlist","owner":"1234","kind":"1000","title":"Утро \"раннее\""}}]"""

private fun play(t: String, at: Long = 1_764_870_316, context: HistoryContext = HistoryContext.Liked, album: String? = null) =
    SyncedPlay(t, album, at, context)

private fun track(id: String, title: String = "Песня $id") =
    Track(id, title, emptyList(), null, null, null, true, null)

/** Поддельная база истории в памяти: ревизия, записи, журнал вызовов. */
private class HistoryMock : DataSyncTransport {
    /** `null` — базы нет (404). */
    var revision: Long? = null
    val records = TreeMap<String, Record>()
    val log = ArrayList<String>()
    val pushed = ArrayList<Delta>()
    var conflicts = 0
    var failInfo: SyncError? = null

    fun calls(name: String) = log.count { it == name }

    fun put(record: Record) {
        revision = (revision ?: 0) + 1
        records[record.id] = record
    }

    override suspend fun info(token: String): Long? {
        log += "info"
        failInfo?.let { throw SyncFailure(it) }
        return revision
    }

    override suspend fun create(token: String) {
        log += "create"
        if (revision == null) revision = 1
    }

    override suspend fun snapshot(token: String): Snapshot {
        log += "snapshot"
        val current = revision ?: throw SyncFailure(SyncError.NotFound)
        return Snapshot(current, records.values.toList())
    }

    override suspend fun push(token: String, revision: Long, delta: Delta): Long? {
        log += "push"
        val current = this.revision ?: throw SyncFailure(SyncError.NotFound)
        if (conflicts > 0) {
            conflicts--
            this.revision = current + 1
            throw SyncFailure(SyncError.Conflict)
        }
        if (revision != current) throw SyncFailure(SyncError.Conflict)
        for (change in delta.changes) {
            if (change is Change.Set) records[change.record.id] = change.record
        }
        this.revision = current + 1
        pushed += delta
        return this.revision
    }
}

class HistorySyncTest {
    private val me = DeviceInfo(ID, "Мой телефон", "android")
    private val other = DeviceInfo(OTHER_ID, "Рабочий ПК", "windows")

    private fun env(mock: HistoryMock) = HistorySyncEnv(mock, me)

    private fun run(
        mock: HistoryMock,
        state: HistoryState,
        plays: List<SyncedPlay>,
        download: Boolean = true,
        now: Long = NOW,
    ): HistoryReport = runBlocking { env(mock).sync(HTOKEN, state, plays, download, now) }

    private fun fields(record: Record) = record.fields.map { it.first }

    // ---------------------------------------------------------------- кодирование

    @Test
    fun encodingMatchesTheReferenceString() {
        val text = encodePlays(
            listOf(
                play("12345", 1_764_870_316, HistoryContext.Liked, album = "678"),
                play("999", 1_764_870_500, HistoryContext.Playlist("1234", "1000", "Утро \"раннее\"")),
            ),
        )
        assertEquals(REFERENCE, text)
    }

    @Test
    fun everyContextKindIsEncodedInOrder() {
        val text = encodePlays(
            listOf(
                play("1", context = HistoryContext.Wave),
                play("2", context = HistoryContext.Album("7", "Диск")),
                play("3", context = HistoryContext.Artist("5", "Исполнитель")),
                play("4", context = HistoryContext.Other("Поиск")),
                play("5", context = HistoryContext.Playlist("1", "2", "Т")),
            ),
        )
        assertEquals(
            """[{"t":"1","at":1764870316,"c":{"k":"wave"}},""" +
                """{"t":"2","at":1764870316,"c":{"k":"album","id":"7","title":"Диск"}},""" +
                """{"t":"3","at":1764870316,"c":{"k":"artist","id":"5","name":"Исполнитель"}},""" +
                """{"t":"4","at":1764870316,"c":{"k":"other","title":"Поиск"}},""" +
                """{"t":"5","at":1764870316,"c":{"k":"playlist","owner":"1","kind":"2","title":"Т"}}]""",
            text,
        )
    }

    @Test
    fun escapingFollowsSerdeJson() {
        val text = encodePlays(listOf(play("1", context = HistoryContext.Other("а/б \\ \n\t\r\b\u000c \u0001 \"q\""))))
        assertEquals(
            """[{"t":"1","at":1764870316,"c":{"k":"other","title":"а/б \\ \n\t\r\b\f \u0001 \"q\""}}]""",
            text,
        )
    }

    @Test
    fun onlyTheLast200PlaysAreEncodedOldestFirst() {
        val plays = (1..250).map { play("t$it", 1_764_870_000L + it) }
        val parsed = parsePlays(encodePlays(plays), NOW)
        assertNotNull(parsed)
        assertEquals(200, parsed?.size)
        assertEquals("t51", parsed?.first()?.trackId)
        assertEquals("t250", parsed?.last()?.trackId)
    }

    @Test
    fun ownPlaysUseSecondsAndSkipUndatedEntries() {
        val local = listOf(
            LocalPlay(track("1").copy(albumId = "9"), HistoryContext.Liked, LocalDate.of(2025, 12, 4), 1_764_870_316_999),
            LocalPlay(track("2"), HistoryContext.Wave, LocalDate.of(2025, 12, 4), 0),
        )
        val plays = ownPlays(local)
        assertEquals(listOf(SyncedPlay("1", "9", 1_764_870_316, HistoryContext.Liked)), plays)
    }

    @Test
    fun recordHasFieldsInOrderWithTheirTypes() {
        val record = playsRecord(me, 1_764_870_316, listOf(play("1")))
        assertEquals(PLAYS, record.collection)
        assertEquals(ID, record.id)
        assertEquals(listOf("v", "device", "name", "platform", "updated", "plays"), fields(record))
        assertEquals(1L, record.int("v"))
        assertEquals(ID, record.text("device"))
        assertEquals("android", record.text("platform"))
        assertEquals(1_764_870_316L, record.int("updated"))
        assertTrue(record.text("plays")?.startsWith("[{\"t\":\"1\"") == true)
    }

    @Test
    fun deltaBodyUsesThePlaysCollection() {
        val delta = Delta("d", listOf(Change.Set(playsRecord(me, 5, listOf(play("1"))))))
        assertTrue(delta.toJson().contains("\"collection_id\":\"plays\""))
    }

    // ---------------------------------------------------------------- разбор

    @Test
    fun roundTripKeepsEverything() {
        val plays = listOf(
            play("1", 1_764_870_316, HistoryContext.Liked, album = "5"),
            play("2", 1_764_870_400, HistoryContext.Playlist("10", "20", "Утро \"раннее\"")),
            play("3", 1_764_870_500, HistoryContext.Album("7", "Диск")),
            play("4", 1_764_870_600, HistoryContext.Artist("8", "Имя")),
            play("5", 1_764_870_700, HistoryContext.Other("Поиск")),
            play("6", 1_764_870_800, HistoryContext.Wave),
        )
        assertEquals(plays, parsePlays(encodePlays(plays), NOW))
    }

    @Test
    fun badPositionsAreSkippedOneByOne() {
        val text = """[
            {"at":1764870316,"c":{"k":"liked"}},
            {"t":"1","c":{"k":"liked"}},
            {"t":"2","at":1500000000,"c":{"k":"liked"}},
            {"t":"3","at":${NOW + 86_401},"c":{"k":"liked"}},
            {"t":"4","at":"1764870316","c":{"k":"liked"}},
            5,
            {"t":"ok","at":${NOW + 86_000},"c":{"k":"liked"}}
        ]"""
        val plays = parsePlays(text, NOW)
        assertEquals(listOf("ok"), plays?.map { it.trackId })
    }

    @Test
    fun brokenOrTooLargeOrNonArrayTextIsRejected() {
        assertNull(parsePlays("не json", NOW))
        assertNull(parsePlays("""{"t":"1"}""", NOW))
        assertNull(parsePlays(" ".repeat(MAX_FIELD + 1) + "[]", NOW))
        assertEquals(emptyList<SyncedPlay>(), parsePlays("[]", NOW))
    }

    @Test
    fun unknownOrIncompleteContextBecomesOther() {
        val text = """[
            {"t":"1","at":1764870316,"c":{"k":"podcast","title":"Подкасты"}},
            {"t":"2","at":1764870316,"c":{"k":"playlist","owner":"1","title":"Без номера"}},
            {"t":"3","at":1764870316,"c":{"k":"album","title":"Без id"}},
            {"t":"4","at":1764870316,"c":{"k":"artist"}},
            {"t":"5","at":1764870316}
        ]"""
        val contexts = parsePlays(text, NOW)?.map { it.context }
        assertEquals(
            listOf(
                HistoryContext.Other("Подкасты"),
                HistoryContext.Other("Без номера"),
                HistoryContext.Other("Без id"),
                HistoryContext.Other(HISTORY_OTHER_TITLE),
                HistoryContext.Other(HISTORY_OTHER_TITLE),
            ),
            contexts,
        )
    }

    @Test
    fun historyContextIsWrittenAsOtherAndParsedBack() {
        val text = encodePlays(listOf(play("1", context = HistoryContext.History)))
        assertTrue(text, text.contains("""{"k":"other","title":"История"}"""))
        assertEquals(HistoryContext.History, parsePlays(text, NOW)?.single()?.context)
        fun parse(c: String) = parsePlays("""[{"t":"1","at":1764870316,"c":$c}]""", NOW)?.single()?.context
        assertEquals(HistoryContext.History, parse("""{"k":"history"}"""))
        assertEquals(HistoryContext.History, parse("""{"k":"other","title":"  История "}"""))
        assertEquals(HistoryContext.Other("Поиск"), parse("""{"k":"other","title":"Поиск"}"""))
        // Старый Android: незнакомый `k` с `title` даёт Other(title).
        assertEquals(HistoryContext.Other("Что-то"), parse("""{"k":"unknown","title":"Что-то"}"""))
    }

    private fun remote(
        id: String = OTHER_ID,
        v: Long = 1,
        device: String = id,
        plays: String = REFERENCE,
        name: String = "Рабочий ПК",
    ) = Record(
        PLAYS,
        id,
        listOf(
            "v" to FieldValue.Num(v),
            "device" to FieldValue.Text(device),
            "name" to FieldValue.Text(name),
            "platform" to FieldValue.Text("windows"),
            "updated" to FieldValue.Num(1_764_870_316),
            "plays" to FieldValue.Text(plays),
        ),
    )

    @Test
    fun foreignRecordIsReadAndOwnIsSkipped() {
        val list = parseDevicePlaysList(listOf(remote(), remote(id = ID)), ID, NOW)
        assertEquals(1, list.size)
        assertEquals(OTHER_ID, list.first().info.id)
        assertEquals("Рабочий ПК", list.first().info.name)
        assertEquals(2, list.first().plays.size)
    }

    @Test
    fun badRecordsAreSkippedWhole() {
        val list = parseDevicePlaysList(
            listOf(
                remote(v = 2),
                remote(device = THIRD_ID),
                remote(plays = "[1,"),
                remote(plays = "{}"),
                remote(plays = " ".repeat(MAX_FIELD + 1) + "[]"),
                remote(id = "не-id", device = "не-id"),
            ),
            ID,
            NOW,
        )
        assertEquals(emptyList<DevicePlays>(), list)
    }

    @Test
    fun noMoreThan50DevicesAndNameIsCleaned() {
        val many = (0 until 60).map { n -> "%032x".format(n + 1).let { remote(id = it) } }
        assertEquals(MAX_DEVICES, parseDevicePlaysList(many, ID, NOW).size)
        val noisy = parseDevicePlaysList(listOf(remote(name = "  \n\t  ")), ID, NOW)
        assertEquals(FALLBACK_NAME, noisy.first().info.name)
        val long = parseDevicePlaysList(listOf(remote(name = "я".repeat(100))), ID, NOW)
        assertEquals(MAX_NAME_CHARS, long.first().info.name.length)
    }

    @Test
    fun noMoreThan200PlaysAreReadPerDevice() {
        val plays = (1..250).joinToString(",", "[", "]") { """{"t":"$it","at":1764870316,"c":{"k":"liked"}}""" }
        val list = parseDevicePlaysList(listOf(remote(plays = plays)), ID, NOW)
        assertEquals(200, list.first().plays.size)
    }

    // ---------------------------------------------------------------- цикл

    @Test
    fun firstCycleCreatesNothingButUploadsAndDownloads() {
        val mock = HistoryMock().also { it.revision = 5 }
        mock.put(remote())
        val state = HistoryState()
        val report = run(mock, state, listOf(play("1")))
        assertNull(report.error)
        assertTrue(report.uploaded)
        assertEquals(1, mock.pushed.size)
        val record = mock.records[ID]
        assertNotNull(record)
        assertEquals("Мой телефон", record?.text("name"))
        assertEquals(NOW, record?.int("updated"))
        assertEquals(1, mock.calls("snapshot"))
        assertEquals(listOf(OTHER_ID), report.devices.map { it.info.id })
        assertNotNull(state.cache.own)
        assertEquals(NOW, state.cache.uploadedAt)
        // Токен в отчёте не светится.
        assertFalse(report.toString().contains("super-secret"))
    }

    @Test
    fun repeatWithoutChangesWritesNothingAndSkipsTheSnapshot() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        val revision = mock.revision
        val second = run(mock, state, listOf(play("1")), now = NOW + 1000)
        assertNull(second.error)
        assertFalse(second.uploaded)
        assertEquals(1, mock.pushed.size)
        assertEquals(1, mock.calls("snapshot"))
        assertEquals(revision, mock.revision)
        // `updated` у записи прежнее: время выгрузки изменением не считается.
        assertEquals(NOW, mock.records[ID]?.int("updated"))
    }

    @Test
    fun changedJournalIsUploadedAgainAndStillNoSnapshot() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        val second = run(mock, state, listOf(play("1"), play("2", 1_764_870_400)), now = NOW + 1000)
        assertTrue(second.uploaded)
        assertEquals(2, mock.pushed.size)
        assertEquals(1, mock.calls("snapshot"))
        assertEquals(NOW + 1000, mock.records[ID]?.int("updated"))
    }

    @Test
    fun conflictIsRetriedAndThenTheSnapshotIsRefreshed() {
        val mock = HistoryMock().also { it.revision = 5 }
        mock.conflicts = 1
        val state = HistoryState()
        val report = run(mock, state, listOf(play("1")))
        assertNull(report.error)
        assertTrue(report.uploaded)
        assertEquals(2, mock.calls("push"))
        assertNotNull(mock.records[ID])
    }

    @Test
    fun threeConflictsInARowReportAWriteFailure() {
        val mock = HistoryMock().also { it.revision = 5 }
        mock.conflicts = 3
        val report = run(mock, HistoryState(), listOf(play("1")))
        assertEquals(SyncError.WriteFailed, report.error)
        assertEquals(3, mock.calls("push"))
    }

    @Test
    fun changedRevisionDownloadsTheSnapshotAgain() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        mock.put(remote())
        val report = run(mock, state, listOf(play("1")), now = NOW + 1000)
        assertEquals(2, mock.calls("snapshot"))
        assertEquals(listOf(OTHER_ID), report.devices.map { it.info.id })
    }

    @Test
    fun missingBaseIsCreated() {
        val mock = HistoryMock()
        val report = run(mock, HistoryState(), listOf(play("1")))
        assertNull(report.error)
        assertEquals(1, mock.calls("create"))
        assertTrue(report.uploaded)
        assertNotNull(mock.records[ID])
    }

    @Test
    fun baseDeletedAfterInfoIsRecreatedOnce() {
        val mock = object : DataSyncTransport {
            val inner = HistoryMock().also { it.revision = 5 }
            var dropped = false

            override suspend fun info(token: String): Long? = inner.info(token)
            override suspend fun create(token: String) = inner.create(token)
            override suspend fun snapshot(token: String): Snapshot = inner.snapshot(token)
            override suspend fun push(token: String, revision: Long, delta: Delta): Long? {
                if (!dropped) {
                    dropped = true
                    inner.revision = null
                    inner.records.clear()
                }
                return inner.push(token, revision, delta)
            }
        }
        val report = runBlocking { HistorySyncEnv(mock, me).sync(HTOKEN, HistoryState(), listOf(play("1"))) }
        assertNull(report.error)
        assertEquals(1, mock.inner.calls("create"))
        assertNotNull(mock.inner.records[ID])
    }

    @Test
    fun emptyJournalIsNotUploaded() {
        val mock = HistoryMock().also { it.revision = 5 }
        val report = run(mock, HistoryState(), emptyList())
        assertFalse(report.uploaded)
        assertEquals(0, mock.calls("push"))
        assertEquals(1, mock.calls("snapshot"))
    }

    @Test
    fun uploadOnlyWithoutChangesDoesNotTouchTheNetwork() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        mock.log.clear()
        val report = run(mock, state, listOf(play("1")), download = false)
        assertNull(report.error)
        assertEquals(emptyList<String>(), mock.log)
        // Пустой журнал тоже не выгружается.
        assertEquals(emptyList<String>(), run(mock, HistoryState(), emptyList(), download = false).let { mock.log.toList() })
    }

    @Test
    fun uploadOnlyWritesWithoutTheSnapshotAndKeepsTheCacheFresh() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        val report = run(mock, state, listOf(play("1"), play("2", 1_764_870_400)), download = false, now = NOW + 5)
        assertTrue(report.uploaded)
        assertEquals(1, mock.calls("snapshot"))
        assertEquals(mock.revision, state.cache.revision)
        // Свежий кэш: следующий полный цикл снимок не качает.
        run(mock, state, listOf(play("1"), play("2", 1_764_870_400)), now = NOW + 6)
        assertEquals(1, mock.calls("snapshot"))
    }

    @Test
    fun uploadOnlyWithAStaleCacheLeavesTheNextFullCycleToDownload() {
        val mock = HistoryMock().also { it.revision = 5 }
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        mock.put(remote())
        run(mock, state, listOf(play("1"), play("2", 1_764_870_400)), download = false, now = NOW + 5)
        assertEquals(1, mock.calls("snapshot"))
        val full = run(mock, state, listOf(play("1"), play("2", 1_764_870_400)), now = NOW + 6)
        assertEquals(2, mock.calls("snapshot"))
        assertEquals(listOf(OTHER_ID), full.devices.map { it.info.id })
    }

    @Test
    fun failureKeepsTheLastKnownDevices() {
        val mock = HistoryMock().also { it.revision = 5 }
        mock.put(remote())
        val state = HistoryState()
        run(mock, state, listOf(play("1")))
        mock.failInfo = SyncError.RateLimited
        val report = run(mock, state, listOf(play("1")), now = NOW + 5)
        assertEquals(SyncError.RateLimited, report.error)
        assertEquals(listOf(OTHER_ID), report.devices.map { it.info.id })
    }

    @Test
    fun deniedErrorIsPassedThrough() {
        val mock = HistoryMock().also { it.revision = 5 }
        mock.failInfo = SyncError.Denied
        assertEquals(SyncError.Denied, run(mock, HistoryState(), listOf(play("1"))).error)
    }

    // ---------------------------------------------------------------- кэш

    @Test
    fun cacheRoundTripsThroughAFile() {
        val dir = Files.createTempDirectory("history-cache").toFile()
        try {
            val file = dir.resolve(HistoryCache.FILE_NAME)
            val plays = listOf(play("1", album = "5"), play("2", 1_764_870_400, HistoryContext.Other("Т")))
            val cache = HistoryCache(
                revision = 7,
                own = -123456789,
                uploadedAt = NOW,
                devices = mapOf(OTHER_ID to DevicePlays(other, 1_764_870_316, plays)),
            )
            assertTrue(cache.saveTo(file))
            assertFalse(dir.resolve(HistoryCache.FILE_NAME + ".tmp").exists())
            assertEquals(cache, HistoryCache.loadFrom(file, NOW))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun brokenOrForeignCacheIsEmpty() {
        val dir = Files.createTempDirectory("history-cache").toFile()
        try {
            val file = dir.resolve(HistoryCache.FILE_NAME)
            assertEquals(HistoryCache(), HistoryCache.loadFrom(file, NOW))
            file.writeText("{оборванный")
            assertEquals(HistoryCache(), HistoryCache.loadFrom(file, NOW))
            file.writeText("""{"v":9,"revision":3}""")
            assertEquals(HistoryCache(), HistoryCache.loadFrom(file, NOW))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun brokenDeviceInTheCacheIsSkippedAndTheRestKept() {
        val good = DevicePlays(other, 5, listOf(play("1")))
        val text = HistoryCache(revision = 3, devices = mapOf(OTHER_ID to good)).toJson()
            .replace("\"devices\":{", "\"devices\":{\"не-id\":{\"plays\":\"[]\"},\"$THIRD_ID\":{\"plays\":5},")
        val loaded = HistoryCache.fromJson(text, NOW)
        assertEquals(3L, loaded.revision)
        assertEquals(listOf(OTHER_ID), loaded.devices.keys.toList())
    }

    @Test
    fun forgettingTheBaseClearsRevisionFingerprintAndDevices() {
        val cache = HistoryCache(revision = 1, own = 2, uploadedAt = 3, devices = mapOf(OTHER_ID to DevicePlays(other, 0, emptyList())))
        val forgotten = cache.forgetRemote()
        assertNull(forgotten.revision)
        assertNull(forgotten.own)
        assertTrue(forgotten.devices.isEmpty())
        assertEquals(3L, forgotten.uploadedAt)
    }

    // ---------------------------------------------------------------- слияние

    private val utc: ZoneId = ZoneId.of("UTC")
    private val day = LocalDate.of(2025, 12, 4)

    @Test
    fun theNewestPlayOfATrackWinsWithItsDeviceLabel() {
        val own = listOf(LocalPlay(track("1"), HistoryContext.Liked, day, 1_764_870_000_000))
        val remotePlays = DevicePlays(other, 0, listOf(play("1", 1_764_870_316)))
        val merged = mergeShared(own, listOf(remotePlays), mapOf("1" to track("1")), utc)
        val days = mergeHistory(emptyList(), merged)
        assertEquals(1, days.size)
        val group = days.first().groups.first()
        assertEquals(listOf("1"), group.tracks.map { it.id })
        assertEquals("Рабочий ПК", group.devices["1"])
    }

    @Test
    fun anOwnerNewerPlayHasNoLabel() {
        val own = listOf(LocalPlay(track("1"), HistoryContext.Liked, day, 1_764_870_900_000))
        val remotePlays = DevicePlays(other, 0, listOf(play("1", 1_764_870_316)))
        val days = mergeHistory(emptyList(), mergeShared(own, listOf(remotePlays), mapOf("1" to track("1")), utc))
        val group = days.first().groups.first()
        assertEquals(listOf("1"), group.tracks.map { it.id })
        assertTrue(group.devices.isEmpty())
    }

    @Test
    fun trackWithoutAModelIsNotShown() {
        val remotePlays = DevicePlays(other, 0, listOf(play("1"), play("2", 1_764_870_400)))
        val merged = mergeShared(emptyList(), listOf(remotePlays), mapOf("2" to track("2")), utc)
        assertEquals(listOf("2"), merged.map { it.track.id })
        assertEquals(listOf("Рабочий ПК"), merged.map { it.device })
    }

    @Test
    fun dayIsLocalAndDifferentDevicesMergeIntoOneJournal() {
        // 23:30 по UTC — 4 декабря, а в Токио уже 5-е.
        val at = 1_764_891_000L
        val tokyo = ZoneId.of("Asia/Tokyo")
        val a = DevicePlays(other, 0, listOf(play("1", at)))
        val b = DevicePlays(DeviceInfo(THIRD_ID, "Планшет", "android"), 0, listOf(play("2", at + 60)))
        val models = mapOf("1" to track("1"), "2" to track("2"))
        assertEquals(LocalDate.of(2025, 12, 4), mergeShared(emptyList(), listOf(a), models, utc).first().date)
        assertEquals(LocalDate.of(2025, 12, 5), mergeShared(emptyList(), listOf(a), models, tokyo).first().date)
        val days = mergeHistory(emptyList(), mergeShared(emptyList(), listOf(a, b), models, utc))
        val group = days.first().groups.first()
        // Свежие первыми; у каждого трека своя подпись.
        assertEquals(listOf("2", "1"), group.tracks.map { it.id })
        assertEquals("Планшет", group.devices["2"])
        assertEquals("Рабочий ПК", group.devices["1"])
    }

    @Test
    fun serverCopyOfTheSameTrackSameDayIsReplaced() {
        val server = listOf(
            HistoryDay(day, listOf(HistoryGroup(HistoryContext.Wave, listOf(track("1"), track("9"))))),
        )
        val remotePlays = DevicePlays(other, 0, listOf(play("1", 1_764_870_316)))
        val days = mergeHistory(server, mergeShared(emptyList(), listOf(remotePlays), mapOf("1" to track("1")), utc))
        val groups = days.single().groups
        assertEquals(listOf("1"), groups.first().tracks.map { it.id })
        assertEquals("Рабочий ПК", groups.first().devices["1"])
        assertEquals(listOf("9"), groups.last().tracks.map { it.id })
        assertTrue(groups.last().devices.isEmpty())
    }
}
