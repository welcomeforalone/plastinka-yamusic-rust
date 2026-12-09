package ru.plastinka.datasync

import kotlinx.coroutines.CancellationException
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import ru.plastinka.data.HISTORY_CONTEXT_TITLE
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.LocalPlay
import ru.plastinka.data.Track
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.time.Instant
import java.time.ZoneId
import java.util.TreeMap
import java.util.UUID

/**
 * Общая история прослушиваний через DataSync (спека `docs/api/history-sync.md`).
 * Каждое устройство кладёт свой журнал в базу `plastinka_history` (коллекция
 * `plays`, запись на устройство), «История» сливает свой журнал, журналы других
 * устройств и серверную историю. Формат записи совпадает с десктопом байт в байт.
 * Только метаданные: номера треков, время, контекст, имя устройства.
 */

/** Адрес базы истории в контексте `app`. */
const val HISTORY_DATABASE_URL = "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_history"

const val PLAYS = "plays"

/** Не больше стольких последних прослушиваний на устройство. */
const val HISTORY_MAX_PLAYS = 200

/** Раньше 2020 года (unix-секунды) — не время прослушивания. */
const val HISTORY_MIN_AT = 1_577_836_800L

/** Дальше чем на сутки в будущем — не время прослушивания. */
const val HISTORY_MAX_AHEAD = 86_400L

/** Подпись контекста, который не разобрали. */
const val HISTORY_OTHER_TITLE = "Прослушивания"

private const val MAX_TITLE_CHARS = 200
private const val MAX_ID_CHARS = 64
private const val NO_TITLE = "Без названия"

/** Одно прослушивание в записи устройства. [at] — unix-секунды. */
data class SyncedPlay(val trackId: String, val albumId: String?, val at: Long, val context: HistoryContext)

/** Журнал одного устройства. */
data class DevicePlays(val info: DeviceInfo, val updated: Long, val plays: List<SyncedPlay>)

// ------------------------------------------------------------ кодирование

/** Свои прослушивания для выгрузки: `at` в секундах, позиции без времени пропускаются, последние [HISTORY_MAX_PLAYS]. */
fun ownPlays(local: List<LocalPlay>): List<SyncedPlay> = local.mapNotNull { play ->
    val at = play.atMs / 1000
    if (at < HISTORY_MIN_AT) return@mapNotNull null
    SyncedPlay(play.track.id, play.track.albumId?.takeIf { it.isNotBlank() }, at, play.context)
}.takeLast(HISTORY_MAX_PLAYS)

/**
 * Значение поля `plays`: компактный JSON, от старых к новым, не больше
 * [HISTORY_MAX_PLAYS] последних. Ключи по порядку `t`, `a`, `at`, `c`.
 */
fun encodePlays(plays: List<SyncedPlay>): String = buildString {
    append('[')
    plays.takeLast(HISTORY_MAX_PLAYS).forEachIndexed { index, play ->
        if (index > 0) append(',')
        append("{\"t\":").append(jsonQuote(play.trackId))
        play.albumId?.let { append(",\"a\":").append(jsonQuote(it)) }
        append(",\"at\":").append(play.at)
        append(",\"c\":").append(encodeContext(play.context)).append('}')
    }
    append(']')
}

private fun encodeContext(context: HistoryContext): String = when (context) {
    HistoryContext.Liked -> "{\"k\":\"liked\"}"
    HistoryContext.Wave -> "{\"k\":\"wave\"}"
    // Как `other` с названием: старые ПК и Android покажут «История»; новые разберут обратно.
    HistoryContext.History -> "{\"k\":\"other\",\"title\":${jsonQuote(HISTORY_CONTEXT_TITLE)}}"
    is HistoryContext.Playlist ->
        "{\"k\":\"playlist\",\"owner\":${jsonQuote(context.uid)},\"kind\":${jsonQuote(context.kind)}," +
            "\"title\":${jsonQuote(context.title)}}"
    is HistoryContext.Album -> "{\"k\":\"album\",\"id\":${jsonQuote(context.id)},\"title\":${jsonQuote(context.title)}}"
    is HistoryContext.Artist -> "{\"k\":\"artist\",\"id\":${jsonQuote(context.id)},\"name\":${jsonQuote(context.name)}}"
    is HistoryContext.Other -> "{\"k\":\"other\",\"title\":${jsonQuote(context.title)}}"
}

