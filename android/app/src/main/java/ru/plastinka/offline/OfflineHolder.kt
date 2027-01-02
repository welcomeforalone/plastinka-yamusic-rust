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
import ru.plastinka.data.FckCensor
import ru.plastinka.data.FckSound
import ru.plastinka.data.listedTrack
import ru.plastinka.data.ownTrack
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
import ru.plastinka.playback.LocalLikesHolder
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack
import java.io.File
import java.util.concurrent.Executors

/**
 * Офлайн-копии и очередь их загрузки, один на приложение. Решения о загрузке принимает [OfflineQueue]; она и задачи трогаются только с
 * главного потока; диск — в своём потоке по порядку, сеть — на `Dispatchers.IO`.
 *
 * Правило 2: копии открыты только аккаунту с подтверждённым Плюсом или с годной записью о
 * проверке ([AccountHolder.offlineUid]); качаем только с подтверждённым Плюсом
 * ([AccountHolder.uid]). Токен читается только для запросов к API, в журнал идут номера треков.
 */
object OfflineHolder {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val disk = Executors.newSingleThreadExecutor { r -> Thread(r, "offline-disk").apply { isDaemon = true } }
        .asCoroutineDispatcher()
    private var app: PlastinkaApp? = null
    private var root: File? = null

    @Volatile
    private var store: OfflineStore? = null

    private val _status = MutableStateFlow(OfflineStatus())
    val status: StateFlow<OfflineStatus> = _status

    private var accountUid: Long? = null

    /** «Мне нравится» сервиса, новые первыми (без местных лайков, см. [mergedLikes]); `null` — неизвестно. */
    private var likes: List<Track>? = null

    /** Список получен от сервиса в этом сеансе: изменения сердец правят его. */
    private var likesConfirmed = false

