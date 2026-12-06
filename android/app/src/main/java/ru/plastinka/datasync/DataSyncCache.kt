package ru.plastinka.datasync

import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Streak
import ru.plastinka.data.dateText
import ru.plastinka.data.parseDay
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.time.LocalDate
import java.util.TreeMap

/**
 * Кэш синхронизации: `filesDir/listen_devices.json` (как `cache.rs` v2 на
 * десктопе). Только метаданные: ревизия базы, другие устройства (секунды по
 * дням), отпечатки своих записей и флаг сброса. Совпала ревизия — снимок не
 * качаем. Битый или чужой файл — пустой кэш.
 */
data class Cache(
    /** Unix-время последней удавшейся синхронизации; 0 — не было. */
    val syncedAt: Long = 0,
    /** Ревизия базы, с которой совпадают [devices]. Та же — снимок не качаем. */
    val revision: Long? = null,
    /** Статистику сбросили явно: при выгрузке свои `days` в базе удаляются. */
    val resetPending: Boolean = false,
    /** Отпечатки своих записей, которые лежат в базе (`коллекция/id`). */
    val own: Map<String, Long> = emptyMap(),
    /** Остальные устройства по идентификатору. */
    val devices: Map<String, DeviceStats> = emptyMap(),
) {
    /** Устройства по именам. */
    fun deviceList(): List<DeviceStats> =
        devices.values.sortedWith(compareBy({ it.info.name.lowercase() }, { it.info.id }))

    /** Базу создали заново: прежних записей в ней нет. */
    fun forgetRemote(): Cache = copy(revision = null, own = emptyMap(), devices = emptyMap())

    fun toJson(): String = buildJsonObject {
        put("v", VERSION)
        put("synced_at", syncedAt)
        revision?.let { put("revision", it) }
        put("reset_pending", resetPending)
        put(
            "own",
            buildJsonObject { for ((key, hash) in own.toSortedMap()) put(key, hash) },
        )
        put(
            "devices",
            buildJsonObject { for ((id, device) in devices.toSortedMap()) put(id, deviceToJson(device)) },
        )
    }.toString()

    companion object {
        const val FILE_NAME = "listen_devices.json"
        const val VERSION = 2L

        /** Файл больше — не наш. */
        const val MAX_FILE = 8L * 1024 * 1024

        /** Битый или чужой файл — пустой кэш; битая запись пропускается. */
        fun fromJson(text: String): Cache {
            val root = try {
                Json.parseToJsonElement(text) as? JsonObject
            } catch (_: SerializationException) {
                null
            } catch (_: IllegalArgumentException) {
                null
            } ?: return Cache()
            if (root["v"].unsigned() != VERSION) return Cache()
            val own = TreeMap<String, Long>()
            (root["own"] as? JsonObject)?.entries?.take(1000)?.forEach { (key, hash) ->
                (hash as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.longOrNull?.let { own[key] = it }
            }
            val devices = TreeMap<String, DeviceStats>()
            (root["devices"] as? JsonObject)?.entries?.take(MAX_DEVICES)?.forEach { (id, item) ->
                deviceFromJson(item, id)?.let { devices[id] = it }
            }
            return Cache(
                syncedAt = root["synced_at"].unsigned() ?: 0,
                revision = root["revision"].unsigned(),
                resetPending = (root["reset_pending"] as? JsonPrimitive)?.booleanOrNull ?: false,
                own = own,
                devices = devices,
            )
        }

        /** Читает кэш. Блокирующая. Нет файла или он битый — пустой кэш. */
        fun loadFrom(file: File): Cache = try {
            if (!file.isFile || file.length() > MAX_FILE) Cache() else fromJson(file.readText())
        } catch (_: Exception) {
            Cache()
        }
    }

    /** Записывает кэш через временный файл: целый или прежний. Блокирующая. */
    fun saveTo(file: File): Boolean = try {
        file.parentFile?.mkdirs()
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeText(toJson())
        try {
            Files.move(
                tmp.toPath(),
                file.toPath(),
                StandardCopyOption.REPLACE_EXISTING,
                StandardCopyOption.ATOMIC_MOVE,
            )
        } catch (_: java.nio.file.AtomicMoveNotSupportedException) {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
        true
    } catch (_: Exception) {
        false
    }
}

private fun JsonElement?.unsigned(): Long? =
    (this as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.longOrNull?.takeIf { it >= 0 }

/** Устройство как JSON-значение для кэша. */
internal fun deviceToJson(device: DeviceStats): JsonObject = buildJsonObject {
    put("days", buildJsonObject {
        for ((day, secs) in device.stats.days) {
            if (day.year in 0..9999) put(dateText(day), secs)
        }
    })
    put("device", buildJsonObject {
        put("id", device.info.id)
        put("name", device.info.name)
        put("platform", device.info.platform)
    })
    put("streak", buildJsonObject {
        put("best", device.stats.streak.best)
        put("count", device.stats.streak.count)
        device.stats.streak.last?.takeIf { it.year in 0..9999 }?.let { put("last", dateText(it)) }
    })
    put("updated", device.updated)
    put("v", FORMAT_VERSION)
}

/** Устройство из кэша. [expectedId] — ключ записи в кэше. `null`: чужая версия, неверные даты или числа, другой `device.id`. */
internal fun deviceFromJson(value: JsonElement, expectedId: String): DeviceStats? {
    val root = value as? JsonObject ?: return null
    if (root["v"].unsigned() != FORMAT_VERSION) return null
    val device = root["device"] as? JsonObject ?: return null
    val id = (device["id"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    if (id != expectedId || !isDeviceId(id)) return null
    fun text(key: String, limit: Int): String? =
        (device[key] as? JsonPrimitive)?.takeIf { it.isString }?.content?.let(::cleanText)?.let { takeChars(it, limit) }
    val info = DeviceInfo(id, text("name", MAX_NAME_CHARS) ?: FALLBACK_NAME, text("platform", MAX_PLATFORM_CHARS).orEmpty())
    val updated = root["updated"].unsigned() ?: return null
    val rawDays = root["days"] as? JsonObject ?: return null
    if (rawDays.size > 50_000) return null
    val days = TreeMap<LocalDate, Long>()
    for ((key, secs) in rawDays) {
        days[parseDay(key) ?: return null] = secs.unsigned() ?: return null
    }
    val streak = root["streak"] as? JsonObject ?: return null
    val count = streak["count"].unsigned() ?: return null
    val best = streak["best"].unsigned() ?: return null
    val last = when (val raw = streak["last"]) {
        null, JsonNull -> null
        else -> parseDay((raw as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null) ?: return null
    }
    return DeviceStats(info, updated, ListenStats(days, 0, Streak(count, maxOf(best, count), last)))
}
