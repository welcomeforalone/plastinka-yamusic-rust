package ru.plastinka.datasync

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Streak
import java.io.File
import java.nio.file.Files
import java.util.TreeMap

private const val NOW = 1_800_000_000L
private const val TOKEN = "y0_super-secret-token"

private enum class Op { Info, Snapshot }

private class Db(var revision: Long, val records: TreeMap<Pair<String, String>, Record> = TreeMap(compareBy({ it.first }, { it.second })))

/** Поддельная база в памяти: записи, ревизия, журнал вызовов. */
private class Mock : DataSyncTransport {
    var db: Db? = null
    val errors = ArrayList<Pair<Op, SyncError>>()

    /** Столько ближайших записей ответят 409 (и кто-то «пишет» в базу). */
    var conflicts = 0
    val log = ArrayList<String>()
    val pushed = ArrayList<Delta>()

    companion object {
        fun withDb(): Mock = Mock().also { it.db = Db(5) }
    }

    fun put(record: Record) {
        db?.let {
            it.revision++
            it.records[record.collection to record.id] = record
        }
    }

    fun putDevice(device: DeviceStats) {
        recordsOf(device).forEach(::put)
    }

    fun fail(op: Op, error: SyncError) {
        errors += op to error
    }

    fun calls(name: String) = log.count { it.startsWith(name) }

    fun record(collection: String, id: String): Record? = db?.records?.get(collection to id)

    private fun enter(op: Op, line: String, token: String) {
        log += "$line $token"
        val at = errors.indexOfFirst { it.first == op }
        if (at >= 0) throw SyncFailure(errors.removeAt(at).second)
    }

    override suspend fun info(token: String): Long? {
        enter(Op.Info, "info", token)
        return db?.revision
    }

    override suspend fun create(token: String) {
        log += "create $token"
        if (db == null) db = Db(1)
    }

    override suspend fun snapshot(token: String): Snapshot {
        enter(Op.Snapshot, "snapshot", token)
        val current = db ?: throw SyncFailure(SyncError.NotFound)
        return Snapshot(current.revision, current.records.values.toList())
    }

    /** Ближайшая запись обрывается отменой (таймаут выгрузки при уходе в фон). */
    var cancelPush = false

    override suspend fun push(token: String, revision: Long, delta: Delta): Long? {
        log += "push $token"
        if (cancelPush) {
            cancelPush = false
            throw kotlinx.coroutines.CancellationException("таймаут")
        }
        val current = db ?: throw SyncFailure(SyncError.NotFound)
        if (conflicts > 0) {
            conflicts--
            current.revision++
            throw SyncFailure(SyncError.Conflict)
        }
        if (revision != current.revision) throw SyncFailure(SyncError.Conflict)
        for (change in delta.changes) {
            when (change) {
                is Change.Set -> current.records[change.record.collection to change.record.id] = change.record
                is Change.Delete -> current.records.remove(change.collection to change.id)
            }
        }
        current.revision++
        pushed += delta
        return current.revision
    }
}

class DataSyncCycleTest {
    private fun env(mock: Mock) = DataSyncEnv(mock, DeviceInfo(ID, "Это устройство", "android"))

    private fun local(): ListenStats =
        statsOf(d(2026, 12, 4) to 100).let { it.copy(streak = it.streak.visit(d(2026, 12, 4))) }

    private fun laptop() = device(OTHER_ID, "Ноутбук", d(2026, 12, 4) to 300)

    private fun run(env: DataSyncEnv, state: SyncState, stats: ListenStats, now: Long = NOW): SyncReport =
        runBlocking { env.sync(TOKEN, state, stats, now) }

    private fun ids(delta: Delta) = delta.changes.map {
        when (it) {
            is Change.Set -> "set ${it.record.collection}/${it.record.id}"
            is Change.Delete -> "delete ${it.collection}/${it.id}"
        }
    }

    @Test
    fun missingBaseIsCreatedAndEverythingIsUploaded() {
        val mock = Mock()
        val report = run(env(mock), SyncState(), local())
        assertNull(report.error)
        assertEquals(NOW, report.syncedAt)
        assertEquals(1, mock.calls("create"))
        assertEquals(1, mock.calls("push"))
        assertNotNull(mock.record("devices", ID))
        assertNotNull(mock.record("days", "${ID}_2026"))
        // Токен ушёл в транспорт, а в отчёте его нет.
        assertFalse(report.toString().contains("super-secret"))
    }

    @Test
    fun baseDeletedDuringTheCycleIsRecreatedOnce() {
        val mock = Mock.withDb()
        mock.fail(Op.Snapshot, SyncError.NotFound)
        val report = run(env(mock), SyncState(), local())
        assertNull(report.error)
        assertEquals(1, mock.calls("create"))
        assertEquals(1, mock.calls("push"))
        // Второй раз подряд — уже ошибка, без цикла из повторов.
        val again = Mock.withDb()
        again.fail(Op.Snapshot, SyncError.NotFound)
        again.fail(Op.Snapshot, SyncError.NotFound)
        val failed = run(env(again), SyncState(), local())
        assertEquals(SyncError.UnexpectedStatus(404), failed.error)
        assertEquals(1, again.calls("create"))
    }

