package ru.plastinka.datasync

import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Streak
import ru.plastinka.data.dateText
import ru.plastinka.data.parseDay
import ru.plastinka.data.satAdd
import java.time.LocalDate
import java.util.Locale
import java.util.TreeMap

/**
 * Данные устройства и их вид в базе DataSync (спека `docs/api/datasync.md`, §4):
 * коллекция `devices` (запись на устройство) и `days` (запись на устройство и
 * год). Формат тот же, что у десктопа (`src/datasync/file.rs`). Чужие записи
 * читаются строго: любая неточность — запись пропускается.
 */

const val FORMAT_VERSION = 1L
const val DEVICES = "devices"
const val DAYS = "days"

/** Больше дней в записи устройства быть не может (сто лет с запасом); в записи года — не больше 366. */
private const val MAX_DAYS = 50_000
private const val MAX_YEAR_DAYS = 366

/** Строка поля больше (в байтах UTF-8) — пропуск записи. */
const val MAX_FIELD = 256 * 1024

/** Больше устройств не читаем. */
const val MAX_DEVICES = 50
const val MAX_NAME_CHARS = 64
const val MAX_PLATFORM_CHARS = 16

/** Имя, если в записи его нет или оно пустое. */
const val FALLBACK_NAME = "Устройство"

/** Кто выгрузил данные. */
data class DeviceInfo(
    /** 32 hex в нижнем регистре. */
    val id: String,
    val name: String,
    /** `windows`, `linux`, `macos`, `android`… */
    val platform: String,
)

/** Данные одного устройства. `previousSession` всегда 0: «прошлый сеанс» не выгружается. */
data class DeviceStats(val info: DeviceInfo, val updated: Long, val stats: ListenStats)

fun isDeviceId(id: String): Boolean = id.length == 32 && id.all { it in '0'..'9' || it in 'a'..'f' }

/** Ключ записи в таблице отпечатков: `коллекция/идентификатор`. */
fun recordKey(record: Record): String = "${record.collection}/${record.id}"

/** Строка поля помещается в предел (байты UTF-8). */
internal fun fitsField(text: String): Boolean =
    text.length <= MAX_FIELD && (text.length <= MAX_FIELD / 3 || text.toByteArray(Charsets.UTF_8).size <= MAX_FIELD)

/**
 * Текст из ответа для показа: без управляющих символов и символов смены
 * направления письма и лишних пробелов. Пустой — `null` (как `api::clean`).
 */
fun cleanText(text: String): String? {
    val cleaned = buildString(text.length) {
        for (ch in text) {
            val unsafe = ch.isISOControl() || ch == ' ' || ch == ' ' ||
                ch in '‪'..'‮' || ch in '⁦'..'⁩'
            append(if (unsafe) ' ' else ch)
        }
    }.trim()
    return cleaned.ifEmpty { null }
}

/** Первые [limit] символов Unicode (не кодовых единиц). */
internal fun takeChars(text: String, limit: Int): String {
    val end = if (text.codePointCount(0, text.length) <= limit) text.length else text.offsetByCodePoints(0, limit)
    return text.substring(0, end)
}

// ------------------------------------------------------------ свои записи

/** `{"best":20,"count":13,"last":"2026-12-04"}`: ключи по алфавиту, `last` пропущен без серии. */
fun streakText(streak: Streak): String {
    val last = streak.last?.takeIf { it.year in 0..9999 }?.let { ",\"last\":\"${dateText(it)}\"" }.orEmpty()
    return "{\"best\":${streak.best},\"count\":${streak.count}$last}"
}

/** Запись `devices` этого устройства. */
fun deviceRecord(device: DeviceStats): Record = Record(
    DEVICES,
    device.info.id,
    listOf(
        "v" to FieldValue.Num(FORMAT_VERSION),
        "name" to FieldValue.Text(device.info.name),
        "platform" to FieldValue.Text(device.info.platform),
        "updated" to FieldValue.Num(device.updated),
        "streak" to FieldValue.Text(streakText(device.stats.streak)),
    ),
)

/** Записи `days` этого устройства: по одной на год, где есть данные (годы вне 0000–9999 не пишутся). */
fun daysRecords(info: DeviceInfo, stats: ListenStats): List<Record> {
    val years = TreeMap<Int, TreeMap<String, Long>>()
    for ((day, secs) in stats.days) {
        if (day.year !in 0..9999) continue
        years.getOrPut(day.year) { TreeMap() }[String.format(Locale.ROOT, "%02d-%02d", day.monthValue, day.dayOfMonth)] = secs
    }
    return years.map { (year, days) ->
        val text = days.entries.joinToString(",", "{", "}") { "\"${it.key}\":${it.value}" }
        Record(
            DAYS,
            String.format(Locale.ROOT, "%s_%04d", info.id, year),
            listOf(
                "device" to FieldValue.Text(info.id),
                "year" to FieldValue.Num(year.toLong()),
                "days" to FieldValue.Text(text),
            ),
        )
    }
}

