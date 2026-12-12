package ru.plastinka.playback

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ShuffleOrder
import java.util.Random

/**
 * Порядок перемешивания длиной [length]: [first] стоит первым, остальные индексы идут
 * вперемешку (по [seed]). `DefaultShuffleOrder` ExoPlayer сам ставит стартовый трек в случайное
 * место порядка, и треки, стоящие в порядке раньше него, без повтора списка не сыграют.
 * Индекс вне списка даёт обычную случайную перестановку.
 */
internal fun shuffleOrderWithFirst(length: Int, first: Int, seed: Long): IntArray {
    if (length <= 0) return IntArray(0)
    val rest = (0 until length).filter { it != first }.toMutableList()
    rest.shuffle(Random(seed))
    val head = if (first in 0 until length) listOf(first) else emptyList()
    return (head + rest).toIntArray()
}

/**
 * Порядок перемешивания плеера: [first] первым, остальные вперемешку. Пустой плейлист не трогаем.
 * `setShuffleOrder` в Media3 помечен нестабильным API: им пользуемся осознанно.
 */
@OptIn(UnstableApi::class)
internal fun ExoPlayer.setShuffleFirst(first: Int) {
    val count = mediaItemCount
    if (count <= 0) return
    val seed = System.nanoTime()
    setShuffleOrder(ShuffleOrder.DefaultShuffleOrder(shuffleOrderWithFirst(count, first, seed), seed))
}

/** Включить перемешивание так, чтобы текущий трек шёл первым (как `queue.shuffle` на десктопе). */
internal fun ExoPlayer.enableShuffleFromCurrent() {
    if (!shuffleModeEnabled) setShuffleFirst(currentMediaItemIndex)
    shuffleModeEnabled = true
}

/**
 * Куда в списке плеера встанет вставляемый трек: сразу за играющим ([next]) или в самый конец.
 * `current` — индекс играющего, `count` — длина списка до вставки.
 */
internal fun queueInsertIndex(next: Boolean, current: Int, count: Int): Int =
    if (next) (current + 1).coerceIn(0, count) else count

/**
 * Порядок перемешивания после вставки элемента [inserted]: `DefaultShuffleOrder` кладёт новый элемент
 * в случайное место, а нужен конкретный. Элемент убирается из [order] и ставится сразу после
 * [after] (играющего) или в самый конец, если [after] `null` или его в порядке нет.
 * Остальной порядок не меняется.
 */
internal fun shuffleOrderAfterInsert(order: IntArray, inserted: Int, after: Int?): IntArray {
    val rest = order.filter { it != inserted }.toMutableList()
    val position = after?.let { rest.indexOf(it) }?.takeIf { it >= 0 }?.plus(1) ?: rest.size
    rest.add(position, inserted)
    return rest.toIntArray()
}

/** Нынешний порядок перемешивания плеера: индексы элементов в порядке проигрывания. */
@OptIn(UnstableApi::class)
internal fun ExoPlayer.currentShuffleOrder(): IntArray {
    val timeline = currentTimeline
    val out = ArrayList<Int>()
    var at = timeline.getFirstWindowIndex(true)
    while (at != C.INDEX_UNSET && out.size < timeline.windowCount) {
        out.add(at)
        at = timeline.getNextWindowIndex(at, Player.REPEAT_MODE_OFF, true)
    }
    return out.toIntArray()
}

/**
 * Вставить элемент на место [at] и, если перемешивание включено, поставить его в порядке сразу
 * после [after] (`null` — в конец порядка). Без перемешивания порядок — порядок списка.
 */
@OptIn(UnstableApi::class)
internal fun ExoPlayer.insertOrdered(item: MediaItem, at: Int, after: Int?) {
    addMediaItem(at, item)
    if (!shuffleModeEnabled) return
    val seed = System.nanoTime()
    val order = shuffleOrderAfterInsert(currentShuffleOrder(), at, after)
    setShuffleOrder(ShuffleOrder.DefaultShuffleOrder(order, seed))
}
