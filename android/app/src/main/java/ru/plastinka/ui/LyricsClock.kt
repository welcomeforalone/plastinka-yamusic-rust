package ru.plastinka.ui

import ru.plastinka.data.LrcParser
import ru.plastinka.data.LyricLine

/**
 * Часы подсветки строки текста, как `ui/lyrics_view.rs` на десктопе. Чистые функции без Android:
 * время приходит параметром (на устройстве — `SystemClock.elapsedRealtime()`).
 */

/** Опережение: звук идёт с задержкой вывода, строка загорается чуть раньше метки. */
const val LEAD_MS = 180L

/** Расхождение с прогнозом, после которого якорь переставляется (перемотка, срыв буфера). */
const val ANCHOR_DRIFT_MS = 60L

/** Последняя известная по часам позиция плеера и когда она получена. */
data class LyricsAnchor(val positionMs: Long, val atMs: Long, val playing: Boolean)

/** Позиция в момент [nowMs]: идёт — от якоря с опережением; пауза и буферизация — позиция якоря. */
fun positionAt(anchor: LyricsAnchor, nowMs: Long): Long =
    if (!anchor.playing) {
        anchor.positionMs
    } else {
        anchor.positionMs + (nowMs - anchor.atMs).coerceAtLeast(0) + LEAD_MS
    }

/** Сколько до начала следующей строки; `null` — после последней метки. */
fun untilNextMs(lines: List<LyricLine>, positionMs: Long): Long? =
    lines.firstOrNull { it.timeMs > positionMs }?.let { it.timeMs - positionMs }

/** Номер строки, которая светится в момент [nowMs]; `-1` — до первой метки. */
fun activeAt(lines: List<LyricLine>, anchor: LyricsAnchor, nowMs: Long): Int =
    LrcParser.activeLine(lines, positionAt(anchor, nowMs)) ?: -1

/**
 * Нужен ли новый якорь по свежему опросу: сменилось «играет» или реальная позиция расходится с
 * прогнозом (без опережения) больше чем на [ANCHOR_DRIFT_MS]. Так таймер строки не
 * перезапускается на каждом опросе.
 */
fun anchorStale(anchor: LyricsAnchor, nowMs: Long, positionMs: Long, playing: Boolean): Boolean {
    if (anchor.playing != playing) return true
    val forecast = if (playing) anchor.positionMs + (nowMs - anchor.atMs).coerceAtLeast(0) else anchor.positionMs
    return kotlin.math.abs(positionMs - forecast) > ANCHOR_DRIFT_MS
}
