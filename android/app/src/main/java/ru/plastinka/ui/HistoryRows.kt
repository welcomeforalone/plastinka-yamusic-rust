package ru.plastinka.ui

import ru.plastinka.data.HistoryContext
import ru.plastinka.data.HistoryDay
import ru.plastinka.data.Track
import ru.plastinka.data.dayLabel
import java.time.LocalDate

/** Сколько строк треков показываем на экране «История» (как `MAX_ROWS` на десктопе). */
const val HISTORY_MAX_ROWS = 200

/** Строка экрана истории; [key] уникален и устойчив между перестроениями списка. */
sealed interface HistoryRow {
    val key: String

    /** Заголовок дня. */
    data class Header(val label: String, override val key: String) : HistoryRow

    /** Строка контекста группы; [first] — первый трек группы (его обложка). */
    data class Context(val context: HistoryContext, val first: Track?, override val key: String) : HistoryRow

    /**
     * Трек группы. [queue] — все треки этой группы, [queueIndex] — место трека в ней:
     * нажатие играет очередь группы с этого трека.
     */
    data class Item(
        val track: Track,
        val queue: List<Track>,
        val queueIndex: Int,
        val device: String?,
        override val key: String,
    ) : HistoryRow
}

/**
 * Дни → группы → треки в порядке экрана: заголовок дня, строка контекста,
 * треки группы. Показывается не больше [limit] треков; день и контекст без
 * единого трека после предела не добавляются. Группы без треков пропускаются.
 */
fun historyRows(days: List<HistoryDay>, today: LocalDate, limit: Int = HISTORY_MAX_ROWS): List<HistoryRow> {
    val rows = ArrayList<HistoryRow>()
    var shown = 0
    for ((dayIndex, day) in days.withIndex()) {
        if (shown >= limit) break
        var headerAdded = false
        for ((groupIndex, group) in day.groups.withIndex()) {
            if (shown >= limit) break
            if (group.tracks.isEmpty()) continue
            if (!headerAdded) {
                rows += HistoryRow.Header(dayLabel(day.date, today), "d$dayIndex")
                headerAdded = true
            }
            rows += HistoryRow.Context(group.context, group.tracks.firstOrNull(), "c$dayIndex:$groupIndex")
            for ((index, track) in group.tracks.withIndex()) {
                if (shown >= limit) break
                shown += 1
                rows += HistoryRow.Item(
                    track,
                    group.tracks,
                    index,
                    group.devices[track.id],
                    "t$dayIndex:$groupIndex:$index:${track.id}",
                )
            }
        }
    }
    return rows
}
