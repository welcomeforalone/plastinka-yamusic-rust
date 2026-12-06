package ru.plastinka.datasync

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import ru.plastinka.data.ListenStats
import ru.plastinka.data.mergeListen
import java.io.File
import java.util.UUID

/**
 * Один цикл синхронизации через DataSync (`src/datasync/sync.rs` на десктопе).
 * Без интерфейса и без Android: расписание зовёт [DataSyncEnv.sync] и
 * показывает результат.
 *
 * Цикл: сведения о базе (404 — создать) → снимок, если ревизия не совпала с
 * кэшем (и в первом цикле запуска) → свои записи как резервная копия
 * (восстановление) → выгрузка изменившихся своих записей (409 — повтор) → кэш.
 * Ошибки не трогают локальную статистику: наружу идёт только результат.
 */

/** Сколько раз пробуем записать при устаревшей ревизии. */
const val MAX_PUSH_ATTEMPTS = 3

/** Что известно об остальных устройствах между циклами. Не потокобезопасно: цикл один за раз. */
class SyncState(
    var cache: Cache = Cache(),
    /** Куда писать кэш; `null` — только в памяти. */
    private val file: File? = null,
    /**
     * В этом запуске снимок уже скачан и свои записи в нём проверены: пока
     * этого не было, выгружать нельзя (пустой локальный файл затёр бы
     * резервную копию в базе).
     */
    var checked: Boolean = false,
) {
    /** Остальные устройства из кэша, по именам. */
    fun devices(): List<DeviceStats> = cache.deviceList()

    /** Unix-время последней удавшейся синхронизации. */
    val syncedAt: Long? get() = cache.syncedAt.takeIf { it > 0 }

    /** Статистику сбросили явно: при следующей выгрузке свои дни в базе удаляются, а не восстанавливаются. */
    fun markReset() {
        cache = cache.copy(resetPending = true)
    }

    val resetPending: Boolean get() = cache.resetPending

    /** Записывает кэш на диск (если есть файл); сбой не важен. */
    suspend fun persist() {
        val target = file ?: return
        val copy = cache
        withContext(Dispatchers.IO) { copy.saveTo(target) }
    }

    companion object {
        /** Состояние с кэшем из [file] (блокирующее чтение: звать на IO). */
        fun load(file: File?): SyncState = SyncState(file?.let(Cache::loadFrom) ?: Cache(), file)
    }
}

/** Итог цикла. Ошибка не портит остальное: [devices] — последние известные данные устройств. */
data class SyncReport(
    val devices: List<DeviceStats>,
    val syncedAt: Long?,
    val error: SyncError?,
    /** Свои дни в базе оказались больше локальных: статистика, поднятая до значений из базы. */
    val restored: ListenStats?,
)

/** Что выгрузить: изменения и таблица отпечатков после удачной записи. */
class Plan(val changes: List<Change>, val ownAfter: Map<String, Long>)

/**
 * Свои изменившиеся записи. [known] — отпечатки того, что уже в базе; [reset] —
 * после явного сброса выгружаем всё и удаляем из базы свои дни, которых теперь
 * нет ([remoteDays]).
 */
fun planOwn(
    device: DeviceInfo,
    now: Long,
    stats: ListenStats,
    known: Map<String, Long>,
    reset: Boolean,
    remoteDays: List<String>,
): Plan {
    val own = stats.copy(previousSession = 0)
    val empty = own.days.isEmpty() && own.streak.last == null
    // Пустые данные без сброса не выгружаем.
    if (empty && !reset) return Plan(emptyList(), known)
    val ownDevice = DeviceStats(device, now, own)
    val devices = deviceRecord(ownDevice)
    val days = daysRecords(device, own)
    fun isNew(record: Record) = reset || known[recordKey(record)] != fingerprint(record)
    val daysChanged = days.filter(::isNew)
    val deletes = if (reset) remoteDays.filter { id -> days.none { it.id == id } } else emptyList()
    if (!isNew(devices) && daysChanged.isEmpty() && deletes.isEmpty()) return Plan(emptyList(), known)
    val after = LinkedHashMap(known)
    val changes = ArrayList<Change>()
    for (id in deletes) {
        after.remove("$DAYS/$id")
        changes += Change.Delete(DAYS, id)
    }
    // `devices` уходит с каждой выгрузкой: в нём время обновления.
    for (record in listOf(devices) + daysChanged) {
        after[recordKey(record)] = fingerprint(record)
        changes += Change.Set(record)
    }
    return Plan(changes, after)
}

private fun maxOpt(a: Long?, b: Long?): Long? = when {
    a == null -> b
    b == null -> a
    else -> maxOf(a, b)
}

/** Синхронизация: транспорт и данные этого устройства. */
class DataSyncEnv(val transport: DataSyncTransport, val device: DeviceInfo) {

