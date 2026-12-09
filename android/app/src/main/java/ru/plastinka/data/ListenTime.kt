package ru.plastinka.data

import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull
import java.time.LocalDate
import java.util.Locale

/**
 * YandexMusicTime: время прослушивания по дням и серия дней подряд. Только
 * логика, без Android: даты приходят параметром (граница дня — местная
 * полночь). Поведение и формат файла `listen_time.json` те же, что у
 * десктопа (src/plugins/listen_time.rs): файл можно переносить между
 * устройствами.
 */

/** Серия дней подряд, когда приложение открывали. */
data class Streak(val count: Long = 0, val best: Long = 0, val last: LocalDate? = null) {

    /** Чинит битое состояние: нулевая серия при известном дне — единица, рекорд не меньше серии. */
    fun normalized(): Streak {
        val fixed = if (last != null && count == 0L) copy(count = 1) else this
        return fixed.copy(best = maxOf(fixed.best, fixed.count))
    }

    /** Отметка «сегодня приложение открыто». Не изменилось — вернётся равное состояние. */
    fun visit(day: LocalDate): Streak {
        val s = normalized()
        val prev = s.last
        val next = when {
            prev == null -> s.copy(count = 1, last = day)
            else -> {
                val diff = day.toEpochDay() - prev.toEpochDay()
                when {
                    diff == 1L -> s.copy(count = satAdd(s.count, 1), last = day)
                    diff > 1L -> s.copy(count = 1, last = day)
                    // Тот же день или раньше: ничего не меняем.
                    else -> s
                }
            }
        }
        return next.copy(best = maxOf(next.best, next.count))
    }
}

/** Время по периодам, секунды. Дни после «сегодня» входят только в [total]. */
data class Totals(
    val day: Long = 0,
    val week: Long = 0,
    val month: Long = 0,
    val year: Long = 0,
    val total: Long = 0,
)

/** Неделя с понедельника по воскресенье; дни после «сегодня» — нули. */
data class Week(val monday: LocalDate, val days: List<Long>, val total: Long)

/** Данные плагина: секунды по дням, длина прошлой сессии и серия. */
data class ListenStats(
    val days: Map<LocalDate, Long> = emptyMap(),
    val previousSession: Long = 0,
    val streak: Streak = Streak(),
) {
    /** Прибавляет секунды к дню; ноль и меньше — без изменений. */
    fun add(day: LocalDate, secs: Long): ListenStats {
        if (secs <= 0) return this
        val updated = java.util.TreeMap(days)
        updated[day] = satAdd(updated[day] ?: 0, secs)
        return copy(days = updated)
    }

    fun totals(today: LocalDate): Totals {
        val todayN = today.toEpochDay()
        val mondayN = todayN - weekdayIndex(today)
        var day = 0L
        var week = 0L
        var month = 0L
        var year = 0L
        var total = 0L
        for ((date, secs) in days) {
            total = satAdd(total, secs)
            val n = date.toEpochDay()
            if (n > todayN) continue
            if (date == today) day = satAdd(day, secs)
            if (n >= mondayN) week = satAdd(week, secs)
            if (date.year == today.year) {
                year = satAdd(year, secs)
                if (date.monthValue == today.monthValue) month = satAdd(month, secs)
            }
        }
        return Totals(day, week, month, year, total)
    }

    fun week(today: LocalDate): Week {
        val todayN = today.toEpochDay()
        val monday = today.minusDays(weekdayIndex(today))
        var total = 0L
        val values = (0L until 7L).map { offset ->
            val date = monday.plusDays(offset)
            if (date.toEpochDay() > todayN) {
                0L
            } else {
                (days[date] ?: 0L).also { total = satAdd(total, it) }
            }
        }
        return Week(monday, values, total)
    }

    /** Сбрасывает время, но не серию и не рекорд. */
    fun resetTime(): ListenStats = copy(days = emptyMap(), previousSession = 0)
}

