package ru.plastinka.offline

import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.FckSound
import ru.plastinka.data.Loudness
import ru.plastinka.data.Prefs
import ru.plastinka.data.Track
import ru.plastinka.download.DownloadOutcome
import ru.plastinka.download.Fetched
import ru.plastinka.download.Sink
import ru.plastinka.download.SoundFetcher
import ru.plastinka.download.SoundSource
import ru.plastinka.download.WriteMode
import ru.plastinka.download.nothingToDownloadText
import ru.plastinka.download.platform.JobPlan
import ru.plastinka.download.platform.OkHttpDownloadNet
import ru.plastinka.download.platform.planJob
import ru.plastinka.playback.AccountHolder
import ru.plastinka.playback.AuthEvents
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack
import java.io.File
import java.util.concurrent.Executors

/** Почему загрузка в офлайн стоит. */
enum class OfflineBlock(val text: String) {
    Paused("Загрузка приостановлена"),
    TimeLimit("Система ограничила время фоновой загрузки. Продолжим при следующем открытии приложения"),
    NoNetwork("Нет сети: загрузка продолжится, когда она появится"),
    Wifi("Ждём Wi-Fi"),
    Backoff("Сервер не отвечает, повторим позже"),
    DiskLow("На устройстве свободно меньше 1 ГБ"),
}

/** Что видят настройки и служба. */
data class OfflineStatus(
    val used: Long = 0,
    val count: Int = 0,
    val running: Int = 0,
    /** Сколько ещё ждёт загрузки (вместе с идущими). */
    val pending: Int = 0,
    val block: OfflineBlock? = null,
    /** Предел места заполнен: дальше по очереди не качаем. */
    val full: Boolean = false,
) {
    val active: Boolean get() = running > 0
}

/**
 * Офлайн-копии и очередь их загрузки, один на приложение. Очередь и счётчики трогаются только с
 * главного потока; диск — в своём потоке по порядку, сеть — на `Dispatchers.IO`.
 *
 * Правило 2: копии открыты только аккаунту с подтверждённым Плюсом или с годной записью о
 * проверке ([AccountHolder.offlineUid]); качаем только с подтверждённым Плюсом
 * ([AccountHolder.uid]). Токен читается только для запросов к API, в журнал идут номера треков.
 */