    @Test
    fun sameRevisionMeansNoSnapshotAndNoUpload() {
        val mock = Mock.withDb()
        mock.putDevice(laptop())
        val env = env(mock)
        val state = SyncState()
        val report = run(env, state, local())
        assertNull(report.error)
        assertEquals(listOf(laptop()), report.devices)
        assertEquals(1, mock.calls("snapshot"))
        val again = run(env, state, local())
        assertNull(again.error)
        // Ревизия та же (мы знаем свою запись), своё не менялось: ни снимка, ни записи.
        assertEquals(1, mock.calls("snapshot"))
        assertEquals(1, mock.calls("push"))
        assertEquals(listOf(laptop()), again.devices)
        // Другое устройство записало — ревизия изменилась, снимок качаем.
        mock.putDevice(device(THIRD_ID, "Телефон", d(2026, 12, 4) to 5))
        val third = run(env, state, local())
        assertEquals(2, mock.calls("snapshot"))
        assertEquals(2, third.devices.size)
    }

    @Test
    fun onlyChangedOwnRecordsAreUploaded() {
        val mock = Mock.withDb()
        val env = env(mock)
        var stats = local().add(d(2025, 12, 31), 50)
        val state = SyncState()
        run(env, state, stats)
        // Первая выгрузка — всё: devices и оба года.
        assertEquals(
            listOf("set devices/$ID", "set days/${ID}_2025", "set days/${ID}_2026"),
            ids(mock.pushed[0]),
        )
        // Изменился только 2026 год: devices и он, 2025 не трогаем.
        stats = stats.add(d(2026, 12, 4), 5)
        run(env, state, stats)
        assertEquals(listOf("set devices/$ID", "set days/${ID}_2026"), ids(mock.pushed[1]))
        // Ничего не менялось — ничего не пишем.
        run(env, state, stats)
        assertEquals(2, mock.calls("push"))
        // Изменилась только серия — одна запись devices.
        stats = stats.copy(streak = stats.streak.copy(best = stats.streak.best + 1))
        run(env, state, stats)
        assertEquals(listOf("set devices/$ID"), ids(mock.pushed[2]))
    }

    @Test
    fun emptyLocalDataIsNotUploaded() {
        val mock = Mock.withDb()
        val report = run(env(mock), SyncState(), ListenStats())
        assertNull(report.error)
        assertEquals(0, mock.calls("push"))
    }

    @Test
    fun conflictsAreRetriedWithTheNewRevision() {
        val mock = Mock.withDb()
        mock.conflicts = 2
        val report = run(env(mock), SyncState(), local())
        assertNull(report.error)
        assertEquals(3, mock.calls("push"))
        // Дельта одна и та же при каждой попытке.
        assertEquals(1, mock.pushed.size)
        // После конфликта чужие данные перечитаны.
        assertEquals(2, mock.calls("snapshot"))
        assertNotNull(mock.record("devices", ID))
    }

    @Test
    fun threeConflictsInARowFailQuietly() {
        val mock = Mock.withDb()
        mock.conflicts = 3
        val env = env(mock)
        val state = SyncState()
        val report = run(env, state, local())
        assertEquals(SyncError.WriteFailed, report.error)
        assertEquals(3, mock.calls("push"))
        // Не записалось — отпечатков нет, следующий цикл запишет снова.
        val again = run(env, state, local())
        assertNull(again.error)
        assertEquals(4, mock.calls("push"))
    }

    @Test
    fun ownDaysInTheBaseRestoreLocalStats() {
        val mock = Mock.withDb()
        // В базе — больший день и более свежая серия, чем в локальном файле.
        val remote = device(ID, "Это устройство", d(2026, 12, 4) to 900, d(2026, 12, 3) to 40)
        mock.putDevice(remote.copy(stats = remote.stats.copy(streak = Streak(2, 9, d(2026, 12, 4)))))
        val env = env(mock)
        val report = run(env, SyncState(), local())
        assertNull(report.error)
        val restored = report.restored!!
        assertEquals(900L, restored.days[d(2026, 12, 4)])
        assertEquals(40L, restored.days[d(2026, 12, 3)])
        assertEquals(9L, restored.streak.best)
        assertEquals(2L, restored.streak.count)
        // Выгрузка идёт с восстановленными значениями: база не откатывается.
        val text = mock.record("days", "${ID}_2026")!!.text("days")!!
        assertTrue(text, text.contains("\"12-04\":900"))
        // Приложение уже взяло значения: второй цикл ничего не восстанавливает.
        assertNull(run(env, SyncState(), restored).restored)
    }

    @Test
    fun cancelledCycleChecksTheBackupAgain() {
        val mock = Mock.withDb()
        mock.putDevice(device(ID, "Это устройство", d(2026, 12, 4) to 900))
        val env = env(mock)
        val state = SyncState()
        // Снимок скачан, восстановление найдено, а выгрузку оборвал таймаут.
        mock.cancelPush = true
        val thrown = runCatching { run(env, state, local()) }.exceptionOrNull()
        assertTrue(thrown is kotlinx.coroutines.CancellationException)
        assertFalse(state.checked)
        // Следующий цикл снова смотрит снимок и не затирает 900 локальными 100.
        val report = run(env, state, local())
        assertNull(report.error)
        assertEquals(900L, report.restored?.days?.get(d(2026, 12, 4)))
        assertEquals(2, mock.calls("snapshot"))
        val text = mock.record("days", "${ID}_2026")!!.text("days")!!
        assertTrue(text, text.contains("\"12-04\":900"))
    }

