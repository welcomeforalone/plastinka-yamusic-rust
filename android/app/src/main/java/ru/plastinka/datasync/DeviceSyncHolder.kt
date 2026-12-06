package ru.plastinka.datasync

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient
import ru.plastinka.data.Prefs
import ru.plastinka.playback.ListenTimeHolder
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/** Что видит интерфейс (и расписание) о синхронизации устройств. */
data class DeviceSyncUi(
    /** Идёт цикл. */
    val busy: Boolean = false,
    /** Последняя ошибка цикла; после удачного цикла пропадает. */
    val error: SyncError? = null,
    /** Unix-время последней удавшейся синхронизации. */
    val syncedAt: Long? = null,
    /** Остальные устройства (из кэша и после циклов), по именам. */
    val others: List<DeviceStats> = emptyList(),
    /** Монотонное время (мс) последнего удачного цикла. */
    val lastOkMs: Long? = null,
    /** Не раньше этого момента автоматически не пробуем (ответ «позже»). */
    val retryUntilMs: Long? = null,
    /** Яндекс не дал доступ: до следующего запуска таймер молчит, кнопка пробует снова. */
    val denied: Boolean = false,
    /** Какая версия своих данных ушла в базу; `null` — ничего не уходило. */
    val syncedRev: Long? = null,
)

/**
 * Синхронизация статистики между устройствами через Yandex DataSync, тем же
 * токеном Музыки (`docs/api/datasync.md`). Живёт в процессе: расписание — в
 * корутинах process-scope, пока плагин YandexMusicTime и переключатель
 * включены и доступ не отклонён: после загрузки статистики при запуске, раз в
 * 15 минут при изменениях или после неудачи, при открытии «Статистики» (если
 * прошло больше 5 минут), по кнопке и при уходе приложения в фон (не дольше
 * 3 с). Один цикл за раз ([Mutex]). Токен берётся из хранилища в момент
 * цикла и нигде не копится. Объединённые данные только показываются; в файл и
 * копии идут одни свои, кроме восстановления своих дней из базы. Все ошибки
 * тихие: только строка в настройках.
 */
object DeviceSyncHolder {
    private const val EXIT_LIMIT_MS = 3_000L

    private var cacheFile: File? = null
    private var tokenProvider: (() -> String?)? = null
    private var appContext: Context? = null
    private var client: OkHttpClient? = null

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mutex = Mutex()

    /** Кэш и состояние цикла; трогать только под [mutex]. */
    private var state: SyncState? = null

    private val _ui = MutableStateFlow(DeviceSyncUi())
    val ui: StateFlow<DeviceSyncUi> = _ui

    /** Статистику сбросили, а кэш ещё не получил флаг: восстановление из базы в этот момент недопустимо. */
    private val resetFlag = AtomicBoolean(false)

    @Volatile
    private var timerJob: Job? = null

    @Volatile
    private var cycleJob: Job? = null

    private fun nowMs(): Long = SystemClock.elapsedRealtime()

    /** При старте процесса: [http] — общий клиент приложения, [token] — чтение токена из хранилища. */
    fun init(context: Context, http: OkHttpClient, token: () -> String?) {
        appContext = context.applicationContext
        cacheFile = File(context.applicationContext.filesDir, Cache.FILE_NAME)
        tokenProvider = token
        // Без переходов по редиректам: заголовок с токеном уходит только на cloud-api.yandex.net.
        client = http.newBuilder().followRedirects(false).followSslRedirects(false).build()
        onSettingsChanged()
    }

    private fun enabledNow(): Boolean = Prefs.listenTime && Prefs.listenSync

    /** Включили или выключили плагин или переключатель. */
    fun onSettingsChanged() {
        if (enabledNow()) {
            loadCache()
            refreshTimer()
            request(SyncReason.Start)
        } else {
            timerJob?.cancel()
        }
    }

    /** Статистика с диска прочитана (запуск, включение плагина): первый цикл. */
    fun onStatsLoaded() {
        if (enabledNow()) request(SyncReason.Start)
    }

    /** Кэш других устройств с диска: они видны без сети. */
    private fun loadCache() {
        scope.launch {
            mutex.withLock {
                val st = ensureState()
                publish(st)
            }
        }
    }

    private fun ensureState(): SyncState = state ?: SyncState.load(cacheFile).also { state = it }

    private fun publish(st: SyncState) {
        _ui.update { it.copy(others = st.devices(), syncedAt = st.syncedAt) }
    }

    private fun facts(): SyncFacts {
        val ui = _ui.value
        val now = nowMs()
        return SyncFacts(
            enabled = enabledNow() && ListenTimeHolder.state.value.loaded,
            busy = ui.busy || mutex.isLocked,
            changed = ui.syncedRev != ListenTimeHolder.rev || ui.error != null,
            sinceOkMs = ui.lastOkMs?.let { now - it },
            waiting = ui.retryUntilMs?.let { now < it } ?: false,
            denied = ui.denied,
        )
    }

