package ru.plastinka.playback

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Track

/** Очередь воспроизведения, общая для UI и сервиса. */
object QueueHolder {

    data class State(
        val tracks: List<Track> = emptyList(),
        /** Индекс играющего трека или -1. */
        val current: Int = -1,
        val title: String = "",
        /** Очередь — «Моя волна»: сервис шлёт события и догружает порции. */
        val isWave: Boolean = false,
        /** Откуда очередь: для локального журнала прослушиваний. */
        val context: HistoryContext = HistoryContext.Other(""),
        /** Волна запущена «по треку»: seed `track:{id}`; `null` — обычная «Моя волна». Подпись — [title]. */
        val waveSeed: String? = null,
    )

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state

    /**
     * Догрузка волны для строки «Далее» (как `wave.waiting` и `wave.blocked` на десктопе).
     * `waiting` — очередь кончилась, ждём порцию. `blocked` — следующего трека нет и новых волна
     * не нашла. Пишет сервис с любого потока; читает экран волны.
     */
    data class WaveLoad(val waiting: Boolean = false, val blocked: Boolean = false)

    private val _waveLoad = MutableStateFlow(WaveLoad())
    val waveLoad: StateFlow<WaveLoad> = _waveLoad

    /** Ждём порцию (или перестали): ожидание снимает отметку «ничего не нашлось». */
    fun setWaveWaiting(waiting: Boolean) {
        _waveLoad.update { if (waiting) WaveLoad(waiting = true) else it.copy(waiting = false) }
    }

    /** Волна не нашла новых треков: ждать порцию дальше бесполезно. */
    fun setWaveBlocked() {
        _waveLoad.value = WaveLoad(blocked = true)
    }

    /** Сколько треков помним в «Недавно играли» (как на десктопе). */
    const val RECENT_LIMIT = 20

    /**
     * История сеанса: треки, которые зазвучали и сменились другим, новые в
     * конце. Только в памяти, между запусками не хранится.
     */
    private val _session = MutableStateFlow<List<Track>>(emptyList())
    val sessionHistory: StateFlow<List<Track>> = _session

    /** Трек зазвучал и сменился. Подряд идущий повтор того же трека не дублируется. */
    fun recordSession(track: Track) {
        _session.update { list ->
            if (list.lastOrNull()?.id == track.id) list else (list + track).takeLast(RECENT_LIMIT)
        }
    }

    private val _likes = MutableStateFlow<Set<String>>(emptySet())
    val likedIds: StateFlow<Set<String>> = _likes

    fun set(
        tracks: List<Track>,
        startIndex: Int,
        title: String,
        isWave: Boolean = false,
        source: HistoryContext? = null,
        waveSeed: String? = null,
    ) {
        // Источник не назван: волна или просто подпись очереди.
        val context = source ?: if (isWave) HistoryContext.Wave else HistoryContext.Other(title)
        _state.value = State(tracks, startIndex, title, isWave, context, waveSeed.takeIf { isWave })
        // Новая очередь: прежние ожидание и отметка «ничего не нашлось» не относятся к ней.
        _waveLoad.value = WaveLoad()
    }

    /** Добавить догруженную порцию волны в конец очереди. */
    fun append(tracks: List<Track>) {
        _state.value = _state.value.copy(tracks = _state.value.tracks + tracks)
        // Порция пришла: следующий трек появился.
        if (_waveLoad.value.blocked) _waveLoad.value = WaveLoad(waiting = _waveLoad.value.waiting)
    }

    /**
     * Вставить трек в очередь на место [index] (сдвигая остальные); индекс текущего трека
     * пересчитывается. Порядок в плеере меняет вызывающий, этот вызов — только копия для интерфейса.
     */
    fun insert(index: Int, track: Track) {
        val state = _state.value
        val at = index.coerceIn(0, state.tracks.size)
        val tracks = state.tracks.toMutableList().also { it.add(at, track) }
        val current = if (state.current >= at && state.current >= 0) state.current + 1 else state.current
        _state.value = state.copy(tracks = tracks, current = current)
        // Новый трек появился впереди: отметка «ничего не нашлось» устарела.
        if (_waveLoad.value.blocked) _waveLoad.value = WaveLoad(waiting = _waveLoad.value.waiting)
    }

    /**
     * Очередь и ожидание волны сбрасываются вместе со службой: у новой службы плеер пуст, и прежний
     * трек в интерфейсе означал бы очередь, которой в плеере нет. История сеанса и лайки остаются.
     */
    fun clear() {
        _state.value = State()
        _waveLoad.value = WaveLoad()
        chosenId = null
    }

    fun setCurrent(index: Int) {
        _state.value = _state.value.copy(current = index)
    }

    /**
     * Трек, который пользователь включил сам (нажал в списке или в очереди):
     * Slopless его не пропускает. Следующий/предыдущий выбор не меняют.
     */
    @Volatile
    var chosenId: String? = null

