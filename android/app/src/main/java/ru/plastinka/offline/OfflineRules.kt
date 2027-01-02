package ru.plastinka.offline

import ru.plastinka.data.AudioQuality
import ru.plastinka.data.FckSound
import ru.plastinka.data.LocalLikes
import ru.plastinka.data.ownTrack
import ru.plastinka.data.Track

/*
 * Правила офлайна без Android, диска и сети: лимиты, причины, вытеснение, очередь загрузки.
 */

/** Сколько лайков держать; 0 — все. */
val LIKES_LIMITS = listOf(100, 300, 500, 1000, 0)
const val LIKES_LIMIT_DEFAULT = 500

/** Сколько прослушанных держать: отдельный счёт. */
val PLAYED_LIMITS = listOf(50, 100, 300)
const val PLAYED_LIMIT_DEFAULT = 100

/** Предел места на все копии вместе, ГБ. */
val SPACE_LIMITS_GB = listOf(1, 5, 10, 20, 50)
const val SPACE_LIMIT_DEFAULT_GB = 5

const val GIB = 1024L * 1024 * 1024

/** Меньше свободного на устройстве — ничего не сохраняем. */
const val MIN_FREE_BYTES = GIB

/** Сообщение, когда всё место занято скачанным вручную (или более важным). */
const val NO_ROOM_TEXT = "Не хватает места по лимиту"

data class OfflineSettings(
    val likes: Boolean = false,
    val likesLimit: Int = LIKES_LIMIT_DEFAULT,
    val played: Boolean = false,
    val playedLimit: Int = PLAYED_LIMIT_DEFAULT,
    val capBytes: Long = SPACE_LIMIT_DEFAULT_GB * GIB,
)

/** Чем важнее копия: вытесняются меньшие. */
data class Priority(val tier: Int, val order: Long) : Comparable<Priority> {
    override fun compareTo(other: Priority): Int =
        if (tier != other.tier) tier.compareTo(other.tier) else order.compareTo(other.order)

    companion object {
        const val PLAYED = 0
        const val LIKE = 1
        const val MANUAL = 2
    }
}

/** Ручные выше лайков, новые лайки выше старых, сыгранное ниже всех (давно не игравшее — первым). */
fun priorityOf(reasons: Set<Reason>, likeRank: Int, playedAt: Long): Priority = when {
    Reason.Manual in reasons -> Priority(Priority.MANUAL, 0)
    Reason.Like in reasons -> Priority(Priority.LIKE, -likeRank.toLong())
    else -> Priority(Priority.PLAYED, playedAt)
}

fun priorityOf(e: OfflineEntry): Priority = priorityOf(e.reasons, e.likeRank, e.playedAt)

/** [fits] — новое помещается (с учётом удаления [remove]). */
data class Eviction(val fits: Boolean, val remove: List<String>)

/**
 * Что удалить, чтобы копии вместе с [incoming] байтами уложились в [capBytes]. Уходит только то,
 * что ниже [priority] по важности; скачанное вручную и играющий трек ([playingId]) не трогаются.
 * Новое не помещается — ничего не удаляется. Без нового ([priority] == `null`, уменьшили предел)
 * удаляется всё, что можно, пока не уложимся.
 */
fun planEviction(
    entries: Collection<OfflineEntry>,
    capBytes: Long,
    incoming: Long,
    priority: Priority?,
    playingId: String?,
): Eviction {
    var need = entries.sumOf { it.size } + incoming - capBytes
    if (need <= 0) return Eviction(true, emptyList())
    val remove = ArrayList<String>()
    val candidates = entries
        .filter { Reason.Manual !in it.reasons && it.id != playingId }
        .filter { priority == null || priorityOf(it) < priority }
        .sortedBy { priorityOf(it) }
    for (e in candidates) {
        if (need <= 0) break
        remove.add(e.id)
        need -= e.size
    }
    return when {
        need <= 0 -> Eviction(true, remove)
        priority == null -> Eviction(false, remove)
        else -> Eviction(false, emptyList())
    }
}

/**
 * Номера «Мне нравится» вместе с местными сердцами: причину «лайк» снимают по этому списку, а не
 * только по списку сервиса, иначе копии треков из списка FckCensor удалялись бы. [local] `null` —
 * файл сердец не прочитан: тогда уже скачанные как лайк остаются на своих местах.
 */
fun likeIdsWithLocal(service: List<String>, uid: Long, local: LocalLikes?, index: OfflineIndex): List<String> {
    val ids = service.filterNot(::ownTrack)
    if (local != null) return local.insert(uid, ids, { it }, { it })
    val out = ids.toMutableList()
    index.entries.values
        .filter { ownTrack(it.id) && Reason.Like in it.reasons }
        .sortedBy { it.likeRank }
        .forEach { out.add(it.likeRank.coerceIn(0, out.size), it.id) }
    return out
}

/** Индекс после пересчёта причин и номера копий, файлы которых надо удалить. */
data class Reconciled(val index: OfflineIndex, val removed: List<String>)

/**
 * Пересчёт причин. [likes] — номера «Мне нравится», новые первыми; `null` — список неизвестен,
 * причину «лайк» не трогаем. Снятый лайк теряет причину «лайк»; при включённом переключателе она
 * есть только у первых N. Выключенный переключатель уже скачанное не удаляет. Сыгранные держатся
 * только последние N. Копия без причин уходит; играющую ([playingId]) пока не трогаем.
 */
