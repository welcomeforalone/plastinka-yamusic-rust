package ru.plastinka.playback

import android.app.Application
import android.content.Context
import android.content.Intent
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaButtonReceiver

/** Итог проверки статуса аккаунта при продолжении с наушников. */
sealed interface PlusCheck {
    /** Плюс подтверждён. */
    data class Plus(val uid: Long) : PlusCheck

    /** Аккаунт без Плюса. */
    data object NoPlus : PlusCheck

    /** Токен не принят (401). */
    data object Unauthorized : PlusCheck

    /** Сети нет или сервер не ответил: подписка не проверена, а значит «нет» (правило 2). */
    data object Network : PlusCheck

    /** Сервер ответил ошибкой: сеть есть, поэтому без подтверждения не играем. */
    data object ServerError : PlusCheck

    /**
     * Сети нет, но запись о прошлой проверке годна (не старше 30 дней): играют только копии.
     * [hasCopies] — в сохранённой очереди есть хоть одна.
     */
    data class Offline(val uid: Long, val checkedAt: Long, val hasCopies: Boolean) : PlusCheck

    /** Проверку не делали (нет снимка или токена). */
    data object Skipped : PlusCheck
}

/** Что делать, когда нажали Play на наушниках при пустом плеере. */
sealed interface ResumeDecision {
    data class Play(val uid: Long, val offline: Boolean = false) : ResumeDecision

    /** Звук не начинается; [message] — короткий текст пользователю. */
    data class Refuse(val message: String, val reason: String) : ResumeDecision
}

private const val NO_NETWORK_REFUSAL = "Нет сети: не удалось проверить подписку"

/**
 * С какого трека очереди продолжать без сети: [current], если он скачан, иначе ближайший скачанный
 * после него (по кругу). `null` — скачанных в очереди нет.
 */
fun offlineStart(ids: List<String>, current: Int, stored: Set<String>): Int? =
    ids.indices.map { (current.coerceAtLeast(0) + it) % ids.size }.firstOrNull { ids.getOrNull(it) in stored }

/**
 * Решение о продолжении (правило 2): играть можно только после успешной проверки Плюса по сети
 * или, без сети, офлайн-копии по годной записи о прошлой проверке. Нет снимка, токена, подписки
 * или сети без копий — отказ с коротким сообщением на русском.
 */
fun resumeDecision(hasSnapshot: Boolean, hasToken: Boolean, check: PlusCheck): ResumeDecision = when {
    !hasToken -> ResumeDecision.Refuse("Войдите в аккаунт Plastinka", "нет токена")
    !hasSnapshot -> ResumeDecision.Refuse("Нет очереди, которую можно продолжить", "нет снимка")
    else -> when (check) {
        is PlusCheck.Plus -> ResumeDecision.Play(check.uid)
        PlusCheck.NoPlus -> ResumeDecision.Refuse("Нужна подписка Плюс", "нет Плюса")
        PlusCheck.Unauthorized -> ResumeDecision.Refuse("Вход устарел: откройте приложение и войдите заново", "токен не принят")
        PlusCheck.Network -> ResumeDecision.Refuse(NO_NETWORK_REFUSAL, "нет сети")
        PlusCheck.ServerError -> ResumeDecision.Refuse(NO_NETWORK_REFUSAL, "ошибка сервера")
        is PlusCheck.Offline ->
            if (check.hasCopies) {
                ResumeDecision.Play(check.uid, offline = true)
            } else {
                ResumeDecision.Refuse(NO_NETWORK_REFUSAL, "нет сети и скачанных треков")
            }
        PlusCheck.Skipped -> ResumeDecision.Refuse("Не удалось проверить подписку", "проверка не выполнена")
    }
}

/**
 * Нужна ли сетевая проверка Плюса перед восстановлением очереди. Из окна (экран входа уже проверил
 * подписку и поставил `AccountHolder.uid`) повторный запрос не нужен: возвращается готовый итог.
 * С наушников (окна нет, `uid` не обязательно подтверждён сейчас) — `null`, проверка по сети.
 */
fun trustedPlusCheck(fromWindow: Boolean, uid: Long?): PlusCheck? =
    if (fromWindow && uid != null) PlusCheck.Plus(uid) else null

/**
 * Восстанавливать ли последнюю очередь при открытии окна: плеер и очередь приложения пусты и это
 * устройство не ведомое «Слушать вместе». Что-то уже играет или стоит — не затираем.
 */
fun shouldRestoreOnOpen(playerItems: Int, queueEmpty: Boolean, isSlave: Boolean): Boolean =
    playerItems == 0 && queueEmpty && !isSlave

/**
 * Решение ресивера кнопок: поднимать ли службу как службу переднего плана. Нет снимка, нет токена или
 * последняя проверка подписки была «нет Плюса» — не поднимаем (иначе служба, которой нечего играть, не
 * успеет показать уведомление). Сеть решает уже служба, ничего не играя до проверки.
 */
fun shouldStartResume(hasSnapshot: Boolean, hasToken: Boolean, plusKnown: Boolean?): Boolean =
    hasSnapshot && hasToken && plusKnown != false

/**
 * Что нужно ресиверу и службе вне окна: контекст приложения, токен (только проверка наличия) и
 * запомненный итог последней проверки подписки. Флаг не секрет: «да», «нет» или неизвестно.
 */
object ResumeGate {
    private const val PREFS = "resume_gate"
    private const val KEY_PLUS = "plus"

    @Volatile
    private var app: Application? = null

    /** Ресивер только что решил поднять службу как службу переднего плана: она должна успеть показать уведомление. */
    @Volatile
    var foregroundRequested = false

    fun init(application: Application) {
        app = application
    }

    /** Последняя проверка подписки: `true`, `false` или `null` (не проверяли). */
    fun plusKnown(context: Context? = app): Boolean? {
        val prefs = context?.getSharedPreferences(PREFS, Context.MODE_PRIVATE) ?: return null
        return if (prefs.contains(KEY_PLUS)) prefs.getBoolean(KEY_PLUS, false) else null
    }

    /** Запомнить итог проверки подписки (успешной или нет). Ошибки сети флаг не меняют. */
    fun setPlus(hasPlus: Boolean) {
        app?.getSharedPreferences(PREFS, Context.MODE_PRIVATE)?.edit()?.putBoolean(KEY_PLUS, hasPlus)?.apply()
    }

    /** Выход из аккаунта: прежний итог проверки к новому входу не относится. */
    fun forgetPlus() {
        app?.getSharedPreferences(PREFS, Context.MODE_PRIVATE)?.edit()?.remove(KEY_PLUS)?.apply()
    }

    internal fun shouldStartNow(): Boolean {
        val application = app ?: return false
        val hasToken = try {
            (application as? ru.plastinka.PlastinkaApp)?.tokenStore?.load() != null
        } catch (_: Exception) {
            false
        }
        return shouldStartResume(QueueSnapshotStore.exists(), hasToken, plusKnown(application))
    }
}

/**
 * Приёмник кнопки наушников (MEDIA_BUTTON). Служба поднимается как служба переднего плана, только если
 * есть что продолжать; иначе нажатие не заставит систему ждать уведомления, которого не будет.
 */
@OptIn(UnstableApi::class)
class PlastinkaMediaButtonReceiver : MediaButtonReceiver() {
    @OptIn(UnstableApi::class)
    override fun shouldStartForegroundService(context: Context, intent: Intent): Boolean {
        val start = ResumeGate.shouldStartNow()
        ResumeGate.foregroundRequested = start
        return start
    }
}