private fun mix(hash: Long, bytes: ByteArray): Long {
    var h = hash
    for (b in bytes) {
        h = h xor (b.toLong() and 0xff)
        h *= 0x100000001b3L
    }
    return h
}

/** Отпечаток содержимого записи (FNV-1a 64), без `updated`: время выгрузки записью «изменилось» не считается. */
fun fingerprint(record: Record): Long {
    var h = 0xcbf29ce484222325uL.toLong() // начальное значение FNV-1a 64
    h = mix(h, record.collection.toByteArray())
    h = mix(h, byteArrayOf(0))
    h = mix(h, record.id.toByteArray())
    for ((name, value) in record.fields) {
        if (name == "updated") continue
        h = mix(h, byteArrayOf(1))
        h = mix(h, name.toByteArray())
        when (value) {
            is FieldValue.Text -> {
                h = mix(h, byteArrayOf(2))
                h = mix(h, value.value.toByteArray())
            }
            is FieldValue.Num -> {
                h = mix(h, byteArrayOf(3))
                h = mix(h, java.nio.ByteBuffer.allocate(8).order(java.nio.ByteOrder.LITTLE_ENDIAN).putLong(value.value).array())
            }
        }
    }
    return h
}

// ------------------------------------------------------------ чужие записи

/** Итог разбора снимка. */
data class Decoded(
    /** Остальные устройства по идентификатору (не больше [MAX_DEVICES]). */
    val others: Map<String, DeviceStats> = emptyMap(),
    /** Свои записи, если они есть: резервная копия локальной статистики. */
    val own: ListenStats? = null,
    /** Все записи `days` этого устройства (для удаления при сбросе). */
    val ownDaysIds: List<String> = emptyList(),
)

private fun parseJsonObject(text: String): JsonObject? = try {
    Json.parseToJsonElement(text) as? JsonObject
} catch (_: SerializationException) {
    null
} catch (_: IllegalArgumentException) {
    null
}

private fun JsonPrimitive?.unsigned(): Long? =
    this?.takeIf { !it.isString && it !is JsonNull }?.longOrNull?.takeIf { it >= 0 }

