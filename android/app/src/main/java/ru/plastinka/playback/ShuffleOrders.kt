package ru.plastinka.playback

import androidx.annotation.OptIn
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