/** Понедельник — 0, воскресенье — 6. */
fun weekdayIndex(day: LocalDate): Long = (day.dayOfWeek.value - 1).toLong()

/** Сумма, не выходящая за пределы Long (секунды неотрицательные). */
fun satAdd(a: Long, b: Long): Long = if (a > Long.MAX_VALUE - b) Long.MAX_VALUE else a + b

/**
 * Слияние основного файла и зеркала: по дню — максимум секунд, серия — у кого
 * `last` позже (при равенстве — длиннее), рекорд — максимум, прошлая сессия —
 * из основного.
 */
fun mergeListen(main: ListenStats, mirror: ListenStats): ListenStats {
    val days = java.util.TreeMap(main.days)
    for ((day, secs) in mirror.days) days[day] = maxOf(days[day] ?: 0L, secs)
    val lastCmp = compareValues(mirror.streak.last, main.streak.last)
    val mirrorWins = lastCmp > 0 || (lastCmp == 0 && mirror.streak.count > main.streak.count)
    val source = if (mirrorWins) mirror.streak else main.streak
    val streak = Streak(
        count = source.count,
        best = maxOf(main.streak.best, mirror.streak.best),
        last = source.last,
    ).normalized()
    return main.copy(days = days, streak = streak)
}

// ----------------------------------------------------------------- огонёк

/** Цвет в байтах 0–255. */
data class Rgb(val r: Int, val g: Int, val b: Int)

/** Вид огонька серии: уровень, основной цвет и светлая сердцевина. */
data class Flame(val level: Int, val color: Rgb, val core: Rgb)

/**
 * Огонёк по числу дней: 0–9 — уровень 1, 10–49 — 2, 50–99 — 3, 100–199 — 4,
 * 200–299 — 5 и дальше +1 за каждую сотню. Ноль дней — уровень 1, но серый.
 */
fun flame(days: Long): Flame {
    val level = when {
        days <= 9 -> 1
        days <= 49 -> 2
        days <= 99 -> 3
        days <= 199 -> 4
        else -> ((days / 100) + 3).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    }
    if (days <= 0) return Flame(level, Rgb(128, 128, 128), Rgb(200, 200, 200))
    // Оттенок в градусах, насыщенность, яркость.
    val (hue, sat, light) = when (level) {
        1 -> Triple(28.0, 0.95, 0.52)
        2 -> Triple(10.0, 0.90, 0.50)
        3 -> Triple(275.0, 0.70, 0.58)
        4 -> Triple(175.0, 0.75, 0.45)
        else -> {
            // Золотой угол от синего: соседние уровни заметно различаются.
            val step = (level - 5).toDouble()
            Triple(((220.0 + step * 137.5) % 360.0 + 360.0) % 360.0, 0.80, 0.55)
        }
    }
    return Flame(
        level,
        hslToRgb(hue, sat, light),
        hslToRgb(hue, sat * 0.8, minOf(light + 0.28, 0.9)),
    )
}

/** HSL в RGB: оттенок в градусах, остальное от 0 до 1. */
fun hslToRgb(hue: Double, sat: Double, light: Double): Rgb {
    val chroma = (1.0 - kotlin.math.abs(2.0 * light - 1.0)) * sat
    val sector = ((hue % 360.0) + 360.0) % 360.0 / 60.0
    val x = chroma * (1.0 - kotlin.math.abs(sector % 2.0 - 1.0))
    val (r, g, b) = when {
        sector < 1.0 -> Triple(chroma, x, 0.0)
        sector < 2.0 -> Triple(x, chroma, 0.0)
        sector < 3.0 -> Triple(0.0, chroma, x)
        sector < 4.0 -> Triple(0.0, x, chroma)
        sector < 5.0 -> Triple(x, 0.0, chroma)
        else -> Triple(chroma, 0.0, x)
    }
    val shift = light - chroma / 2.0
    fun byte(v: Double): Int = Math.floor((v + shift) * 255.0 + 0.5).coerceIn(0.0, 255.0).toInt()
    return Rgb(byte(r), byte(g), byte(b))
}

