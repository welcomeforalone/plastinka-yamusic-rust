package ru.plastinka.ui

import android.content.Context
import android.widget.Toast
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Relink
import ru.plastinka.data.Track
import ru.plastinka.offline.OfflineState
import ru.plastinka.playback.QueueHolder
import ru.plastinka.sync.PlayRole
import ru.plastinka.sync.SyncPlayBridge

/** Подсказка при нажатии на трек, которому играть нечем (текст десктопа). */
const val TRACK_UNAVAILABLE_HINT = "Трек недоступен: его убрали из каталога или он недоступен в вашем регионе"

/**
 * Трек может попасть в очередь: играбелен (доступен, звук FckCensor или найденная копия) либо
 * копию ещё не искали, и сервис найдёт её перед воспроизведением. Единый фильтр для
 * [PlayerController.playQueue] и [planListTap]; читает снимок Compose (состояние поиска копий).
 */
internal fun isQueueable(track: Track): Boolean {
    val stored = track.id in OfflineState.ids
    // Без сети в очередь идут только скачанные.
    if (OfflineState.offline) return stored
    return stored || track.playable || Relink.current?.worthQueueing(track) == true
}

/** Что делает нажатие на строку трека в списке. */
internal sealed interface ListTap {
    /** Трек играет из этого же списка: пауза или продолжение. */
    data object Toggle : ListTap

    /** Тот же список уже в очереди: перейти к треку, порядок перемешивания не трогать. */
    class Seek(val index: Int) : ListTap

    /** Другой список или другой трек без очереди: собрать очередь заново. */
    data object Replace : ListTap

    /** Играть нечем (копии нет, звука нет): сообщение, очередь не меняется. */
    data object Unavailable : ListTap
}

/**
 * Решает, что делать с нажатием на `tracks[index]` (как `play_from` на десктопе).
 * «Тот же список» — совпали заголовок, источник и id играбельных треков; тогда очередь
 * остаётся, меняется только текущий трек. Индекс в очереди считается по позиции нажатого
 * трека среди играбельных, а не по id: в списке бывают дубли. Волна и ведомый «Слушать вместе»
 * (у него своя очередь из присланного трека) всегда собирают очередь заново.
 */
internal fun planListTap(
    tracks: List<Track>,
    index: Int,
    title: String,
    source: HistoryContext?,
    queue: QueueHolder.State,
    slave: Boolean,
    queueable: (Track) -> Boolean,
): ListTap {
    val clicked = tracks.getOrNull(index) ?: return ListTap.Replace
    if (!queueable(clicked)) return ListTap.Unavailable
    if (slave || queue.isWave) return ListTap.Replace
    val playable = tracks.filter(queueable)
    val position = tracks.take(index).count(queueable)
    val context = source ?: HistoryContext.Other(title)
    val same = queue.title == title &&
        queue.context == context &&
        queue.tracks.size == playable.size &&
        queue.tracks.indices.all { queue.tracks.getOrNull(it)?.id == playable.getOrNull(it)?.id }
    return when {
        !same -> ListTap.Replace
        queue.current == position -> ListTap.Toggle
        else -> ListTap.Seek(position)
    }
}

/**
 * Нажатие на строку трека в списке: общая точка входа всех экранов. Недоступному треку без
 * копии показывает подсказку и ничего не меняет; пока копию ищут, очередь стартует с него:
 * сервис ждёт идущий поиск перед воспроизведением.
 */
internal fun PlayerController.playFromList(
    context: Context,
    tracks: List<Track>,
    index: Int,
    title: String,
    source: HistoryContext? = null,
) {
    val slave = SyncPlayBridge.ui.value.role == PlayRole.Slave
    when (val tap = planListTap(tracks, index, title, source, QueueHolder.state.value, slave, ::isQueueable)) {
        ListTap.Toggle -> toggle()
        is ListTap.Seek -> playIndex(tap.index)
        ListTap.Replace -> playQueue(tracks, index, title, source = source, exact = true)
        ListTap.Unavailable ->
            Toast.makeText(context.applicationContext, unavailableHint(), Toast.LENGTH_LONG).show()
    }
}

/** Что делает нажатие на трек в «Недавно играли» листа очереди. */
internal sealed interface HistoryTap {
    /** Трек уже в текущей очереди: играть с него, очередь и перемешивание не трогать. */
    class Seek(val index: Int) : HistoryTap

    /** Очередь из одного этого трека с источником «История». */
    data object Replace : HistoryTap

    /** Играть нечем (копии нет, звука нет): сообщение, очередь не меняется. */
    data object Unavailable : HistoryTap
}

/**
 * Решает, что делать с нажатием на трек из «Недавно играли» (как `play_history` на десктопе):
 * есть в очереди — играем с него; иначе очередь из одного трека, если ему есть чем играть.
 * Ведомый «Слушать вместе» держит чужую очередь из присланных треков, поэтому у него — всегда новая.
 */
internal fun planHistoryTap(
    item: Track,
    queue: QueueHolder.State,
    slave: Boolean,
    queueable: (Track) -> Boolean,
): HistoryTap {
    if (!slave) {
        val index = queue.tracks.indexOfFirst { it.id == item.id }
        if (index >= 0) return HistoryTap.Seek(index)
    }
    return if (queueable(item)) HistoryTap.Replace else HistoryTap.Unavailable
}

/** Нажатие на трек в «Недавно играли»: см. [planHistoryTap]. Недоступному треку — та же подсказка, что в списках. */
internal fun PlayerController.playFromHistory(context: Context, item: Track) {
    val slave = SyncPlayBridge.ui.value.role == PlayRole.Slave
    when (val tap = planHistoryTap(item, QueueHolder.state.value, slave, ::isQueueable)) {
        is HistoryTap.Seek -> playIndex(tap.index)
        HistoryTap.Replace ->
            playQueue(listOf(item), 0, "История", source = HistoryContext.History, exact = true)
        HistoryTap.Unavailable ->
            Toast.makeText(context.applicationContext, unavailableHint(), Toast.LENGTH_LONG).show()
    }
}

private fun unavailableHint(): String =
    if (OfflineState.offline) "Без сети играют только скачанные треки" else TRACK_UNAVAILABLE_HINT

/** Обработчик нажатия на строку списка для экрана: `player` может быть `null` (плеер ещё не готов). */
@Composable
internal fun rememberListPlayer(player: PlayerController?): (List<Track>, Int, String, HistoryContext?) -> Unit {
    val context = LocalContext.current
    return remember(player, context) {
        { tracks, index, title, source -> player?.playFromList(context, tracks, index, title, source) }
    }
}
