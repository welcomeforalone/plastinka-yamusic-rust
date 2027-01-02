package ru.plastinka.download.platform

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.widget.Toast
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.Prefs
import ru.plastinka.data.Track
import ru.plastinka.download.DownloadDedup
import ru.plastinka.download.DownloadDone
import ru.plastinka.download.DownloadEnv
import ru.plastinka.download.DownloadName
import ru.plastinka.download.DownloadOutcome
import ru.plastinka.download.DownloadQueue
import ru.plastinka.download.DownloadRunner
import ru.plastinka.download.DownloadGate
import ru.plastinka.download.DownloadTexts
import ru.plastinka.download.FolderException
import ru.plastinka.download.GateAction
import ru.plastinka.download.cleanupLeftovers
import ru.plastinka.download.finalText
import ru.plastinka.download.nothingToDownloadText
import ru.plastinka.download.sentence
import ru.plastinka.playback.AccountHolder
import ru.plastinka.playback.AuthEvents

/** Что видит интерфейс: идёт ли скачивание, сколько сделано, нужен ли системный диалог. */
data class DownloadUi(
    val active: Boolean = false,
    val done: Int = 0,
    val total: Int = 0,
    /** «Сохраняется N из M…». */
    val progress: String = "",
    /** Показать выбор папки (один раз на запрос; хост сообщает результат в [DownloadHolder.onPicked]). */
    val askFolder: Boolean = false,
    /** Попросить разрешение на уведомления (один раз за всё время). */
    val askNotifications: Boolean = false,
)

/**
 * Держатель очереди скачивания, один на приложение (по образцу `UpdateHolder`). Живёт вне экрана:
 * очередь, ждущие треки и выбор папки не зависят от поворота и ухода с экрана. Работа идёт здесь, а
 * [DownloadService] только держит процесс и показывает уведомление. Всё состояние трогается только
 * с главного потока; сеть и папка — на `Dispatchers.IO` внутри исполнителя.
 *
 * Правило 2: без подтверждённого Плюса (`AccountHolder.uid`) ничего не качаем, а перед каждым треком
 * проверка повторяется: пропал Плюс или вышли из аккаунта — очередь отменяется. Токен читается только
 * для запросов к API ([OkHttpDownloadNet]); в журнал идут номера треков и вид ошибки.
 *
 * В очередь идут треки, а не готовые задания: источник звука ([planJob]: поиск explicit-версии и
 * копии) решается, когда трек получил слот, иначе «Скачать всё» на тысяче треков долго не начиналось бы.
 */
object DownloadHolder {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var app: PlastinkaApp? = null

    private val queue = DownloadQueue<Track>()
    private val gate = DownloadGate<Track>()
    private val dedup = DownloadDedup()
    private val workers = HashMap<String, Job>()
    private val skippedTitles = ArrayList<String>()
    private var unauthorized = false
    private var warning: String? = null
    private var serviceOn = false

    /** Последний запуск очереди (уборка остатков, затем треки): следующий ждёт его. */
    private var cleanupJob: Job? = null

    private val _state = MutableStateFlow(DownloadUi())
    val state: StateFlow<DownloadUi> = _state

    fun init(app: PlastinkaApp) {
        this.app = app
    }

    // ------------------------------------------------------------ запросы

    /** «Сохранить файлом» из меню трека и «Сохранить всё файлами». Без Плюса — тост и ничего больше. */
    fun request(tracks: List<Track>) {
        val app = app ?: return
        if (AccountHolder.uid == null) {
            toast("Сохранение файлами доступно только с Плюсом")
            return
        }
        if (tracks.isEmpty()) return
        scope.launch {
            // Свой файл FckCensor не копируем: такие треки пропускаются сразу, без сети.
            val fck = app.fckCensor
            val ready = withContext(Dispatchers.IO) { tracks.filterNot { fck.hasFileReplacement(it.id) } }
            if (ready.isEmpty()) {
                toast(nothingToDownloadText(tracks.map { it.displayTitle }))
                return@launch
            }
            gate.add(ready, tracks.size - ready.size)
            act(gate.afterRequest(Prefs.downloadTree != null))
        }
    }

    /** «Изменить…» в настройках: открыть выбор папки. */
    fun requestPick() {
        scope.launch { act(gate.requestPick()) }
    }

    /** Результат выбора папки: [uri] `null` — отмена (ждущие выброшены). */
    fun onPicked(uri: Uri?) {
        val app = app ?: return
        _state.update { it.copy(askFolder = false) }
        if (uri == null) {
            act(gate.onPicked(false))
            return
        }
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        try {
            app.contentResolver.takePersistableUriPermission(uri, flags)
        } catch (e: Exception) {
            Diagnostics.event("скачивание: доступ к папке не получен: ${e.javaClass.simpleName}")
            toast("Не удалось получить доступ к папке")
            act(gate.onPicked(false))
            return
        }
        val old = Prefs.downloadTree
        if (old != null && old != uri.toString()) {
            try {
                app.contentResolver.releasePersistableUriPermission(Uri.parse(old), flags)
            } catch (_: Exception) {
                // Старое разрешение уже снято системой.
            }
        }
        Prefs.changeDownloadTree(uri.toString())
        act(gate.onPicked(true))
    }