// ----------------------------------------------------------- форматирование

/** «1ч 5м 03с» или «1ч 5м»; без часов — «5м 03с». */
fun formatShort(secs: Long, withSeconds: Boolean): String {
    val h = secs / 3600
    val m = secs % 3600 / 60
    val s = secs % 60
    val parts = ArrayList<String>(3)
    if (h > 0) parts += "${h}ч"
    if (h > 0 || m > 0 || !withSeconds) parts += "${m}м"
    if (withSeconds) parts += String.format(Locale.ROOT, "%02dс", s)
    return parts.joinToString(" ")
}

/** «01 ч 05 м 03 с» для экрана статистики. */
fun formatLong(secs: Long): String =
    String.format(Locale.ROOT, "%02d ч %02d м %02d с", secs / 3600, secs % 3600 / 60, secs % 60)

/** «1 день», «3 дня», «11 дней». */
fun daysText(n: Long): String {
    val word = when {
        n % 10 == 1L && n % 100 != 11L -> "день"
        n % 10 in 2L..4L && n % 100 !in 12L..14L -> "дня"
        else -> "дней"
    }
    return "$n $word"
}

private val DAY_SHORT = listOf("Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс")

/** Текст для «Поделиться». */
fun shareText(totals: Totals, week: Week, streak: Streak): String {
    val byDay = DAY_SHORT.zip(week.days).joinToString(", ") { (name, secs) -> "$name ${formatShort(secs, false)}" }
    return listOf(
        "Моя статистика прослушиваний в Plastinka",
        "Сегодня: ${formatLong(totals.day)}",
        "Неделя: ${formatLong(week.total)} ($byDay)",
        "Месяц: ${formatLong(totals.month)}",
        "Год: ${formatLong(totals.year)}",
        "Всего: ${formatLong(totals.total)}",
        "Серия: ${daysText(streak.count)}, рекорд: ${daysText(streak.best)}",
    ).joinToString("\n")
}

// ------------------------------------------------------------------- формат файла

/** Версия формата файла. */
const val LISTEN_FORMAT_VERSION = 1L

private val DAY_FORMAT = Regex("""\d{4}-\d{2}-\d{2}""")

/** `YYYY-MM-DD`. */
fun dateText(day: LocalDate): String =
    String.format(Locale.ROOT, "%04d-%02d-%02d", day.year, day.monthValue, day.dayOfMonth)

/** Строго `YYYY-MM-DD` и существующий день; иначе `null`. */
fun parseDay(text: String): LocalDate? {
    if (!DAY_FORMAT.matches(text)) return null
    return try {
        LocalDate.parse(text)
    } catch (_: java.time.DateTimeException) {
        null
    }
}

/**
 * Файл как у десктопа (serde_json без `preserve_order`): компактно, ключи
 * объектов по алфавиту, `last` пропущен без серии, годы вне 0000–9999 не
 * пишутся: обратно их не прочитать.
 */
fun encodeListen(stats: ListenStats): String {
    val days = stats.days.entries
        .filter { it.key.year in 0..9999 }
        .map { dateText(it.key) to it.value }
        .sortedBy { it.first }
        .joinToString(",") { (key, secs) -> "\"$key\":$secs" }
    val last = stats.streak.last?.let { ",\"last\":\"${dateText(it)}\"" }.orEmpty()
    return "{\"days\":{$days},\"prev\":${stats.previousSession}," +
        "\"streak\":{\"best\":${stats.streak.best},\"count\":${stats.streak.count}$last}," +
        "\"v\":$LISTEN_FORMAT_VERSION}"
}