fun reconcile(index: OfflineIndex, likes: List<String>?, settings: OfflineSettings, playingId: String?): Reconciled {
    val entries = LinkedHashMap(index.entries)
    var excluded = index.excluded
    if (likes != null) {
        val ranks = HashMap<String, Int>()
        likes.forEachIndexed { i, id -> ranks.putIfAbsent(id, i) }
        excluded = excluded.filterTo(HashSet()) { it in ranks }
        val limit = if (settings.likesLimit <= 0) Int.MAX_VALUE else settings.likesLimit
        for ((id, e) in entries.toMap()) {
            val rank = ranks[id]
            var reasons = e.reasons
            if (rank == null) {
                reasons = reasons - Reason.Like
            } else if (settings.likes) {
                reasons = if (rank < limit && id !in excluded) reasons + Reason.Like else reasons - Reason.Like
            }
            entries[id] = e.copy(reasons = reasons, likeRank = rank ?: Int.MAX_VALUE)
        }
    }
    val wanted = LinkedHashMap(index.wanted)
    if (settings.played) {
        val played = (
            entries.values.filter { Reason.Played in it.reasons }.map { it.id to it.playedAt } +
                wanted.values.filter { Reason.Played in it.reasons && it.id !in entries }.map { it.id to it.playedAt }
            ).sortedByDescending { it.second }
        for ((id, _) in played.drop(settings.playedLimit)) {
            entries[id]?.let { entries[id] = it.copy(reasons = it.reasons - Reason.Played) }
            wanted[id]?.let { wanted[id] = it.copy(reasons = it.reasons - Reason.Played) }
        }
    }
    wanted.values.removeAll { it.reasons.isEmpty() }
    val removed = entries.values.filter { it.reasons.isEmpty() && it.id != playingId }.map { it.id }
    removed.forEach { entries.remove(it) }
    return Reconciled(OfflineIndex(entries, wanted, excluded), removed)
}

/** Очередной трек на загрузку. */
data class Candidate(
    val id: String,
    val reasons: Set<Reason>,
    val priority: Priority,
    val track: Track?,
    val playedAt: Long = 0,
    val likeRank: Int = Int.MAX_VALUE,
)

/**
 * Что качать и в каком порядке: сначала скачанное вручную, затем лайки от новых к старым, затем
 * прослушанное. [refresh] — копии, звук которых сменился (замена FckCensor): качаются заново.
 */
fun candidates(
    index: OfflineIndex,
    likes: List<Track>?,
    settings: OfflineSettings,
    skip: Set<String>,
    refresh: Set<String> = emptySet(),
): List<Candidate> {
    val out = LinkedHashMap<String, Candidate>()
    fun add(c: Candidate) {
        if (c.id !in skip && c.id !in out && (c.id !in index.entries || c.id in refresh)) out[c.id] = c
    }
    for (id in refresh) {
        val e = index.entries[id] ?: continue
        add(Candidate(id, e.reasons, priorityOf(e), e.track, e.playedAt, e.likeRank))
    }
    val rankOf = HashMap<String, Int>()
    likes?.forEachIndexed { i, t -> rankOf.putIfAbsent(t.id, i) }
    for (w in index.wanted.values) {
        if (Reason.Manual !in w.reasons) continue
        val rank = rankOf[w.id] ?: Int.MAX_VALUE
        add(Candidate(w.id, w.reasons, priorityOf(w.reasons, rank, w.playedAt), w.track, w.playedAt, rank))
    }
    if (settings.likes && likes != null) {
        val limit = if (settings.likesLimit <= 0) likes.size else settings.likesLimit
        likes.take(limit).forEachIndexed { rank, t ->
            if (t.id in index.excluded) return@forEachIndexed
            val reasons = setOf(Reason.Like) + index.wanted[t.id]?.reasons.orEmpty()
            add(Candidate(t.id, reasons, priorityOf(reasons, rank, 0), t, index.wanted[t.id]?.playedAt ?: 0, rank))
        }
    }
    if (settings.played) {
        index.wanted.values.filter { Reason.Played in it.reasons }.sortedByDescending { it.playedAt }.forEach { w ->
            add(Candidate(w.id, w.reasons, priorityOf(w.reasons, Int.MAX_VALUE, w.playedAt), w.track, w.playedAt))
        }
    }
    return out.values.toList()
}

/** Грубая оценка размера файла: чтобы не качать то, что заведомо не поместится. */
fun estimateBytes(durationMs: Long?, quality: AudioQuality): Long {
    val perMs = when (quality) {
        AudioQuality.Lossless -> 125L
        AudioQuality.Normal -> 32L
        AudioQuality.Low -> 10L
    }
    return (durationMs ?: (4 * 60_000L)) * perMs
}

/** Можно ли играть копию вместо потока. */
enum class CopyUse {
    Use,

    /** Решение FckCensor сменилось: при сети играет поток, копия качается заново; без сети — копия. */
    Stale,

    /** Пользователь заменил звук своим файлом: копия не играет. */
    Never,
}

/**
 * Годится ли копия с источником [source] под решение FckCensor без сети [quick] (`null` — ещё
 * неизвестно) для трека [id]; [available] — трек доступен (иначе в копии может лежать копия из
 * другого релиза).
 */
fun copyUse(source: String, quick: FckSound?, id: String, available: Boolean): CopyUse {
    val match = when (quick) {
        null, FckSound.Pending -> true
        is FckSound.File -> return CopyUse.Never
        is FckSound.Direct -> source == DIRECT_SOURCE
        is FckSound.Yandex ->
            // Трек только из списка: без списка Яндекс не замена, копия — единственный звук.
            if (ownTrack(id) && quick.id == id) true
            else if (quick.id == id && !available) source != DIRECT_SOURCE else source == yandexSource(quick.id)
    }
    // Индекс восстановлен по файлам: что лежит в файле, неизвестно — играем как есть.
    return if (match || source.isEmpty()) CopyUse.Use else CopyUse.Stale
}

const val DIRECT_SOURCE = "direct"

fun yandexSource(id: String): String = "yandex:$id"
