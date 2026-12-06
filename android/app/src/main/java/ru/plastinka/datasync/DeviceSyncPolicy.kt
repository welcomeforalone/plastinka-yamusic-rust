package ru.plastinka.datasync

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/**
 * Расписание и тексты синхронизации устройств без Android (`device_sync.rs`
 * на десктопе): когда запускать цикл и что писать в строке состояния.
 */

/** Как часто пробуем выгрузить изменившееся. */
const val SYNC_EVERY_MS = 15 * 60 * 1000L

/** Статистику, открытую позже этого после прошлой синхронизации, обновляем. */
const val STALE_AFTER_MS = 5 * 60 * 1000L

/** Почему просят цикл. */
enum class SyncReason {
    /** Запуск, включение плагина или переключателя. */
    Start,

    /** Таймер. */
    Timer,

    /** Открыли «Статистику». */
    OpenStats,

    /** Кнопка «Синхронизировать». */
    Button,
}

/** Что известно в момент решения. */
data class SyncFacts(
    /** Плагин и переключатель включены, статистика прочитана. */
    val enabled: Boolean,
    /** Идёт подготовка или цикл. */
    val busy: Boolean,
    /** Свои данные изменились с прошлой выгрузки или прошлый цикл не удался. */
    val changed: Boolean,
    /** Сколько прошло после последнего удачного цикла, мс. */
    val sinceOkMs: Long?,
    /** DataSync просил подождать, и срок не вышел. */
    val waiting: Boolean,
    /** Яндекс не дал доступ (в этом запуске). */
    val denied: Boolean,
)

/**
 * Нужен ли цикл. Не больше одного цикла сразу; выключено — никогда; после
 * «позже» и отказа в доступе автоматически ждём (кнопка и запуск — нет).
 */
fun shouldSync(reason: SyncReason, facts: SyncFacts): Boolean {
    if (!facts.enabled || facts.busy) return false
    val quiet = facts.waiting || facts.denied
    return when (reason) {
        SyncReason.Start, SyncReason.Button -> true
        SyncReason.Timer -> facts.changed && !quiet
        SyncReason.OpenStats -> !quiet && (facts.sinceOkMs == null || facts.sinceOkMs > STALE_AFTER_MS)
    }
}

/** Нужна ли выгрузка при уходе в фон: есть что выгружать и ничего не мешает. */
fun exitNeeded(facts: SyncFacts): Boolean =
    facts.enabled && !facts.busy && facts.changed && !facts.waiting && !facts.denied

/**
 * Текст строки состояния. [synced] — время последнего удачного цикла «ЧЧ:ММ»,
 * [others] — сколько других устройств.
 */
fun rowText(busy: Boolean, synced: String?, others: Int, error: SyncError?): String {
    if (error != null) return error.text
    if (busy) return "Синхронизируем…"
    val parts = ArrayList<String>(2)
    parts += if (synced != null) "Обновлено $synced" else "Ещё не синхронизировали"
    // Вместе с этим устройством: как в блоке «Устройства» на экране статистики.
    parts += if (others == 0) "других устройств пока нет" else "устройств: ${others + 1}"
    return parts.joinToString(" · ")
}

/** Местное время по Unix-времени; не вышло — `null`. */
fun localText(unix: Long, pattern: String): String? = try {
    DateTimeFormatter.ofPattern(pattern).format(Instant.ofEpochSecond(unix).atZone(ZoneId.systemDefault()))
} catch (_: java.time.DateTimeException) {
    null
}

/** Название системы для списка устройств. */
fun platformTitle(platform: String): String = when (platform) {
    "windows" -> "Windows"
    "linux" -> "Linux"
    "macos" -> "macOS"
    "android" -> "Android"
    else -> platform
}