/** Запись `plays` этого устройства: поля `v`, `device`, `name`, `platform`, `updated`, `plays`. */
fun playsRecord(device: DeviceInfo, updated: Long, plays: List<SyncedPlay>): Record = Record(
    PLAYS,
    device.id,
    listOf(
        "v" to FieldValue.Num(FORMAT_VERSION),
        "device" to FieldValue.Text(device.id),
        "name" to FieldValue.Text(device.name),
        "platform" to FieldValue.Text(device.platform),
        "updated" to FieldValue.Num(updated),
        "plays" to FieldValue.Text(encodePlays(plays)),
    ),
)

// ------------------------------------------------------------ разбор

private fun JsonElement?.str(): String? = (this as? JsonPrimitive)?.takeIf { it.isString }?.content

private fun JsonElement?.whole(): Long? =
    (this as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.longOrNull

/**
 * Разбор строки `plays` чужого устройства. `null` — запись целиком негодна
 * (слишком большая или не массив). Позиция без `t` или `at`, со временем раньше
 * 2020 года или дальше чем на сутки вперёд пропускается одна. Не больше
 * [HISTORY_MAX_PLAYS] последних.
 */
fun parsePlays(text: String, now: Long): List<SyncedPlay>? {
    if (!fitsField(text)) return null
    val array = try {
        Json.parseToJsonElement(text) as? JsonArray
    } catch (_: SerializationException) {
        null
    } catch (_: IllegalArgumentException) {
        null
    } ?: return null
    val plays = ArrayList<SyncedPlay>()
    for (item in array) {
        val obj = item as? JsonObject ?: continue
        val track = obj["t"].str()?.trim()?.takeIf { it.isNotEmpty() && it.length <= MAX_ID_CHARS } ?: continue
        val at = obj["at"].whole() ?: continue
        if (at < HISTORY_MIN_AT || at > now + HISTORY_MAX_AHEAD) continue
        val album = obj["a"].str()?.trim()?.takeIf { it.isNotEmpty() && it.length <= MAX_ID_CHARS }
        plays += SyncedPlay(track, album, at, parseContext(obj["c"]))
    }
    return plays.takeLast(HISTORY_MAX_PLAYS)
}

/** Контекст. Незнакомый `k` или не хватает номеров — [HistoryContext.Other] с подписью (или «Прослушивания»). */
private fun parseContext(element: JsonElement?): HistoryContext {
    val obj = element as? JsonObject ?: return HistoryContext.Other(HISTORY_OTHER_TITLE)
    fun text(key: String): String? = obj[key].str()?.let(::cleanText)?.let { takeChars(it, MAX_TITLE_CHARS) }
    fun id(key: String): String? = obj[key].str()?.trim()?.takeIf { it.isNotEmpty() && it.length <= MAX_ID_CHARS }
    val other = HistoryContext.Other(text("title") ?: HISTORY_OTHER_TITLE)
    return when (obj["k"].str()) {
        "liked" -> HistoryContext.Liked
        "wave" -> HistoryContext.Wave
        "history" -> HistoryContext.History
        "other" -> if (other.title == HISTORY_CONTEXT_TITLE) HistoryContext.History else other
        "playlist" -> {
            val owner = id("owner")
            val kind = id("kind")
            if (owner == null || kind == null) other else HistoryContext.Playlist(owner, kind, text("title") ?: NO_TITLE)
        }
        "album" -> id("id")?.let { HistoryContext.Album(it, text("title") ?: NO_TITLE) } ?: other
        "artist" -> id("id")?.let { HistoryContext.Artist(it, text("name") ?: NO_TITLE) } ?: other
        else -> other
    }
}

/** Одна чужая запись `plays`; `null` — пропуск целиком. */
private fun parseDevicePlays(record: Record, now: Long): DevicePlays? {
    if (record.int("v") != FORMAT_VERSION) return null
    if (!isDeviceId(record.id) || record.text("device") != record.id) return null
    val plays = parsePlays(record.text("plays") ?: return null, now) ?: return null
    val name = record.text("name")?.let(::cleanText)?.let { takeChars(it, MAX_NAME_CHARS) } ?: FALLBACK_NAME
    val platform = record.text("platform")?.let(::cleanText)?.let { takeChars(it, MAX_PLATFORM_CHARS) }.orEmpty()
    val updated = record.int("updated")?.takeIf { it >= 0 } ?: 0
    return DevicePlays(DeviceInfo(record.id, name, platform), updated, plays)
}

/** Чужие устройства из снимка: свою запись [ownId] не читаем, не больше [MAX_DEVICES]. */
fun parseDevicePlaysList(records: List<Record>, ownId: String, now: Long): List<DevicePlays> {
    val out = ArrayList<DevicePlays>()
    for (record in records) {
        if (record.collection != PLAYS || record.id == ownId) continue
        if (out.size >= MAX_DEVICES) break
        parseDevicePlays(record, now)?.let { out += it }
    }
    return out
}

// ------------------------------------------------------------ слияние

/**
 * Свой журнал и журналы других устройств — один журнал по времени (от старых к
 * новым) для [ru.plastinka.data.mergeHistory]. У чужих позиций день — местный из
 * `at`, подпись — имя устройства. Трек без модели в [models] (или без названия)
 * не показывается. За день трек остаётся один раз, самый свежий (это делает
 * `mergeHistory`).
 */
fun mergeShared(
    own: List<LocalPlay>,
    remote: List<DevicePlays>,
    models: Map<String, Track>,
    zone: ZoneId = ZoneId.systemDefault(),
): List<LocalPlay> {
    val shared = ArrayList<LocalPlay>(own)
    for (device in remote) {
        for (play in device.plays) {
            val track = models[play.trackId]?.takeIf { it.title.isNotBlank() } ?: continue
            // Не `LocalDate.ofInstant`: он есть только с Android 14 (API 34),
            // на Android 8–13 экран «История» падал бы.
            val date = Instant.ofEpochSecond(play.at).atZone(zone).toLocalDate()
            shared += LocalPlay(track, play.context, date, play.at * 1000, device.info.name)
        }
    }
    // Стабильная сортировка: у равного времени свой журнал идёт первым.
    return shared.sortedBy { it.atMs }
}

// ------------------------------------------------------------ кэш

/**
 * Кэш `filesDir/history_devices.json`: ревизия базы, отпечаток своей выгруженной
 * записи (без `updated`), время выгрузки и журналы других устройств. Совпала
 * ревизия — снимок не качаем. Битый или чужой файл — пустой кэш.
 */
data class HistoryCache(
    val revision: Long? = null,
    /** Отпечаток записи этого устройства, которая лежит в базе. */
    val own: Long? = null,
    /** Unix-время последней выгрузки; 0 — не было. */
    val uploadedAt: Long = 0,
    val devices: Map<String, DevicePlays> = emptyMap(),
) {
    /** Устройства по именам. */
    fun deviceList(): List<DevicePlays> =
        devices.values.sortedWith(compareBy({ it.info.name.lowercase() }, { it.info.id }))

    /** Базу создали заново: прежних записей в ней нет. */
    fun forgetRemote(): HistoryCache = copy(revision = null, own = null, devices = emptyMap())

    fun toJson(): String = buildJsonObject {
        put("v", VERSION)
        revision?.let { put("revision", it) }
        own?.let { put("own", it) }
        put("uploaded_at", uploadedAt)
        put(
            "devices",
            buildJsonObject {
                for ((id, device) in devices.toSortedMap()) {
                    put(
                        id,
                        buildJsonObject {
                            put("name", device.info.name)
                            put("platform", device.info.platform)
                            put("updated", device.updated)
                            put("plays", encodePlays(device.plays))
                        },
                    )
                }
            },
        )
    }.toString()

    companion object {
        const val FILE_NAME = "history_devices.json"
        const val VERSION = 1L
        const val MAX_FILE = 8L * 1024 * 1024

        /** Битый или чужой файл — пустой кэш; битое устройство пропускается. */
        fun fromJson(text: String, now: Long): HistoryCache {
            val root = try {
                Json.parseToJsonElement(text) as? JsonObject
            } catch (_: SerializationException) {
                null
            } catch (_: IllegalArgumentException) {
                null
            } ?: return HistoryCache()
            if (root["v"].whole() != VERSION) return HistoryCache()
            val devices = TreeMap<String, DevicePlays>()
            (root["devices"] as? JsonObject)?.entries?.take(MAX_DEVICES)?.forEach { (id, item) ->
                val obj = item as? JsonObject ?: return@forEach
                if (!isDeviceId(id)) return@forEach
                val plays = parsePlays(obj["plays"].str() ?: return@forEach, now) ?: return@forEach
                val name = obj["name"].str()?.let(::cleanText)?.let { takeChars(it, MAX_NAME_CHARS) } ?: FALLBACK_NAME
                val platform = obj["platform"].str()?.let(::cleanText)?.let { takeChars(it, MAX_PLATFORM_CHARS) }.orEmpty()
                devices[id] = DevicePlays(DeviceInfo(id, name, platform), obj["updated"].whole()?.takeIf { it >= 0 } ?: 0, plays)
            }
            return HistoryCache(
                revision = root["revision"].whole()?.takeIf { it >= 0 },
                own = root["own"].whole(),
                uploadedAt = root["uploaded_at"].whole()?.takeIf { it >= 0 } ?: 0,
                devices = devices,
            )
        }

        /** Читает кэш. Блокирующая. Нет файла или он битый — пустой кэш. */
        fun loadFrom(file: File, now: Long = System.currentTimeMillis() / 1000): HistoryCache = try {
            if (!file.isFile || file.length() > MAX_FILE) HistoryCache() else fromJson(file.readText(), now)
        } catch (_: Exception) {
            HistoryCache()
        }
    }

    /** Записывает кэш через временный файл: целый или прежний. Блокирующая. */
    fun saveTo(file: File): Boolean = try {
        file.parentFile?.mkdirs()
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeText(toJson())
        try {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } catch (_: java.nio.file.AtomicMoveNotSupportedException) {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
        true
    } catch (_: Exception) {
        false
    }
}

/** Состояние цикла истории. Не потокобезопасно: цикл один за раз. */
class HistoryState(
    var cache: HistoryCache = HistoryCache(),
    /** Куда писать кэш; `null` — только в памяти. */
    private val file: File? = null,
) {
    fun devices(): List<DevicePlays> = cache.deviceList()

    /** Записывает кэш на диск (если есть файл); сбой не важен. Блокирующая: звать на IO. */
    fun persist() {
        file?.let { cache.saveTo(it) }
    }

    companion object {
        /** Состояние с кэшем из [file] (блокирующее чтение). */
        fun load(file: File?): HistoryState = HistoryState(file?.let { HistoryCache.loadFrom(it) } ?: HistoryCache(), file)
    }
}

// ------------------------------------------------------------ цикл

/** Итог цикла: ошибка не портит остальное — [devices] последние известные журналы. */
data class HistoryReport(val devices: List<DevicePlays>, val error: SyncError?, val uploaded: Boolean)

/** Цикл синхронизации истории: транспорт (база `plastinka_history`) и это устройство. */
class HistorySyncEnv(val transport: DataSyncTransport, val device: DeviceInfo) {

    /** Свой журнал изменился с прошлой выгрузки (пустой не выгружается). */
    fun changed(state: HistoryState, plays: List<SyncedPlay>): Boolean {
        if (plays.isEmpty()) return false
        return fingerprint(playsRecord(device, 0, plays)) != state.cache.own
    }

    /**
     * Один цикл: сведения о базе (404 — создать) → своя запись, если журнал
     * изменился (409 — повтор) → снимок, если ревизия не совпала с кэшем. При
     * [download] `false` («только выгрузить, если изменилось») без изменений
     * сети нет вовсе, а снимок не скачивается.
     */
    suspend fun sync(
        token: String,
        state: HistoryState,
        plays: List<SyncedPlay>,
        download: Boolean = true,
        now: Long = System.currentTimeMillis() / 1000,
    ): HistoryReport {
        if (!download && !changed(state, plays)) return HistoryReport(state.devices(), null, false)
        var uploaded = false
        val error = try {
            uploaded = run(token, state, plays, download, now)
            null
        } catch (e: SyncFailure) {
            e.error
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            SyncError.Unavailable
        }
        return HistoryReport(state.devices(), error, uploaded)
    }

    /** Цикл; базу, которую удалили, создаёт заново и повторяет один раз. */
    private suspend fun run(token: String, state: HistoryState, plays: List<SyncedPlay>, download: Boolean, now: Long): Boolean =
        try {
            attempt(token, state, plays, download, now)
        } catch (e: SyncFailure) {
            if (e.error != SyncError.NotFound) throw e
            transport.create(token)
            state.cache = state.cache.forgetRemote()
            try {
                attempt(token, state, plays, download, now)
            } catch (again: SyncFailure) {
                if (again.error == SyncError.NotFound) throw SyncFailure(SyncError.UnexpectedStatus(404))
                throw again
            }
        }

    /** Ревизия базы; базы нет — создаём (кэш забывается). */
    private suspend fun revision(token: String, state: HistoryState): Long {
        transport.info(token)?.let { return it }
        transport.create(token)
        state.cache = state.cache.forgetRemote()
        return transport.info(token) ?: throw SyncFailure(SyncError.InvalidResponse)
    }

    private suspend fun attempt(token: String, state: HistoryState, plays: List<SyncedPlay>, download: Boolean, now: Long): Boolean {
        val revision = revision(token, state)
        val cachedRevision = state.cache.revision
        var current = revision
        var conflicted = false
        var uploaded = false
        if (plays.isNotEmpty()) {
            val record = playsRecord(device, now, plays)
            val print = fingerprint(record)
            if (print != state.cache.own) {
                val delta = Delta(UUID.randomUUID().toString(), listOf(Change.Set(record)))
                val (newRevision, hadConflict) = pushRetrying(transport, token, revision, delta)
                conflicted = hadConflict
                uploaded = true
                current = newRevision ?: transport.info(token) ?: revision
                state.cache = state.cache.copy(own = print, uploadedAt = now)
            }
        }
        if (cachedRevision == revision && !conflicted) {
            // Кроме нашей записи в базе никто не писал: чужие журналы из кэша верны.
            state.cache = state.cache.copy(revision = current)
        } else if (download) {
            val snapshot = transport.snapshot(token)
            val others = parseDevicePlaysList(snapshot.records, device.id, now).associateBy { it.info.id }
            val base = snapshot.revision?.let { maxOf(it, current) } ?: current
            state.cache = state.cache.copy(devices = others, revision = base)
        }
        // Иначе ревизия в кэше остаётся прежней: при следующем полном цикле она не совпадёт и снимок скачается.
        withContextIo { state.persist() }
        return uploaded
    }
}

/** Блокирующая работа с диском — на IO. */
private suspend fun <T> withContextIo(block: () -> T): T =
    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { block() }
