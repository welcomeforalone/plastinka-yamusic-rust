package ru.plastinka.datasync

import android.content.Context
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient
import ru.plastinka.data.PlayLog
import ru.plastinka.data.Prefs
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/** Что видит «История» об общем журнале. */
data class HistorySyncUi(
    /** Идёт цикл. */
    val busy: Boolean = false,
    /** Ошибка последнего цикла; после удачного пропадает. */
    val error: SyncError? = null,
    /** Журналы других устройств (из кэша и после циклов). */
    val devices: List<DevicePlays> = emptyList(),
)

/**
 * Общая история прослушиваний через DataSync (`docs/api/history-sync.md`).
 * Живёт в процессе, пока включён переключатель «История с других устройств»:
 * полный цикл — при открытии «Истории» и «потянуть вниз»; выгрузка своего
 * журнала — через минуту после нового прослушивания (один таймер на все) и при
 * уходе приложения в фон, если журнал изменился (не дольше 3 с). Один цикл за
 * раз ([Mutex]). Токен берётся из хранилища в момент цикла и нигде не копится.
 * Ошибки тихие: только строка на экране «История».
 */
object HistorySyncHolder {
    private const val UPLOAD_DELAY_MS = 60_000L
    private const val EXIT_LIMIT_MS = 3_000L

    private var cacheFile: File? = null
    private var tokenProvider: (() -> String?)? = null
    private var client: OkHttpClient? = null

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mutex = Mutex()

    /** Кэш и состояние цикла; трогать только под [mutex]. */
    private var state: HistoryState? = null

    private val _ui = MutableStateFlow(HistorySyncUi())
    val ui: StateFlow<HistorySyncUi> = _ui

    /** Таймер выгрузки уже запущен: новые прослушивания за минуту уходят одной записью. */
    private val timerArmed = AtomicBoolean(false)

    @Volatile
    private var timerJob: Job? = null

    @Volatile
    private var cycleJob: Job? = null

    /** При старте процесса: [http] — общий клиент приложения, [token] — чтение токена из хранилища. */
    fun init(context: Context, http: OkHttpClient, token: () -> String?) {
        cacheFile = File(context.applicationContext.filesDir, HistoryCache.FILE_NAME)
        tokenProvider = token
        // Без переходов по редиректам: заголовок с токеном уходит только на cloud-api.yandex.net.
        client = http.newBuilder().followRedirects(false).followSslRedirects(false).build()
        if (Prefs.historySync) loadCache()
    }

    /** Включили или выключили переключатель. */
    fun onSettingsChanged() {
        if (Prefs.historySync) {
            loadCache()
            requestFull()
        } else {
            wipe()
        }
    }

    /** Кэш чужих журналов с диска: они видны без сети. */
    private fun loadCache() {
        scope.launch {
            mutex.withLock {
                if (!Prefs.historySync) return@withLock
                val st = ensureState()
                _ui.update { it.copy(devices = st.devices()) }
            }
        }
    }

    private fun ensureState(): HistoryState = state ?: HistoryState.load(cacheFile).also { state = it }

    /** Полный цикл: открытие «Истории» и «потянуть вниз». */
    fun requestFull() {
        scope.launch { run(download = true, limitMs = null, wait = true) }
    }

    /** Трек зазвучал и записан в журнал: выгрузка через минуту, один таймер на всех. */
    fun onPlayRecorded() {
        if (!Prefs.historySync) return
        if (!timerArmed.compareAndSet(false, true)) return
        timerJob = scope.launch {
            delay(UPLOAD_DELAY_MS)
            // Прослушивания, которые начнутся во время выгрузки, получат следующий таймер.
            timerArmed.set(false)
            run(download = false, limitMs = null, wait = true)
        }
    }

    /** Приложение уходит в фон: выгрузка, если журнал изменился (не дольше ~3 с). */
    fun onBackground() {
        if (!Prefs.historySync) return
        scope.launch { run(download = false, limitMs = EXIT_LIMIT_MS, wait = false) }
    }

    /** Выход из аккаунта: цикл и таймер отменяются, кэш чужих журналов удаляется. */
    fun onLogout() {
        wipe()
    }

    private fun wipe() {
        timerJob?.cancel()
        timerArmed.set(false)
        cycleJob?.cancel()
        scope.launch {
            mutex.withLock {
                state = null
                try {
                    cacheFile?.delete()
                    cacheFile?.let { File(it.parentFile, it.name + ".tmp").delete() }
                } catch (_: Exception) {
                    // Не удалили: следующий цикл всё равно перезапишет кэш.
                }
                _ui.value = HistorySyncUi()
            }
        }
    }

    private suspend fun run(download: Boolean, limitMs: Long?, wait: Boolean) {
        if (!Prefs.historySync) return
        if (wait) mutex.lock() else if (!mutex.tryLock()) return
        try {
            // Пока ждали очередь, переключатель могли выключить, а токен — стереть.
            if (!Prefs.historySync) return
            val token = tokenProvider?.invoke()?.takeIf { it.isNotEmpty() } ?: return
            cycleJob = currentCoroutineContext()[Job]
            if (limitMs != null) {
                withTimeoutOrNull(limitMs) { cycle(token, download) }
            } else {
                cycle(token, download)
            }
        } finally {
            cycleJob = null
            _ui.update { it.copy(busy = false) }
            mutex.unlock()
        }
    }

    /** Один цикл под [mutex]. Ошибки — только в состоянии, наружу не бросаются (кроме отмены). */
    private suspend fun cycle(token: String, download: Boolean) {
        val device = DeviceSyncHolder.deviceInfo() ?: return
        val http = client ?: return
        val st = withContext(Dispatchers.IO) { ensureState() }
        val plays = ownPlays(PlayLog.plays.value)
        if (download) _ui.update { it.copy(busy = true) }
        val report = HistorySyncEnv(RealDataSync(http, HISTORY_DATABASE_URL), device).sync(token, st, plays, download)
        // Выключили или вышли, пока шёл цикл: ничего не показываем.
        if (!Prefs.historySync) return
        val kind = if (download) "full" else "upload"
        _ui.update {
            // Ошибка выгрузки в фоне без загрузки не должна гасить прежнюю ошибку и наоборот: полный цикл главнее.
            it.copy(
                devices = report.devices,
                error = if (download || report.error != null) report.error else it.error,
            )
        }
        // Диагностика: без токена, номеров треков и названий.
        Log.d(
            "HistorySync",
            "цикл $kind: журнал ${plays.size}, выгружено=${report.uploaded}, выгрузка ${st.cache.uploadedAt}, " +
                "ревизия ${st.cache.revision}, других устройств ${report.devices.size} " +
                "(позиций ${report.devices.sumOf { it.plays.size }}), ошибка ${report.error?.text ?: "нет"}",
        )
    }
}