    /** Диалог выбора папки не открылся (нет приложения выбора): ждущие выброшены. */
    fun pickUnavailable() {
        toast("Не удалось открыть выбор папки")
        onPicked(null)
    }

    /** Хост показал системный запрос разрешения на уведомления. */
    fun notificationsAsked() {
        _state.update { it.copy(askNotifications = false) }
    }

    private fun act(action: GateAction) {
        when (action) {
            GateAction.None -> Unit
            GateAction.AskFolder -> _state.update { it.copy(askFolder = true) }
            GateAction.CheckFolder -> checkFolder()
            GateAction.Begin -> begin()
        }
    }

    /** Проверка выбранной папки вне главного потока; плохая — тост и тот же выбор. */
    private fun checkFolder() {
        val app = app ?: return
        val tree = Prefs.downloadTree
        scope.launch {
            val problem = withContext(Dispatchers.IO) {
                try {
                    if (tree == null) throw FolderException(ru.plastinka.download.FolderProblem.Inaccessible, DownloadTexts.FOLDER_GONE)
                    SafFolder(app.contentResolver, Uri.parse(tree)).check()
                    null
                } catch (e: FolderException) {
                    e.message ?: DownloadTexts.FOLDER_GONE
                } catch (e: Exception) {
                    DownloadTexts.FOLDER_GONE
                }
            }
            if (problem != null) toast("Папка для файлов недоступна: $problem. Выберите другую")
            act(gate.onChecked(problem == null))
        }
    }

    // ------------------------------------------------------------ очередь

    /** Ждущие треки идут в очередь; начало пачки (очередь была пуста) — служба, уборка остатков и один тост. */
    private fun begin() {
        val (tracks, skipped) = gate.take()
        val fresh = queue.isIdle() && queue.counts().second == 0
        repeat(skipped) { queue.skip() }
        for (track in tracks) {
            val stem = DownloadName.fileStem(track.artistNames, track.displayTitle)
            // Повтор по номеру или по имени: второй считаем «уже скачан».
            if (dedup.accept(track.id, stem)) queue.push(track) else queue.skip()
        }
        publish()
        if (fresh) {
            startService()
            askNotificationsOnce()
            toast(queue.progressText())
        }
        // Уборка остатков и запуск треков идут друг за другом: иначе уборка снесла бы
        // `.plastinka.part` трека, который успел стартовать из второго быстрого запроса.
        val previous = cleanupJob
        cleanupJob = scope.launch {
            previous?.join()
            if (fresh) cleanup()
            pump()
        }
    }

    /** Остатки убитого процесса: наши `*.plastinka.part` в папке (чужие не трогаем). */
    private suspend fun cleanup() {
        val app = app ?: return
        val tree = Prefs.downloadTree ?: return
        withContext(Dispatchers.IO) {
            try {
                cleanupLeftovers(SafFolder(app.contentResolver, Uri.parse(tree)))
            } catch (_: Exception) {
                // Не вышло убрать: следующая пачка попробует снова.
            }
        }
    }

    /** Запускает ожидающие треки, пока идёт меньше двух; очередь опустела — итог. */
    private fun pump() {
        for (track in queue.startReady()) launchWorker(track)
        publish()
        if (queue.isIdle()) end()
    }

    private fun launchWorker(track: Track) {
        workers[track.id] = scope.launch {
            val result = try {
                process(track)
            } catch (_: CancellationException) {
                TrackResult(DownloadDone.Cancelled)
            } catch (e: Exception) {
                Diagnostics.event("скачивание: трек ${track.id}: сбой, ${e.javaClass.simpleName}")
                TrackResult(DownloadDone.Failed, error = DownloadTexts.INTERNAL)
            }
            finishTrack(track, result)
        }
    }

    private class TrackResult(
        val done: DownloadDone,
        val error: String? = null,
        val unauthorized: Boolean = false,
        val skippedTitle: String? = null,
        val warning: String? = null,
    )