object OfflineHolder {
    private const val PARALLEL = 2
    private val BACKOFF_MS = longArrayOf(30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val disk = Executors.newSingleThreadExecutor { r -> Thread(r, "offline-disk").apply { isDaemon = true } }
        .asCoroutineDispatcher()
    private var app: PlastinkaApp? = null
    private var root: File? = null

    @Volatile
    private var store: OfflineStore? = null

    private val _status = MutableStateFlow(OfflineStatus())
    val status: StateFlow<OfflineStatus> = _status

    /** «Мне нравится», новые первыми; `null` — неизвестно. */
    private var likes: List<Track>? = null

    /** Список получен от сервиса в этом сеансе: изменения сердец правят его. */
    private var likesConfirmed = false

    private val workers = HashMap<String, Job>()
    private val skip = HashSet<String>()
    private val refresh = HashSet<String>()
    private val failures = HashMap<String, Int>()
    private var failuresInRow = 0
    private var backoffLevel = 0
    private var pausedUntil = 0L
    private var resume: Job? = null
    private var timedOut = false
    private var diskLow = false
    private var full = false

    /** Копии этой важности и ниже уже не поместились: не качаем их впустую. */
    private var roomFloor: Priority? = null
    private var serviceOn = false

    fun init(app: PlastinkaApp) {
        this.app = app
        root = File(app.filesDir, "offline")
        scope.launch {
            var seen = NetworkMonitor.state.value
            NetworkMonitor.state.collect { net ->
                if (net != seen) {
                    seen = net
                    resetHolds()
                    pump()
                }
            }
        }
        scope.launch { QueueHolder.likedIds.collect(::onLikesChanged) }
    }

    private fun settings() = OfflineSettings(
        likes = Prefs.offlineLikes,
        likesLimit = Prefs.offlineLikesLimit,
        played = Prefs.offlinePlayed,
        playedLimit = Prefs.offlinePlayedLimit,
        capBytes = Prefs.offlineSpaceGb * GIB,
    )

    private fun playingId(): String? = QueueHolder.currentTrack()?.id

    // ------------------------------------------------------------ аккаунт

    /** Аккаунт [uid] подтверждён (сетью или записью о проверке): открываем его копии. */
    fun onAccount(uid: Long) {
        val root = root ?: return
        OfflineState.passMode = AccountHolder.offlineUid != null
        val dir = File(root, uid.toString())
        if (store?.dir == dir) {
            pump()
            return
        }
        stopWorkers()
        likes = null
        likesConfirmed = false
        val opened = OfflineStore(dir)
        store = opened
        scope.launch {
            val snapshot = withContext(disk) {
                opened.load()
                // Копии прежнего аккаунта (из него вышли) не храним.
                root.listFiles().orEmpty().filter { it.isDirectory && it != dir }.forEach { it.deleteRecursively() }
                opened.readLikes()
            }
            if (store !== opened) return@launch
            if (likes == null) likes = snapshot
            reconcileNow()
        }
    }

    /** Выход или потеря Плюса: копии закрыты, загрузка остановлена. */
    fun onAccountCleared() {
        store = null
        OfflineState.passMode = false
        likes = null
        likesConfirmed = false
        stopWorkers()
        OfflineState.ids = emptySet()
        publish()
    }

    /** Выход из аккаунта: копии, индексы, снимки и запись о проверке удаляются. */
    fun deleteEverything() {
        onAccountCleared()
        OfflineGate.forget()
        Prefs.changeOfflineUid(0)
        val root = root ?: return
        scope.launch { withContext(disk) { root.deleteRecursively() } }
    }

    // ------------------------------------------------------------ «Мне нравится»

    /** Список «Мне нравится» получен от сервиса: снимок на диск, новые лайки в очередь. */
    fun onLikesLoaded(tracks: List<Track>) {
        val current = store ?: return
        likes = tracks
        likesConfirmed = true
        roomFloor = null
        scope.launch {
            withContext(disk) { if (store === current) current.writeLikes(tracks) }
            reconcileNow()
        }
    }

    /** Сердце поставили или сняли: список и снимок меняются сразу. */
    private fun onLikesChanged(ids: Set<String>) {
        val old = likes ?: return
        val current = store ?: return
        if (!likesConfirmed) return
        val known = old.mapTo(HashSet()) { it.id }
        val added = ids.filter { it !in known }.map { id ->
            QueueHolder.state.value.tracks.firstOrNull { it.id == id } ?: placeholder(id)
        }
        val next = added + old.filter { it.id in ids }
        if (next.size == old.size && added.isEmpty()) return
        likes = next
        roomFloor = null
        scope.launch {
            withContext(disk) { if (store === current) current.writeLikes(next.filter { it.sourceTitle.isNotEmpty() }) }
            reconcileNow()
        }
    }

    /** Лайк трека, которого мы ещё не видели: сведения спросим перед загрузкой. */
    private fun placeholder(id: String) = Track(id, "", emptyList(), null, null, null, true, null)

    /** Снимок «Мне нравится» аккаунта [uid] для показа без сети. */
    suspend fun likesSnapshot(uid: Long): List<Track> {
        val dir = root?.let { File(it, uid.toString()) } ?: return emptyList()
        return withContext(disk) { OfflineStore(dir).readLikes().orEmpty() }
    }

    /** Громкость того, что лежит в копии. */
    fun loudnessOf(id: String): Loudness? = store?.takeIf { it.loaded }?.snapshot()?.entries?.get(id)?.loudness

    /** Треки с копией у аккаунта [uid] (для продолжения с наушников до открытия копий). */
    suspend fun idsOf(uid: Long): Set<String> {
        val dir = root?.let { File(it, uid.toString()) } ?: return emptySet()
        return withContext(disk) { (store?.takeIf { it.dir == dir } ?: OfflineStore(dir)).snapshot().entries.keys }
    }

    /** Все скачанные треки с известными названиями («Перемешать скачанное»). */
    fun storedTracks(): List<Track> {
        val current = store?.takeIf { it.loaded } ?: return emptyList()
        return current.snapshot().entries.values.mapNotNull { it.track }
    }

    // ------------------------------------------------------------ плеер

    /**
     * Копия вместо потока (поток загрузки плеера). [quick] — решение FckCensor без сети. Звук
     * сменился (замена) и сеть есть — `null`: играет поток, а копия качается заново.
     */
    fun localCopy(id: String, queued: Track?, quick: (Track?) -> FckSound?): OfflineEntry? {
        val current = store ?: return null
        val entry = current.verified(id) ?: return null
        val track = queued ?: entry.track
        return when (copyUse(entry.source, quick(track), id, track?.available ?: true)) {
            CopyUse.Use -> entry
            CopyUse.Never -> null
            CopyUse.Stale ->
                if (NetworkMonitor.state.value.online && AccountHolder.uid != null) {
                    scope.launch {
                        if (refresh.add(id)) pump()
                    }
                    null
                } else {
                    entry
                }
        }
    }

    fun fileOf(id: String): File? = store?.fileOf(id)

    /** Это файл из хранилища копий: только такие файлы плеер имеет право читать. */
    fun isOfflineFile(path: String): Boolean {
        val dir = store?.dir ?: return false
        val file = File(path)
        return file.parentFile == dir && OfflineStore.safeId(file.name)
    }

    /** Копия зазвучала: для вытеснения «давно не игравших». */
    fun onSounded(id: String) = edit { index ->
        val entry = index.entries[id] ?: return@edit index
        index.copy(entries = index.entries + (id to entry.copy(playedAt = System.currentTimeMillis())))
    }

    /** Трек доигран до конца («Сохранять прослушанное»). */
    fun onPlayedToEnd(track: Track) {
        if (!Prefs.offlinePlayed) return
        val current = store ?: return
        val now = System.currentTimeMillis()
        scope.launch {
            withContext(disk) {
                current.update { index ->
                    val entry = index.entries[track.id]
                    if (entry != null) {
                        val played = entry.copy(reasons = entry.reasons + Reason.Played, playedAt = now)
                        index.copy(entries = index.entries + (track.id to played))
                    } else if (AccountHolder.uid != null) {
                        val old = index.wanted[track.id]
                        val wanted = Wanted(track.id, old?.reasons.orEmpty() + Reason.Played, track, now)
                        index.copy(wanted = index.wanted + (track.id to wanted))
                    } else {
                        index
                    }
                }
            }
            skip.remove(track.id)
            reconcileNow()
        }
    }

    /** Копия не читается: удаляем, а если она нужна, скачаем заново. */
    fun onBroken(id: String) {
        Diagnostics.event("офлайн: копия трека $id не читается, удалена")
        edit { index ->
            val entry = index.entries[id] ?: return@edit index
            val reasons = entry.reasons - Reason.Like
            val wanted = if (reasons.isEmpty()) index.wanted else {
                index.wanted + (id to Wanted(id, reasons, entry.track, entry.playedAt))
            }
            index.copy(entries = index.entries - id, wanted = wanted)
        }
    }

    // ------------------------------------------------------------ действия пользователя

    /** «Скачать» из меню трека. */
    fun request(track: Track) {
        val app = app ?: return
        val current = store
        if (AccountHolder.uid == null || current == null) {
            toast(if (AccountHolder.offlineUid != null) "Без сети скачать нельзя" else "Скачивание доступно только с Плюсом")
            return
        }
        scope.launch {
            val ownFile = withContext(Dispatchers.IO) { app.fckCensor.hasFileReplacement(track.id) }
            if (ownFile || !OfflineStore.safeId(track.id)) {
                toast(nothingToDownloadText(listOf(track.displayTitle)))
                return@launch
            }
            val stored = withContext(disk) {
                var stored = false
                current.update { index ->
                    val entry = index.entries[track.id]
                    val excluded = index.excluded - track.id
                    if (entry != null) {
                        stored = true
                        val manual = entry.copy(reasons = entry.reasons + Reason.Manual)
                        index.copy(entries = index.entries + (track.id to manual), excluded = excluded)
                    } else {
                        val old = index.wanted[track.id]
                        val wanted = Wanted(track.id, old?.reasons.orEmpty() + Reason.Manual, track, old?.playedAt ?: 0)
                        index.copy(wanted = index.wanted + (track.id to wanted), excluded = excluded)
                    }
                }
                stored
            }
            skip.remove(track.id)
            resetHolds()
            if (!stored) {
                toast(
                    when (block()) {
                        OfflineBlock.Wifi -> "Скачается по Wi-Fi"
                        OfflineBlock.NoNetwork -> "Скачается, когда появится сеть"
                        OfflineBlock.Paused -> "Загрузка приостановлена в «Настройки → Офлайн»"
                        else -> "Скачиваем для офлайна"
                    },
                )
            }
            pump()
        }
    }

    /** «Удалить из скачанного». Лайк после этого сам не скачивается. */
    fun remove(id: String) {
        workers.remove(id)?.cancel()
        refresh.remove(id)
        roomFloor = null
        val liked = QueueHolder.likedIds.value.contains(id)
        edit { index ->
            index.copy(
                entries = index.entries - id,
                wanted = index.wanted - id,
                excluded = if (liked) index.excluded + id else index.excluded,
            )
        }
    }

    /** «Удалить всё»: копии и очередь. Автозагрузка выключается, иначе всё скачалось бы снова. */
    fun removeAll() {
        Prefs.changeOfflineLikes(false)
        Prefs.changeOfflinePlayed(false)
        stopWorkers()
        refresh.clear()
        roomFloor = null
        edit { OfflineIndex() }
    }

    /** Настройки офлайна сменились. */
    fun onSettingsChanged() {
        skip.clear()
        failures.clear()
        roomFloor = null
        resetHolds()
        scope.launch { reconcileNow() }
    }

    fun setPaused(paused: Boolean) {
        Prefs.changeOfflinePaused(paused)
        resetHolds()
        pump()
    }

    /** Приложение снова на экране: лимит времени фоновой службы начался заново. */
    fun onForeground() {
        if (!timedOut) return
        timedOut = false
        pump()
    }

    /** Лимит времени службы `dataSync` (Android 15) вышел. */
    fun onTimeLimit() {
        timedOut = true
        pump()
    }

    // ------------------------------------------------------------ очередь

    private fun edit(change: (OfflineIndex) -> OfflineIndex) {
        val current = store ?: return
        scope.launch {
            withContext(disk) { current.update(change) }
            pump()
        }
    }

    /** Пересчёт причин и предела места, затем очередь. */
    private suspend fun reconcileNow() {
        val current = store ?: return
        // Снимок мог отстать: причины «лайк» правим только по списку от сервиса.
        val ids = likes?.takeIf { likesConfirmed }?.map { it.id }
        val settings = settings()
        val playing = playingId()
        withContext(disk) {
            current.update { index ->
                val next = reconcile(index, ids, settings, playing).index
                val over = planEviction(next.entries.values, settings.capBytes, 0, null, playing).remove
                next.copy(entries = next.entries - over.toSet())
            }
        }
        pump()
    }

    private fun resetHolds() {
        pausedUntil = 0
        resume?.cancel()
        failuresInRow = 0
        backoffLevel = 0
        diskLow = false
    }

    private fun block(): OfflineBlock? {
        val net = NetworkMonitor.state.value
        return when {
            Prefs.offlinePaused -> OfflineBlock.Paused
            timedOut -> OfflineBlock.TimeLimit
            !net.online -> OfflineBlock.NoNetwork
            Prefs.offlineWifiOnly && !net.unmetered -> OfflineBlock.Wifi
            diskLow -> OfflineBlock.DiskLow
            System.currentTimeMillis() < pausedUntil -> OfflineBlock.Backoff
            else -> null
        }
    }

    private fun stopWorkers() {
        val running = workers.values.toList()
        workers.clear()
        running.forEach { it.cancel() }
    }

    /** Запускает загрузки, пока идёт меньше [PARALLEL], и обновляет состояние. */
    private fun pump() {
        val current = store
        if (current == null || !current.loaded) {
            publish()
            return
        }
        if (block() != null) stopWorkers()
        val index = current.snapshot()
        val settings = settings()
        var queue = emptyList<Candidate>()
        if (AccountHolder.uid != null) queue = candidates(index, likes, settings, skip, refresh)
        full = false
        if (block() == null) {
            for (next in queue) {
                if (workers.size >= PARALLEL) break
                if (next.id in workers) continue
                val manual = Reason.Manual in next.reasons
                val floor = roomFloor
                val estimate = if (next.id in refresh) 0 else estimateBytes(next.track?.durationMs, quality())
                if ((!manual && floor != null && next.priority <= floor) ||
                    !current.hasRoom(estimate, next.priority, settings.capBytes, playingId())
                ) {
                    if (manual) {
                        dropWanted(next.id, NO_ROOM_TEXT)
                        continue
                    }
                    full = true
                    break
                }
                launch(current, next)
            }
        }
        publish(queue.size)
    }

    private fun quality() = Prefs.offlineQuality ?: Prefs.quality

    private sealed interface Result {
        data object Saved : Result
        data object Skipped : Result
        data object NoRoom : Result
        data object DiskLow : Result
        data object Unauthorized : Result
        data class Failed(val text: String) : Result
        data object Dropped : Result
    }

    private fun launch(current: OfflineStore, next: Candidate) {
        var job: Job? = null
        job = scope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) {
            val result = try {
                withContext(Dispatchers.IO) { download(current, next) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Diagnostics.event("офлайн: трек ${next.id}: сбой, ${e.javaClass.simpleName}")
                Result.Failed(e.javaClass.simpleName)
            }
            if (workers[next.id] === job) workers.remove(next.id)
            if (store === current) finish(next, result)
        }
        workers[next.id] = job
        job.start()
    }

    private suspend fun download(current: OfflineStore, next: Candidate): Result {
        val app = app ?: return Result.Dropped
        if (AccountHolder.uid == null) return Result.Dropped
        val token = app.tokenStore.load() ?: return Result.Unauthorized
        val track = next.track?.takeIf { it.sourceTitle.isNotBlank() }
            ?: app.api.tracks(token, listOf(next.id), placeholders = false).firstOrNull()
            ?: return Result.Skipped
        if (current.dir.usableSpace < MIN_FREE_BYTES) return Result.DiskLow
        val job = when (val plan = planJob(track, token, app.api, app.fckCensor, app.relink)) {
            JobPlan.Skipped -> return Result.Skipped
            is JobPlan.Failed -> return Result.Failed(plan.text)
            JobPlan.Unauthorized -> return Result.Unauthorized
            is JobPlan.Ready -> plan.job
        }
        val part = current.partOf(next.id) ?: return Result.Skipped
        val quality = quality()
        val net = OkHttpDownloadNet(app.api, { app.tokenStore.load() }, quality = { quality })
        try {
            val file = LocalFile(part)
            val sink = Sink(file, file.openWrite(WriteMode.Truncate)) {
                file.delete()
                file
            }
            val fetcher = SoundFetcher(net, log = { Diagnostics.event("офлайн: $it") })
            val fetched = when (val result = fetcher.fetch(next.id, job.source, sink)) {
                is Fetched.Ok -> result
                is Fetched.Stop -> return when (val outcome = result.outcome) {
                    DownloadOutcome.Skipped -> Result.Skipped
                    DownloadOutcome.Unauthorized -> Result.Unauthorized
                    is DownloadOutcome.Failed -> Result.Failed(outcome.text)
                    else -> Result.Failed("не удалось скачать трек")
                }
            }
            val source = when (val s = job.source) {
                is SoundSource.Direct -> DIRECT_SOURCE
                is SoundSource.Track -> yandexSource(s.id)
            }
            val entry = OfflineEntry(
                id = next.id,
                reasons = next.reasons,
                size = part.length(),
                codec = fetched.codec.orEmpty(),
                kbps = fetched.kbps,
                source = source,
                savedAt = System.currentTimeMillis(),
                playedAt = next.playedAt,
                likeRank = next.likeRank,
                loudness = loudnessOf(token, track, job.source),
                track = track,
            )
            return withContext(disk) {
                if (store !== current) return@withContext Result.Dropped
                if (part.parentFile?.usableSpace?.let { it < MIN_FREE_BYTES } == true) return@withContext Result.DiskLow
                // Причины могли измениться, пока качали (нажали «Скачать»).
                val extra = current.snapshot().wanted[next.id]?.reasons.orEmpty()
                val done = current.commit(
                    entry.copy(reasons = entry.reasons + extra),
                    part,
                    settings().capBytes,
                    playingId(),
                )
                if (done) Result.Saved else Result.NoRoom
            }
        } finally {
            // Успех переименовал файл; отмена и сбой не оставляют половину.
            part.delete()
        }
    }

    /** Громкость того, что легло в файл: свой трек — из него, замена — запросом, прямая ссылка — неизвестна. */
    private suspend fun loudnessOf(token: String, track: Track, source: SoundSource): Loudness? {
        val app = app ?: return null
        if (source !is SoundSource.Track) return null
        if (source.id == track.id) return track.loudness
        return try {
            app.api.tracks(token, listOf(source.id), placeholders = false).firstOrNull()?.loudness
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }

    private fun finish(next: Candidate, result: Result) {
        val manual = Reason.Manual in next.reasons
        when (result) {
            Result.Saved -> {
                failuresInRow = 0
                backoffLevel = 0
                failures.remove(next.id)
                refresh.remove(next.id)
            }
            Result.Skipped -> {
                skip.add(next.id)
                refresh.remove(next.id)
                if (manual) dropWanted(next.id, nothingToDownloadText(listOf(next.track?.displayTitle.orEmpty())))
            }
            Result.NoRoom -> {
                skip.add(next.id)
                if (manual) {
                    dropWanted(next.id, NO_ROOM_TEXT)
                } else {
                    val floor = roomFloor
                    if (floor == null || next.priority > floor) roomFloor = next.priority
                }
            }
            Result.DiskLow -> {
                diskLow = true
                if (manual) toast("Не хватает места на устройстве")
            }
            Result.Unauthorized -> {
                stopWorkers()
                AuthEvents.needRelogin()
                publish()
                return
            }
            is Result.Failed -> failed(next.id, result.text)
            Result.Dropped -> skip.add(next.id)
        }
        pump()
    }

    /** Сбой загрузки: трек со второй неудачи откладывается, серия сбоев или 429 — растущая пауза. */
    private fun failed(id: String, text: String) {
        val count = (failures[id] ?: 0) + 1
        failures[id] = count
        if (count >= 2) {
            skip.add(id)
            refresh.remove(id)
        }
        failuresInRow++
        if (failuresInRow < 3 && !text.contains("429")) return
        val pause = BACKOFF_MS.getOrElse(backoffLevel) { BACKOFF_MS.last() }
        backoffLevel++
        failuresInRow = 0
        pausedUntil = System.currentTimeMillis() + pause
        Diagnostics.event("офлайн: пауза после сбоев, ${pause / 1000} с")
        resume?.cancel()
        resume = scope.launch {
            delay(pause)
            pausedUntil = 0
            skip.clear()
            pump()
        }
    }

    /** Ручную просьбу выполнить нельзя: убираем из очереди и говорим почему. */
    private fun dropWanted(id: String, reason: String) {
        skip.add(id)
        toast(reason)
        val current = store ?: return
        scope.launch {
            withContext(disk) {
                current.update { index ->
                    val wanted = index.wanted[id] ?: return@update index
                    val left = wanted.copy(reasons = wanted.reasons - Reason.Manual)
                    index.copy(
                        wanted = if (left.reasons.isEmpty()) index.wanted - id else index.wanted + (id to left),
                    )
                }
            }
        }
    }

    // ------------------------------------------------------------ состояние и служба

    private fun publish(queued: Int = 0) {
        val index = store?.takeIf { it.loaded }?.snapshot()
        OfflineState.ids = index?.entries?.keys.orEmpty().toSet()
        val pending = maxOf(queued, workers.size)
        _status.value = OfflineStatus(
            used = index?.usedBytes ?: 0,
            count = index?.entries?.size ?: 0,
            running = workers.size,
            pending = pending,
            block = if (pending > 0 || Prefs.offlinePaused) block() else null,
            full = full,
        )
        if (workers.isEmpty()) {
            // Служба останавливается сама, увидев, что загрузок нет.
            serviceOn = false
        } else if (!serviceOn) {
            startService()
        }
    }

    private fun startService() {
        val app = app ?: return
        try {
            ContextCompat.startForegroundService(app, Intent(app, OfflineService::class.java))
            serviceOn = true
        } catch (e: Exception) {
            // Из фона система службу не даёт: качаем без неё, пока живёт процесс.
            Diagnostics.event("офлайн: служба не запущена: ${e.javaClass.simpleName}")
        }
    }

    private fun toast(text: String) {
        val app = app ?: return
        Toast.makeText(app as Context, text, Toast.LENGTH_SHORT).show()
    }
}