    @Test
    fun emptyLocalFileDoesNotWipeTheBackup() {
        val mock = Mock.withDb()
        mock.putDevice(device(ID, "Это устройство", d(2026, 12, 4) to 900))
        val env = env(mock)
        // Кэш помнит ту же ревизию (файл статистики потерялся, кэш остался), но в
        // этом запуске снимок ещё не проверяли.
        val state = SyncState(Cache(revision = mock.db?.revision))
        val report = run(env, state, ListenStats())
        assertNull(report.error)
        assertEquals(900L, report.restored?.days?.get(d(2026, 12, 4)))
        assertEquals(1, mock.calls("snapshot"))
    }

    @Test
    fun resetDeletesOwnDaysAndIsNotRestored() {
        val mock = Mock.withDb()
        mock.putDevice(device(ID, "Это устройство", d(2025, 12, 31) to 50, d(2026, 12, 4) to 900))
        val env = env(mock)
        val state = SyncState()
        // Сброс: дней нет, серия остаётся.
        val afterReset = ListenStats(streak = Streak().visit(d(2026, 12, 4)))
        state.markReset()
        assertTrue(state.resetPending)
        val report = run(env, state, afterReset)
        assertNull(report.error)
        assertNull(report.restored)
        assertEquals(
            listOf("delete days/${ID}_2025", "delete days/${ID}_2026", "set devices/$ID"),
            ids(mock.pushed[0]),
        )
        assertNull(mock.record("days", "${ID}_2026"))
        assertFalse("флаг снят после удачной выгрузки", state.resetPending)
        // Дальше всё как обычно: новые секунды уходят обычной записью.
        val next = afterReset.add(d(2026, 12, 5), 7)
        assertNull(run(env, state, next).restored)
        assertNotNull(mock.record("days", "${ID}_2026"))
    }

    @Test
    fun failedResetUploadKeepsTheFlag() {
        val mock = Mock.withDb()
        mock.conflicts = 3
        val state = SyncState()
        state.markReset()
        val report = run(env(mock), state, ListenStats())
        assertEquals(SyncError.WriteFailed, report.error)
        assertTrue(state.resetPending)
    }

    @Test
    fun atMostFiftyDevicesAreKept() {
        val mock = Mock.withDb()
        for (n in 1..60) mock.putDevice(device("%032x".format(n), "Н", d(2026, 12, 4) to 1))
        assertEquals(50, run(env(mock), SyncState(), local()).devices.size)
    }

    @Test
    fun brokenForeignRecordsAreSkipped() {
        val mock = Mock.withDb()
        mock.putDevice(laptop())
        val broken = deviceRecord(device("cccccccccccccccccccccccccccccccc", "Сломанный"))
        mock.put(broken.copy(fields = broken.fields.filter { it.first != "streak" }))
        val report = run(env(mock), SyncState(), local())
        assertNull(report.error)
        assertEquals(listOf(laptop()), report.devices)
    }

    @Test
    fun errorsKeepTheCacheAndDoNotTouchLocalData() {
        val mock = Mock.withDb()
        mock.putDevice(laptop())
        val env = env(mock)
        val state = SyncState()
        run(env, state, local())
        mock.fail(Op.Info, SyncError.Denied)
        val mine = local()
        val report = run(env, state, mine, NOW + 900)
        assertEquals(SyncError.Denied, report.error)
        assertTrue(report.error!!.isDenied)
        // Кэш и время прошлой удачной синхронизации не тронуты.
        assertEquals(listOf(laptop()), report.devices)
        assertEquals(NOW, report.syncedAt)
        assertNull(report.restored)
        assertEquals(local(), mine)
    }

    @Test
    fun tokenNeverLeaksIntoReportsOrErrors() {
        val mock = Mock.withDb()
        mock.fail(Op.Info, SyncError.Unavailable)
        val report = run(env(mock), SyncState(), local())
        assertFalse(report.toString().contains(TOKEN))
        assertFalse(report.error!!.text.contains(TOKEN))
        assertFalse(SyncFailure(SyncError.Denied).message!!.contains(TOKEN))
    }

    @Test
    fun stateIsPersistedBetweenRuns() {
        val dir = Files.createTempDirectory("plastinka-datasync").toFile()
        try {
            val file = File(dir, "listen_devices.json")
            val mock = Mock.withDb()
            mock.putDevice(laptop())
            run(env(mock), SyncState.load(file), local())
            // Перезапуск видит устройства без сети.
            val restarted = SyncState.load(file)
            assertEquals(listOf(laptop()), restarted.devices())
            assertEquals(NOW, restarted.syncedAt)
        } finally {
            dir.deleteRecursively()
        }
    }
}