    /** Просит цикл; расписание решает, нужен ли он. */
    fun request(reason: SyncReason) {
        scope.launch { runRequest(reason, null) }
    }

    /** Приложение уходит в фон: выгрузка, если есть изменения (не дольше ~3 с). */
    fun onBackground() {
        scope.launch {
            if (exitNeeded(facts())) runRequest(null, EXIT_LIMIT_MS)
        }
    }

    private suspend fun runRequest(reason: SyncReason?, limitMs: Long?) {
        // Не вошли в аккаунт — нечего синхронизировать.
        val token = tokenProvider?.invoke()?.takeIf { it.isNotEmpty() } ?: return
        if (reason != null && !shouldSync(reason, facts())) return
        if (!mutex.tryLock()) return
        try {
            cycleJob = kotlinx.coroutines.currentCoroutineContext()[Job]
            if (limitMs != null) {
                withTimeoutOrNull(limitMs) { cycle(token) }
            } else {
                cycle(token)
            }
        } finally {
            cycleJob = null
            _ui.update { it.copy(busy = false) }
            mutex.unlock()
            refreshTimer()
        }
    }

    internal fun deviceInfo(): DeviceInfo? {
        val id = Prefs.syncDeviceId
        if (!isDeviceId(id)) return null
        val name = cleanText(Prefs.syncDeviceName)?.let { takeChars(it, MAX_NAME_CHARS) } ?: FALLBACK_NAME
        return DeviceInfo(id, name, "android")
    }

    /** Один цикл под [mutex]. Ошибки — только в состоянии, наружу не бросаются (кроме отмены). */
    private suspend fun cycle(token: String) {
        val device = deviceInfo() ?: return
        val http = client ?: return
        _ui.update { it.copy(busy = true) }
        val st = ensureState()
        if (resetFlag.getAndSet(false)) {
            st.markReset()
            st.persist()
        }
        val rev = ListenTimeHolder.rev
        val local = ListenTimeHolder.localStats()
        val report = DataSyncEnv(RealDataSync(http), device).sync(token, st, local)
        var restoredNow = false
        // Свои дни из базы поднимают локальную статистику, но не после явного сброса:
        // его удаление ещё впереди.
        val restored = report.restored
        if (restored != null && !resetFlag.get() && ListenTimeHolder.applyRestored(restored)) {
            restoredNow = true
        }
        val now = nowMs()
        val error = report.error
        _ui.update {
            val next = it.copy(others = report.devices, syncedAt = report.syncedAt, error = error)
            if (error == null) {
                next.copy(lastOkMs = now, syncedRev = rev, retryUntilMs = null, denied = false)
            } else {
                next.copy(retryUntilMs = error.retryAfterMs?.let { wait -> now + wait }, denied = error.isDenied)
            }
        }
        if (restoredNow) toast("Статистика дополнена данными из синхронизации")
    }

    /** Таймер раз в 15 минут: пока плагин и переключатель включены и доступ не отклонён. */
    @Synchronized
    private fun refreshTimer() {
        val want = enabledNow() && !_ui.value.denied
        if (!want) {
            timerJob?.cancel()
            return
        }
        if (timerJob?.isActive == true) return
        timerJob = scope.launch {
            while (isActive && enabledNow() && !_ui.value.denied) {
                delay(SYNC_EVERY_MS)
                runRequest(SyncReason.Timer, null)
            }
        }
    }

    /**
     * Статистику сбросили явно: свои дни в базе нужно удалить, а не восстановить.
     * Флаг ложится в кэш и тогда, когда синхронизация ещё не готовилась.
     */
    fun noteReset() {
        resetFlag.set(true)
        scope.launch {
            mutex.withLock {
                val st = ensureState()
                if (resetFlag.getAndSet(false)) {
                    st.markReset()
                    st.persist()
                }
            }
        }
    }

    /** Выход из аккаунта: идущий цикл отменяется, чужой кэш забывается. */
    fun onLogout() {
        timerJob?.cancel()
        cycleJob?.cancel()
        scope.launch {
            mutex.withLock {
                state = null
                try {
                    cacheFile?.delete()
                } catch (_: Exception) {
                    // Не удалили: следующий вход всё равно перезапишет кэш.
                }
                _ui.value = DeviceSyncUi()
            }
        }
    }

    private fun toast(text: String) {
        val context = appContext ?: return
        Handler(Looper.getMainLooper()).post { Toast.makeText(context, text, Toast.LENGTH_SHORT).show() }
    }
}