    fun setLikes(ids: Set<String>) {
        _likes.value = ids
    }

    /**
     * Поставить или убрать сердце у id (не переключить: целевое значение известно в момент нажатия).
     * `rollback` — откат после ошибки записи: список «Мне нравится» вернёт строку на прежнее место.
     */
    fun setLike(trackId: String, liked: Boolean, rollback: Boolean = false) {
        if (_likes.value.contains(trackId) == liked) return
        if (rollback && liked) rolledBack.add(trackId)
        // Откат приходит и с фонового потока сервиса: набор меняем атомарно.
        _likes.update { if (liked) it + trackId else it - trackId }
    }

    /** Id, чей лайк вернулся откатом (а не новым нажатием): для места строки в списке. */
    private val rolledBack: MutableSet<String> = java.util.concurrent.ConcurrentHashMap.newKeySet()

    /** `true`, если лайк этого id вернулся откатом; отметка снимается. */
    fun consumeRollback(trackId: String): Boolean = rolledBack.remove(trackId)

    /** Добавить сердца разом: сверка списка не увидит половину набора. */
    fun addLikes(ids: Set<String>) {
        _likes.update { if (it.containsAll(ids)) it else it + ids }
    }

    /** Убрать сердце только у нас: сервер сам снимает «Нравится» при «Не нравится». */
    fun removeLike(trackId: String) {
        if (_likes.value.contains(trackId)) _likes.update { it - trackId }
    }

    fun currentTrack(): Track? = _state.value.tracks.getOrNull(_state.value.current)
}

/**
 * Индекс в очереди приложения для элемента, который сейчас в плеере. `playerIndex` — индекс окна
 * плеера, `playerMediaId` — id его элемента. Совпал с очередью — он же. Не совпал — ближайший к
 * `playerIndex` трек очереди с тем же id (очередь и плеер разошлись по порядку). Такого трека нет —
 * `null`: вызывающий оставляет прежний индекс и пишет расхождение в журнал.
 */
fun reconcileIndex(tracks: List<Track>, playerIndex: Int, playerMediaId: String?): Int? {
    if (playerMediaId == null) return playerIndex
    if (tracks.getOrNull(playerIndex)?.id == playerMediaId) return playerIndex
    var best: Int? = null
    tracks.forEachIndexed { i, t ->
        if (t.id == playerMediaId) {
            val nearest = best?.let { kotlin.math.abs(it - playerIndex) } ?: Int.MAX_VALUE
            if (kotlin.math.abs(i - playerIndex) < nearest) best = i
        }
    }
    return best
}

/**
 * Строка для журнала: что показывает интерфейс и что в плеере (только номера, без названий).
 * Разные id — пометка «РАСХОЖДЕНИЕ».
 */
fun queueSnapshot(
    shown: Track?,
    shownIndex: Int,
    queueSize: Int,
    playerId: String?,
    playerIndex: Int,
    playerCount: Int,
): String {
    val diverged = shown != null && playerId != null && shown.id != playerId
    return "UI id ${shown?.id ?: "-"} ($shownIndex из $queueSize), плеер id ${playerId ?: "-"} " +
        "($playerIndex из $playerCount)" + if (diverged) " РАСХОЖДЕНИЕ" else ""
}

/** Трек состояния очереди. */
fun QueueHolder.State.currentTrack(): Track? = tracks.getOrNull(current)

/**
 * «Недавно играли»: сборка из трёх источников (как `merge_recent` на десктопе).
 * Порядок важности: история сеанса (`session`, от старых к новым), уже
 * сыгранные треки очереди перед текущим (`queueBefore`, ближайший первым),
 * серверная история (`server`, свежие первыми). Повторы по id отбрасываются:
 * остаётся вхождение, ближайшее к текущему; сам текущий трек не показывается.
 * Не больше `limit`; результат от старых к новым — самые свежие рядом с
 * «Сейчас играет».
 */
fun mergeRecent(
    currentId: String?,
    session: List<Track>,
    queueBefore: List<Track>,
    server: List<Track>,
    limit: Int,
): List<Track> {
    val seen = HashSet<String>()
    currentId?.let(seen::add)
    val out = ArrayList<Track>()
    for (track in session.asReversed() + queueBefore + server) {
        if (out.size >= limit) break
        if (seen.add(track.id)) out += track
    }
    out.reverse()
    return out
}

/**
 * Заголовок очереди ведомого «Слушать вместе» (как `together_launch` на десктопе): «Слушаю с {имя}»
 * или, пока имя ведущего неизвестно, «Слушаю вместе». Он же — подпись источника на экране волны.
 */
fun togetherQueueTitle(peerName: String?): String =
    if (peerName.isNullOrBlank()) "Слушаю вместе" else "Слушаю с $peerName"