    private suspend fun process(track: Track): TrackResult {
        val app = app ?: return TrackResult(DownloadDone.Failed, error = DownloadTexts.INTERNAL)
        // Перед каждым треком: Плюс мог пропасть (выход, потеря подписки).
        if (AccountHolder.uid == null) {
            cancel()
            return TrackResult(DownloadDone.Cancelled)
        }
        val token = withContext(Dispatchers.IO) { app.tokenStore.load() }
        val job = when (val plan = planJob(track, token, app.api, app.fckCensor, app.relink)) {
            JobPlan.Skipped -> return TrackResult(DownloadDone.Skipped, skippedTitle = track.displayTitle)
            is JobPlan.Failed -> return TrackResult(DownloadDone.Failed, error = plan.text)
            JobPlan.Unauthorized -> return TrackResult(DownloadDone.Failed, unauthorized = true)
            is JobPlan.Ready -> plan.job
        }
        val tree = Prefs.downloadTree ?: return TrackResult(DownloadDone.Failed, error = DownloadTexts.FOLDER_GONE)
        val env = DownloadEnv(
            folder = SafFolder(app.contentResolver, Uri.parse(tree)),
            net = OkHttpDownloadNet(app.api, { app.tokenStore.load() }, quality = { Prefs.quality }),
            log = { Diagnostics.event("скачивание: $it") },
        )
        return when (val outcome = DownloadRunner.run(job, env)) {
            is DownloadOutcome.Saved -> TrackResult(DownloadDone.Saved, warning = outcome.warning)
            DownloadOutcome.Existed -> TrackResult(DownloadDone.Existed)
            // Трек без звука пропускаем, а не считаем ошибкой (как на ПК).
            DownloadOutcome.Skipped -> TrackResult(DownloadDone.Skipped, skippedTitle = track.displayTitle)
            is DownloadOutcome.Failed -> TrackResult(DownloadDone.Failed, error = outcome.text)
            DownloadOutcome.Unauthorized -> TrackResult(DownloadDone.Failed, unauthorized = true)
        }
    }

    private fun finishTrack(track: Track, result: TrackResult) {
        workers.remove(track.id)
        queue.finish(result.done, result.error)
        result.skippedTitle?.let { skippedTitles.add(it) }
        if (warning == null) warning = result.warning
        if (result.unauthorized) {
            // Токен не принят: остальное не качаем, итогового тоста нет (как на ПК).
            queue.clearWaiting()
            unauthorized = true
            AuthEvents.needRelogin()
        }
        pump()
    }

    /** Очередь опустела: один итоговый тост, сброс счётчиков, служба останавливается. */
    private fun end() {
        if (!unauthorized && queue.counts().second > 0) {
            val single = if (queue.counts().second == 1 && skippedTitles.size == 1) skippedTitles.first() else null
            val text = listOfNotNull(finalText(queue.summary(), single), warning?.let(::sentence)).joinToString(" ")
            toast(text, long = true)
        }
        queue.resetIfIdle()
        dedup.clear()
        skippedTitles.clear()
        unauthorized = false
        warning = null
        stopService()
        publish()
    }

    /** «Отменить» (уведомление, настройки, выход из аккаунта): ждущие выброшены, идущие отменены, их файлы убирает исполнитель. */
    fun cancel() {
        scope.launch {
            val hadPending = gate.hasPending
            gate.clearPending()
            if (queue.isIdle() && queue.counts().second == 0) {
                if (hadPending) publish()
                return@launch
            }
            queue.cancel()
            val running = workers.values.toList()
            if (running.isEmpty()) end() else running.forEach { it.cancel() }
            publish()
        }
    }

    /** Аккаунт очищен (выход, потеря Плюса): скачивание отменяется. */
    fun onAccountCleared() = cancel()

    private fun publish() {
        val (done, total) = queue.counts()
        val active = !queue.isIdle()
        _state.update { it.copy(active = active, done = done, total = total, progress = if (active) queue.progressText() else "") }
    }

    // ------------------------------------------------------------ служба и уведомления

    private fun startService() {
        val app = app ?: return
        try {
            ContextCompat.startForegroundService(app, Intent(app, DownloadService::class.java))
            serviceOn = true
        } catch (e: Exception) {
            // Система не дала стартовать службу: качаем без неё.
            Diagnostics.event("скачивание: служба не запущена: ${e.javaClass.simpleName}")
        }
    }

    /**
     * Служба останавливается сама, когда видит, что скачивание кончилось: она всегда сначала
     * вызывает `startForeground`. Остановка отсюда сразу после быстрой пачки (все треки «уже
     * скачаны») могла бы прийти раньше `startForeground`, а за это система роняет приложение.
     */
    private fun stopService() {
        serviceOn = false
    }

    /** Android 13+: один раз при первом скачивании просим уведомления; отказ скачивание не останавливает. */
    private fun askNotificationsOnce() {
        val app = app ?: return
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || Prefs.downloadNotifAsked) return
        if (ContextCompat.checkSelfPermission(app, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return
        Prefs.markDownloadNotifAsked()
        _state.update { it.copy(askNotifications = true) }
    }

    private fun toast(text: String, long: Boolean = false) {
        val app = app ?: return
        Toast.makeText(app as Context, text, if (long) Toast.LENGTH_LONG else Toast.LENGTH_SHORT).show()
    }
}