    private val queue = OfflineQueue()
    private val workers = HashMap<String, Job>()
    private var resume: Job? = null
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
        // Пришёл список FckCensor или прочитались сердца: местные лайки стали известны.
        scope.launch { FckCensor.revision.collect { onLikeSourcesChanged() } }
        scope.launch { LocalLikesHolder.likes.collect { onLikeSourcesChanged() } }
    }

    /** Свои сердца или список FckCensor изменились: пересчитать очередь и снимок «Мне нравится». */
    fun onLikeSourcesChanged() {
        val current = store ?: return
        if (likes == null || !likesConfirmed) return
        queue.roomChanged()
        val merged = mergedLikes() ?: return
        scope.launch {
            withContext(disk) { if (store === current) current.writeLikes(merged) }
            reconcileNow()
        }
    }

    /**
     * «Мне нравится» сервиса с местными лайками на их местах. Трек из списка, который собрать не из
     * чего (плагин выключен, списка нет), пропускаем: качать и показывать нечего.
     */
    private fun mergedLikes(): List<Track>? {
        val service = likes ?: return null
        val uid = accountUid ?: return service
        val local = LocalLikesHolder.likes.value ?: return service
        val list = app?.fckCensor?.currentList() ?: return service
        return local.insert(uid, service, { it.id }, list::listedTrack)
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
        accountUid = uid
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
        accountUid = null
        OfflineState.passMode = false
        likes = null
        likesConfirmed = false
        stopWorkers()
        OfflineState.ids = emptySet()
        OfflineState.playedOnly = emptySet()
        OfflineState.tracks = emptyList()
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
        queue.roomChanged()
        val merged = mergedLikes() ?: tracks
        scope.launch {
            withContext(disk) { if (store === current) current.writeLikes(merged) }
            reconcileNow()
        }
    }

    /** Сердце поставили или сняли: список и снимок меняются сразу. */
    private fun onLikesChanged(ids: Set<String>) {
        val old = likes ?: return
        val current = store ?: return
        if (!likesConfirmed) return
        val known = old.mapTo(HashSet()) { it.id }
        // Местные лайки в список сервиса не входят.
        val added = ids.filter { it !in known && !ownTrack(it) }.map { id ->
            QueueHolder.state.value.tracks.firstOrNull { it.id == id } ?: placeholder(id)
        }
        val next = added + old.filter { it.id in ids || ownTrack(it.id) }
        if (next.size == old.size && added.isEmpty()) return
        likes = next
        queue.roomChanged()
        val merged = mergedLikes() ?: next
        scope.launch {
            withContext(disk) { if (store === current) current.writeLikes(merged.filter { it.sourceTitle.isNotEmpty() }) }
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

    /** Копии без сведений о треке (восстановленный индекс): дозагружаем, когда есть сеть. */
    fun fillMetadata() {
        val app = app ?: return
        val current = store?.takeIf { it.loaded } ?: return
        if (AccountHolder.uid == null || !NetworkMonitor.state.value.online) return
        val missing = current.snapshot().entries.values.filter { it.track == null }.map { it.id }
        if (missing.isEmpty()) return
        scope.launch {
            val found = try {
                withContext(Dispatchers.IO) {
                    // Названия треков только из списка берутся из него: Яндекс их не знает.
                    val list = app.fckCensor.currentList()
                    val own = missing.filter(::ownTrack).mapNotNull { list?.listedTrack(it) }
                    val token = app.tokenStore.load() ?: return@withContext own
                    own + app.api.tracks(token, missing.filterNot(::ownTrack), placeholders = false)
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Diagnostics.event("офлайн: сведения о треках не получены: ${e.javaClass.simpleName}")
                return@launch
            }
            if (store !== current || found.isEmpty()) return@launch
            edit { index ->
                val filled = found.mapNotNull { track -> index.entries[track.id]?.let { track.id to it.copy(track = track) } }
                index.copy(entries = index.entries + filled)
            }
        }
    }

    /** Играющий трек буферизуется: новые загрузки ждут (плеер, главный поток). */
    fun onBuffering(buffering: Boolean) {
        if (queue.buffering == buffering) return
        queue.buffering = buffering
        pump()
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
                        if (queue.refreshCopy(id)) pump()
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
            queue.retry(track.id)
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
            queue.retry(track.id)
            resetHolds()
            if (stored) {
                toast("Останется в скачанном")
            } else {
                toast(
                    when (queue.block(conditions())) {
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
        queue.remove(id)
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
        queue.removeAll()
        edit { OfflineIndex() }
    }

    /** Настройки офлайна сменились. */
    fun onSettingsChanged() {
        resume?.cancel()
        queue.settingsChanged()
        scope.launch { reconcileNow() }
    }

    fun setPaused(paused: Boolean) {
        Prefs.changeOfflinePaused(paused)
        resetHolds()
        pump()
    }

    /** Приложение снова на экране: лимит времени фоновой службы начался заново. */
    fun onForeground() {
        if (!queue.timedOut) return
        queue.timedOut = false
        pump()
    }

    /** Лимит времени службы `dataSync` (Android 15) вышел. */
    fun onTimeLimit() {
        queue.timedOut = true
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
        val service = likes?.takeIf { likesConfirmed }?.map { it.id }
        val uid = accountUid
        val local = LocalLikesHolder.likes.value
        val settings = settings()
        val playing = playingId()
        withContext(disk) {
            current.update { index ->
                val ids = service?.let { if (uid == null) it else likeIdsWithLocal(it, uid, local, index) }
                val next = reconcile(index, ids, settings, playing).index
                val over = planEviction(next.entries.values, settings.capBytes, 0, null, playing).remove
                next.copy(entries = next.entries - over.toSet())
            }
        }
        pump()
    }

    private fun resetHolds() {
        resume?.cancel()
        queue.resetHolds()
    }

    private fun conditions(): Conditions {
        val net = NetworkMonitor.state.value
        return Conditions(Prefs.offlinePaused, Prefs.offlineWifiOnly, net.online, net.unmetered)
    }

    private fun stopWorkers() {
        val running = workers.values.toList()
        workers.clear()
        queue.cancelAll()
        running.forEach { it.cancel() }
    }

    /** Исполняет решение очереди и обновляет состояние. */
    private fun pump() {
        val current = store
        if (current == null || !current.loaded) {
            publish()
            return
        }
        val input = QueueInput(
            index = current.snapshot(),
            likes = mergedLikes(),
            settings = settings(),
            quality = quality(),
            signedIn = AccountHolder.uid != null,
            playingId = playingId(),
        )
        val plan = queue.plan(input, conditions())
        if (plan.cancelAll) {
            val running = workers.values.toList()
            workers.clear()
            running.forEach { it.cancel() }
        }
        plan.noRoom.forEach { dropWanted(it.id, NO_ROOM_TEXT) }
        plan.start.forEach { launch(current, it) }
        publish(plan.queued)
    }

    private fun quality() = Prefs.offlineQuality ?: Prefs.quality

    private fun launch(current: OfflineStore, next: Candidate) {
        var job: Job? = null
        job = scope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) {
            val result = try {
                withContext(Dispatchers.IO) { download(current, next) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Diagnostics.event("офлайн: трек ${next.id}: сбой, ${e.javaClass.simpleName}")
                DownloadResult.Failed(e.javaClass.simpleName)
            }
            if (workers[next.id] === job) workers.remove(next.id)
            if (store === current) finish(next, result)
        }
        workers[next.id] = job
        job.start()
    }

    private suspend fun download(current: OfflineStore, next: Candidate): DownloadResult {
        val app = app ?: return DownloadResult.Dropped
        if (AccountHolder.uid == null) return DownloadResult.Dropped
        val token = app.tokenStore.load() ?: return DownloadResult.Unauthorized
        // Трек только из списка: без плагина звука у него нет.
        if (ownTrack(next.id) && !FckCensor.enabled) return DownloadResult.Skipped
        val track = next.track?.takeIf { it.sourceTitle.isNotBlank() }
            ?: if (ownTrack(next.id)) {
                app.fckCensor.listOrNull()?.listedTrack(next.id) ?: return DownloadResult.Failed("список FckCensor не загружен")
            } else {
                app.api.tracks(token, listOf(next.id), placeholders = false).firstOrNull() ?: return DownloadResult.Skipped
            }
        if (current.dir.usableSpace < MIN_FREE_BYTES) return DownloadResult.DiskLow
        val job = when (val plan = planJob(track, token, app.api, app.fckCensor, app.relink)) {
            JobPlan.Skipped -> return DownloadResult.Skipped
            is JobPlan.Failed -> return DownloadResult.Failed(plan.text)
            JobPlan.Unauthorized -> return DownloadResult.Unauthorized
            is JobPlan.Ready -> plan.job
        }
        val part = current.partOf(next.id) ?: return DownloadResult.Skipped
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
                    DownloadOutcome.Skipped -> DownloadResult.Skipped
                    DownloadOutcome.Unauthorized -> DownloadResult.Unauthorized
                    is DownloadOutcome.Failed -> DownloadResult.Failed(outcome.text)
                    else -> DownloadResult.Failed("не удалось скачать трек")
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
                if (store !== current) return@withContext DownloadResult.Dropped
                if (part.parentFile?.usableSpace?.let { it < MIN_FREE_BYTES } == true) return@withContext DownloadResult.DiskLow
                // Причины могли измениться, пока качали (нажали «Скачать»).
                val extra = current.snapshot().wanted[next.id]?.reasons.orEmpty()
                val done = current.commit(
                    entry.copy(reasons = entry.reasons + extra),
                    part,
                    settings().capBytes,
                    playingId(),
                )
                if (done) DownloadResult.Saved else DownloadResult.NoRoom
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

    private fun finish(next: Candidate, result: DownloadResult) {
        val effect = queue.finish(next, result)
        effect.drop?.let {
            // Звука нет — свой текст; нет места — из очереди.
            dropWanted(it.id, effect.toast ?: nothingToDownloadText(listOf(it.track?.displayTitle.orEmpty())))
        } ?: effect.toast?.let(::toast)
        if (effect.unauthorized) {
            stopWorkers()
            AuthEvents.needRelogin()
            publish()
            return
        }
        effect.pauseMs?.let { pause ->
            Diagnostics.event("офлайн: пауза после сбоев, ${pause / 1000} с")
            resume?.cancel()
            resume = scope.launch {
                delay(pause)
                queue.resume()
                pump()
            }
        }
        pump()
    }

    /** Ручную просьбу выполнить нельзя: убираем из очереди и говорим почему. */
    private fun dropWanted(id: String, reason: String) {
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
        OfflineState.playedOnly = index?.let(::playedOnly).orEmpty()
        val tracks = index?.let(::downloadedTracks).orEmpty()
        OfflineState.tracks = tracks
        val pending = maxOf(queued, workers.size)
        _status.value = OfflineStatus(
            used = index?.usedBytes ?: 0,
            count = index?.entries?.size ?: 0,
            running = workers.size,
            pending = pending,
            block = if (pending > 0 || Prefs.offlinePaused) queue.block(conditions()) else null,
            full = queue.full,
            yielding = queue.buffering,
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
