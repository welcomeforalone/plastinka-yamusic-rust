package ru.plastinka.offline

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.AccountInfo
import ru.plastinka.data.Prefs
import ru.plastinka.data.YandexApi
import ru.plastinka.playback.AccountHolder
import ru.plastinka.playback.AuthEvents
import ru.plastinka.playback.PlaybackService
import ru.plastinka.playback.ResumeGate
import java.util.concurrent.Executors

/**
 * Запись о последней проверке Плюса и повторная проверка, когда вернулась сеть. Запись лежит в
 * том же зашифрованном хранилище, что и токен ([ru.plastinka.data.TokenStore]).
 */
object OfflineGate {
    private const val KEY = "offline_pass"
    private const val RETRY_MS = 30_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var app: PlastinkaApp? = null

    /** Записи и стирания идут по порядку и не на главном потоке. */
    private val writer = Executors.newSingleThreadExecutor { r -> Thread(r, "offline-pass").apply { isDaemon = true } }

    private val _rechecked = MutableSharedFlow<Unit>(extraBufferCapacity = 1)

    /** Сеть вернулась и Плюс проверен (есть или нет): экрану пора обновить аккаунт и списки. */
    val rechecked: SharedFlow<Unit> = _rechecked

    fun init(app: PlastinkaApp) {
        this.app = app
        scope.launch {
            combine(NetworkMonitor.state, OfflineState.passFlow, ::Pair).collectLatest { (net, pass) ->
                // Пока идёт режим без сети, а сеть есть, пробуем проверить Плюс.
                while (pass && net.online && AccountHolder.offlineUid != null) {
                    if (recheck()) break
                    delay(RETRY_MS)
                }
            }
        }
        // Токен не принят (в том числе из службы плеера): пропуска без сети больше нет.
        scope.launch { AuthEvents.relogin.collect { forget() } }
    }

    /** Итог успешного `account/status`: с Плюсом запись обновляется, без него стирается. */
    fun onStatus(status: AccountInfo) {
        if (!status.hasPlus) {
            forget()
            return
        }
        val app = app ?: return
        Prefs.changeOfflineUid(status.uid)
        val now = System.currentTimeMillis()
        writer.execute {
            app.tokenStore.saveKey(KEY, PassJson.encode(PassRecord(status.uid, status.displayName, now, now)))
        }
    }

    /** «Плюса нет», неверный токен, новый вход, выход: запись стирается. */
    fun forget() {
        val app = app ?: return
        writer.execute { app.tokenStore.removeKey(KEY) }
    }

    /** Годная запись или `null`. Заодно запоминает самое позднее виденное время. */
    suspend fun pass(): PassRecord? {
        val app = app ?: return null
        val uid = Prefs.offlineUid.takeIf { it > 0 }
        return withContext(writer.asCoroutineDispatcher()) {
            val record = app.tokenStore.loadKey(KEY)?.let(PassJson::decode) ?: return@withContext null
            val now = System.currentTimeMillis()
            if (!passAllows(record, uid, now)) return@withContext null
            if (now > record.seenAt) app.tokenStore.saveKey(KEY, PassJson.encode(record.copy(seenAt = now)))
            record
        }
    }

    /** `true` — проверка дала ответ; `false` — сеть ещё не отвечает. */
    private suspend fun recheck(): Boolean {
        val app = app ?: return true
        val token = withContext(Dispatchers.IO) { app.tokenStore.load() } ?: return true
        val status = try {
            app.api.accountStatus(token)
        } catch (e: CancellationException) {
            throw e
        } catch (e: YandexApi.UnauthorizedException) {
            stop()
            AuthEvents.needRelogin()
            _rechecked.tryEmit(Unit)
            return true
        } catch (e: Exception) {
            return false
        }
        // Пока ждали ответ, режим без сети уже кончился (экран проверил сам или вышли).
        if (AccountHolder.offlineUid == null) return true
        ResumeGate.setPlus(status.hasPlus)
        onStatus(status)
        if (status.hasPlus) {
            AccountHolder.allow(status.uid)
        } else {
            Diagnostics.event("офлайн: сеть вернулась, Плюса нет")
            stop()
        }
        _rechecked.tryEmit(Unit)
        return true
    }

    /** Подписки или входа больше нет: копии не играют. */
    private fun stop() {
        forget()
        PlaybackService.instance?.stopForNoPlus()
        AccountHolder.clear()
    }
}