    /** Один цикл. [token] — токен Музыки; [local] — свои данные, уже прочитанные из файла. */
    suspend fun sync(
        token: String,
        state: SyncState,
        local: ListenStats,
        now: Long = System.currentTimeMillis() / 1000,
    ): SyncReport {
        var restored: ListenStats? = null
        val error = try {
            run(now, token, state, local) { restored = it }
            null
        } catch (e: SyncFailure) {
            e.error
        } catch (e: CancellationException) {
            // Цикл оборвали (таймаут выгрузки при уходе в фон, выход из аккаунта):
            // найденное восстановление своих дней до приложения не дошло. Снимок
            // в следующем цикле нужно проверить заново, иначе меньшие локальные
            // числа ушли бы в базу поверх резервной копии.
            state.checked = false
            throw e
        } catch (_: Exception) {
            SyncError.Unavailable
        }
        return SyncReport(state.devices(), state.syncedAt, error, restored)
    }

    /** Цикл; базу, которую удалили, создаёт заново и повторяет один раз. */
    private suspend fun run(now: Long, token: String, state: SyncState, local: ListenStats, onRestored: (ListenStats) -> Unit) {
        try {
            attempt(now, token, state, local, onRestored)
        } catch (e: SyncFailure) {
            if (e.error != SyncError.NotFound) throw e
            transport.create(token)
            state.cache = state.cache.forgetRemote()
            try {
                attempt(now, token, state, local, onRestored)
            } catch (again: SyncFailure) {
                if (again.error == SyncError.NotFound) throw SyncFailure(SyncError.UnexpectedStatus(404))
                throw again
            }
        }
    }

    /** Ревизия базы; базы нет — создаём (в ней ничего нет, кэш забывается). */
    private suspend fun revision(token: String, state: SyncState): Long {
        transport.info(token)?.let { return it }
        transport.create(token)
        state.cache = state.cache.forgetRemote()
        return transport.info(token) ?: throw SyncFailure(SyncError.InvalidResponse)
    }

    private suspend fun attempt(
        now: Long,
        token: String,
        state: SyncState,
        local: ListenStats,
        onRestored: (ListenStats) -> Unit,
    ) {
        val revision = revision(token, state)
        val reset = state.cache.resetPending
        var effective = local
        var base = revision
        var remoteDays: List<String> = emptyList()
        // Снимок нужен, если ревизия изменилась, в этом запуске его ещё не было
        // (проверка резервной копии) или после сброса (что удалять).
        if (reset || state.cache.revision != revision || !state.checked) {
            val snapshot = transport.snapshot(token)
            base = snapshot.revision?.let { maxOf(it, revision) } ?: revision
            val decoded = decode(snapshot.records, device.id)
            state.cache = state.cache.copy(devices = decoded.others, revision = base)
            state.checked = true
            remoteDays = decoded.ownDaysIds
            // Свои записи в базе — резервная копия: берём максимум по дню.
            val remote = decoded.own
            if (!reset && remote != null) {
                val merged = mergeListen(local, remote)
                if (merged != local) {
                    onRestored(merged)
                    effective = merged
                }
            }
        }

        val plan = planOwn(device, now, effective, state.cache.own, reset, remoteDays)
        if (plan.changes.isNotEmpty()) {
            val delta = Delta(UUID.randomUUID().toString(), plan.changes)
            val (newRevision, conflicted) = push(token, base, delta)
            state.cache = state.cache.copy(own = plan.ownAfter, resetPending = false)
            if (conflicted) {
                // Пока мы писали, писал кто-то ещё: чужие данные устарели.
                val snapshot = transport.snapshot(token)
                state.cache = state.cache.copy(
                    devices = decode(snapshot.records, device.id).others,
                    revision = maxOpt(snapshot.revision, newRevision),
                )
            } else {
                state.cache = state.cache.copy(revision = newRevision ?: transport.info(token))
            }
        }
        state.cache = state.cache.copy(syncedAt = now)
        state.persist()
    }

    /**
     * Записывает изменения; на устаревшую ревизию (409) перечитывает её и
     * повторяет ту же дельту, не больше [MAX_PUSH_ATTEMPTS] раз. Второе значение
     * — были ли конфликты.
     */
    private suspend fun push(token: String, start: Long, delta: Delta): Pair<Long?, Boolean> =
        pushRetrying(transport, token, start, delta)
}

/**
 * Запись дельты с повтором на 409: перечитывает ревизию и повторяет ту же дельту,
 * не больше [MAX_PUSH_ATTEMPTS] раз. Общая для статистики и истории прослушиваний.
 */
internal suspend fun pushRetrying(
    transport: DataSyncTransport,
    token: String,
    start: Long,
    delta: Delta,
): Pair<Long?, Boolean> {
    var revision = start
    var conflicted = false
    for (attempt in 1..MAX_PUSH_ATTEMPTS) {
        try {
            return transport.push(token, revision, delta) to conflicted
        } catch (e: SyncFailure) {
            if (e.error != SyncError.Conflict) throw e
            conflicted = true
            if (attempt < MAX_PUSH_ATTEMPTS) {
                revision = transport.info(token) ?: throw SyncFailure(SyncError.NotFound)
            }
        }
    }
    throw SyncFailure(SyncError.WriteFailed)
}