private fun JsonElement.asU64(): Long? =
    (this as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.longOrNull?.takeIf { it >= 0 }

/** Разбор файла. `null` — файл не наш или поля неверные; битые дни пропускаются. */
fun decodeListen(text: String): ListenStats? {
    val root = try {
        Json.parseToJsonElement(text) as? JsonObject
    } catch (_: SerializationException) {
        null
    } catch (_: IllegalArgumentException) {
        null
    } ?: return null
    if (root["v"]?.asU64() != LISTEN_FORMAT_VERSION) return null
    var stats = ListenStats()
    root["days"]?.let { element ->
        val days = element as? JsonObject ?: return null
        // Одна карта на весь файл: `add` копирует карту и на большом файле дал бы квадратичное время.
        val parsed = java.util.TreeMap<LocalDate, Long>()
        for ((key, value) in days) {
            val day = parseDay(key) ?: continue
            val secs = value.asU64() ?: continue
            if (secs > 0) parsed[day] = satAdd(parsed[day] ?: 0L, secs)
        }
        stats = stats.copy(days = parsed)
    }
    root["prev"]?.let { stats = stats.copy(previousSession = it.asU64() ?: return null) }
    root["streak"]?.let { element ->
        val obj = element as? JsonObject ?: return null
        var count = obj["count"]?.let { it.asU64() ?: return null } ?: 0L
        val best = obj["best"]?.let { it.asU64() ?: return null } ?: 0L
        var last: LocalDate? = null
        when (val raw = obj["last"]) {
            null, JsonNull -> {}
            else -> {
                val str = (raw as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
                last = parseDay(str)
                // Неверная дата: серия заново, рекорд остаётся.
                if (last == null) count = 0
            }
        }
        stats = stats.copy(streak = Streak(count, best, last).normalized())
    }
    return stats
}

// ------------------------------------------------------------------- копия статистики

/** Копия статистики больше этого размера — не наша (как `MAX_BACKUP` на десктопе). */
const val LISTEN_BACKUP_MAX = 4L * 1024 * 1024

/** Итог разбора выбранного файла «Восстановить из файла». */
sealed interface BackupParse {
    data class Ok(val stats: ListenStats) : BackupParse
    data object TooBig : BackupParse
    data object NotOurs : BackupParse
}

/** Разбор файла копии; `null` вместо [bytes] — файл оказался больше лимита. */
fun parseBackup(bytes: ByteArray?): BackupParse {
    if (bytes == null || bytes.size > LISTEN_BACKUP_MAX) return BackupParse.TooBig
    val text = String(bytes, Charsets.UTF_8).removePrefix("\uFEFF")
    return decodeListen(text)?.let { BackupParse.Ok(it) } ?: BackupParse.NotOurs
}

/** Читает не больше [LISTEN_BACKUP_MAX] байт; больше — `null`. */
fun readBackupBytes(stream: java.io.InputStream): ByteArray? {
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(16 * 1024)
    while (true) {
        val n = stream.read(buffer)
        if (n < 0) break
        if (out.size() + n > LISTEN_BACKUP_MAX) return null
        out.write(buffer, 0, n)
    }
    return out.toByteArray()
}

/** Имя файла экспорта по умолчанию. */
fun exportFileName(today: LocalDate): String = "plastinka-listen-time-${dateText(today)}.json"

/** Текст диалога подтверждения восстановления. */
fun restoreConfirmText(copy: ListenStats, today: LocalDate): String =
    "Текущие данные заменятся данными из файла: всего ${formatLong(copy.totals(today).total)}, " +
        "серия ${daysText(copy.streak.count)}, рекорд ${daysText(copy.streak.best)}. Отменить нельзя."

/** Тост при старте, если данные подняты из резервной копии. */
fun restoredFromText(day: LocalDate): String =
    "Статистика восстановлена из резервной копии от " +
        String.format(Locale.ROOT, "%02d.%02d.%04d", day.dayOfMonth, day.monthValue, day.year)