/** Серия из JSON-строки `{"count","best","last"}`. Неверное — `null`. */
internal fun parseStreak(text: String): Streak? {
    if (!fitsField(text)) return null
    val map = parseJsonObject(text) ?: return null
    val count = (map["count"] as? JsonPrimitive).unsigned() ?: return null
    val best = maxOf((map["best"] as? JsonPrimitive).unsigned() ?: return null, count)
    val last = when (val raw = map["last"]) {
        null, JsonNull -> null
        else -> parseDay((raw as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null) ?: return null
    }
    return Streak(count, best, last)
}

private class ParsedDevice(val info: DeviceInfo, val updated: Long, val streak: Streak)

/** Запись `devices` чужого или своего устройства. */
private fun parseDevice(record: Record): ParsedDevice? {
    if (record.int("v") != FORMAT_VERSION) return null
    if (!isDeviceId(record.id)) return null
    fun text(key: String, limit: Int): String? =
        record.text(key)?.takeIf(::fitsField)?.let(::cleanText)?.let { takeChars(it, limit) }
    val info = DeviceInfo(
        id = record.id,
        name = text("name", MAX_NAME_CHARS) ?: FALLBACK_NAME,
        platform = text("platform", MAX_PLATFORM_CHARS).orEmpty(),
    )
    val updated = record.int("updated")?.takeIf { it >= 0 } ?: return null
    val streak = parseStreak(record.text("streak") ?: return null) ?: return null
    return ParsedDevice(info, updated, streak)
}

/** Запись `days`: устройство, год и дни. `device` в поле, `year` и `record_id` обязаны совпадать. */
private fun parseDays(record: Record): Pair<String, Map<LocalDate, Long>>? {
    val cut = record.id.lastIndexOf('_')
    if (cut < 0) return null
    val device = record.id.substring(0, cut)
    val yearText = record.id.substring(cut + 1)
    if (!isDeviceId(device) || yearText.length != 4 || !yearText.all { it in '0'..'9' }) return null
    val year = yearText.toInt()
    if (record.text("device") != device || record.int("year") != year.toLong()) return null
    val text = record.text("days") ?: return null
    if (!fitsField(text)) return null
    val obj = parseJsonObject(text) ?: return null
    if (obj.size > MAX_YEAR_DAYS) return null
    val days = TreeMap<LocalDate, Long>()
    for ((key, secs) in obj) {
        val day = parseDay("$yearText-$key") ?: return null
        days[day] = (secs as? JsonPrimitive).unsigned() ?: return null
    }
    return device to days
}

/**
 * Разбор снимка. [ownId] — идентификатор этого устройства: его записи идут в
 * `own`, остальные устройства — в `others`.
 */
fun decode(records: List<Record>, ownId: String): Decoded {
    val days = HashMap<String, TreeMap<LocalDate, Long>>()
    val ownDaysIds = ArrayList<String>()
    val ownPrefix = "${ownId}_"
    for (record in records) {
        if (record.collection != DAYS) continue
        if (record.id.startsWith(ownPrefix)) ownDaysIds += record.id
        parseDays(record)?.let { (device, parsed) -> days.getOrPut(device) { TreeMap() }.putAll(parsed) }
    }
    val others = LinkedHashMap<String, DeviceStats>()
    var ownStreak: Streak? = null
    // Порядок по идентификатору: при лишних устройствах отбор стабилен.
    for (record in records.filter { it.collection == DEVICES }.sortedBy { it.id }) {
        val parsed = parseDevice(record) ?: continue
        if (parsed.info.id == ownId) {
            ownStreak = parsed.streak
            continue
        }
        if (others.size >= MAX_DEVICES || others.containsKey(parsed.info.id)) continue
        val deviceDays = days.remove(parsed.info.id) ?: TreeMap()
        if (deviceDays.size > MAX_DAYS) continue
        others[parsed.info.id] = DeviceStats(parsed.info, parsed.updated, ListenStats(deviceDays, 0, parsed.streak))
    }
    val ownDays = days.remove(ownId) ?: TreeMap()
    val own = if (ownStreak != null || ownDays.isNotEmpty()) {
        ListenStats(ownDays, 0, ownStreak ?: Streak())
    } else {
        null
    }
    return Decoded(others, own, ownDaysIds)
}

// ------------------------------------------------------------------- сложение

/**
 * Свои данные плюс данные остальных устройств, только для показа (спека, §5).
 * Запись «своего» устройства из [others] (по [ownId]) игнорируется: свои данные
 * всегда из [local]. Секунды по дням — суммой, серия — по объединению отрезков,
 * рекорд — максимум.
 */
fun combine(local: ListenStats, ownId: String, others: List<DeviceStats>): ListenStats {
    val days = TreeMap(local.days)
    val spans = ArrayList<LongArray>()
    addSpans(spans, local)
    var best = local.streak.best
    for (device in others) {
        if (device.info.id == ownId) continue
        for ((day, secs) in device.stats.days) days[day] = satAdd(days[day] ?: 0L, secs)
        addSpans(spans, device.stats)
        best = maxOf(best, device.stats.streak.best)
    }
    return ListenStats(days, local.previousSession, streakFromSpans(spans, best))
}

private fun satSub(a: Long, b: Long): Long = try {
    Math.subtractExact(a, b)
} catch (_: ArithmeticException) {
    if (a >= 0) Long.MAX_VALUE else Long.MIN_VALUE
}

private fun satPlus(a: Long, b: Long): Long = try {
    Math.addExact(a, b)
} catch (_: ArithmeticException) {
    if (a >= 0) Long.MAX_VALUE else Long.MIN_VALUE
}

/** Отрезки дней (номера дней, обе границы включены), когда слушали: дни с секундами и отрезок серии `[last − count + 1, last]`. */
private fun addSpans(spans: MutableList<LongArray>, stats: ListenStats) {
    for ((day, secs) in stats.days) {
        if (secs > 0) spans += longArrayOf(day.toEpochDay(), day.toEpochDay())
    }
    stats.streak.last?.let { last ->
        val end = last.toEpochDay()
        // Серия с известным днём не короче одного дня.
        val len = maxOf(stats.streak.count, 1)
        spans += longArrayOf(satSub(end, len - 1), end)
    }
}

/** Серия — склеенный отрезок, который кончается в самый поздний день. */
private fun streakFromSpans(spans: MutableList<LongArray>, best: Long): Streak {
    spans.sortWith(compareBy<LongArray> { it[0] }.thenBy { it[1] })
    val merged = ArrayList<LongArray>()
    for (span in spans) {
        val tail = merged.lastOrNull()
        if (tail != null && span[0] <= satPlus(tail[1], 1)) {
            tail[1] = maxOf(tail[1], span[1])
        } else {
            merged += longArrayOf(span[0], span[1])
        }
    }
    val tail = merged.lastOrNull() ?: return Streak(0, best, null)
    val count = satPlus(satSub(tail[1], tail[0]), 1).coerceAtLeast(0)
    return Streak(count, maxOf(best, count), LocalDate.ofEpochDay(tail[1]))
}
