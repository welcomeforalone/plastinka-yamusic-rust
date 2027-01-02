package ru.plastinka.playback

import android.util.Log
import androidx.media3.common.Player
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.Track
import ru.plastinka.data.YandexApi
import ru.plastinka.data.ownTrack
import ru.plastinka.sync.SyncPlayback

/**
 * Действия над играющим треком, общие для приложения и системного плеера
 * (кнопки «Нравится» и «Не нравится» в шторке): одна логика, а не две копии.
 * Запись в аккаунт — только при подтверждённой подписке ([AccountHolder.uid]);
 * токен берётся из хранилища и уходит только в заголовок запроса.
 * Все функции вызываются на главном потоке.
 */
object TrackActions {

    private const val TAG = "TrackActions"
    private const val NOT_IN_CATALOG = "Этого трека нет в Яндекс Музыке"

    private val mainHandler = android.os.Handler(android.os.Looper.getMainLooper())

    private fun toast(app: PlastinkaApp, text: String) {
        mainHandler.post { android.widget.Toast.makeText(app, text, android.widget.Toast.LENGTH_SHORT).show() }
    }

    /** Треки, у которых запрос «Нравится» ещё идёт: повторные нажатия по ним игнорируются. */
    private val busy: MutableSet<String> = java.util.concurrent.ConcurrentHashMap.newKeySet()

    /**
     * «Нравится» (как `toggle_like` на десктопе): сердце меняется сразу на целевое значение,
     * пока запрос идёт, повторные нажатия по треку игнорируются, ошибка возвращает сердце
     * как было и показывает причину. Токен не принят — событие повторного входа.
     */
    fun toggleLike(app: PlastinkaApp, scope: CoroutineScope, trackId: String) {
        // Трека из списка FckCensor в Яндексе нет: сердце храним у себя.
        if (ownTrack(trackId)) {
            LocalLikesHolder.toggle(trackId)
            return
        }
        val token = app.tokenStore.load() ?: return
        val uid = AccountHolder.uid ?: run {
            if (AccountHolder.offlineUid != null) toast(app, "Без сети это недоступно")
            return
        }
        if (!busy.add(trackId)) return
        val target = !QueueHolder.likedIds.value.contains(trackId)
        QueueHolder.setLike(trackId, target)
        scope.launch {
            try {
                app.api.setLike(token, uid, trackId, target)
                // Запрос в аккаунт уже прошёл: второе устройство только обновит своё сердце.
                SyncPlayback.current?.onLiked(trackId, target)
            } catch (e: CancellationException) {
                QueueHolder.setLike(trackId, !target, rollback = true)
                throw e
            } catch (e: Exception) {
                QueueHolder.setLike(trackId, !target, rollback = true)
                if (e is YandexApi.UnauthorizedException) AuthEvents.needRelogin()
                val what = if (target) "поставить" else "снять"
                toast(app, "Не удалось $what «Нравится»: ${failureReason(e)}")
            } finally {
                busy.remove(trackId)
            }
        }
    }

    /** Причина для сообщения: без текста исключений, где может оказаться адрес запроса. */
    internal fun failureReason(e: Exception): String = when {
        e is java.io.IOException -> "нет соединения с сервером"
        e is YandexApi.UnauthorizedException -> "вход больше не действует"
        e is YandexApi.HttpStatusException -> "сервер ответил ${e.code}"
        else -> e.javaClass.simpleName
    }

    /**
     * «Не нравится» играющему треку (запись в аккаунт по явному нажатию): сердце
     * убирается, трек пропускается, в «Не нравится» аккаунта уходит настоящий трек
     * Яндекса (замена FckCensor подменяет только звук). В волне переход закрывает
     * трек событием skip, а если следующего ещё нет — ждёт порцию; вне волны это
     * обычный переход к следующему треку очереди (обратная связь волны не шлётся).
     * Следующего нет и это не волна — пауза. Ошибка записи не мешает пропуску:
     * пользователь видит сообщение. Отменить «Не нравится» нельзя (как на десктопе).
     * `player` — плеер, которым управляет вызывающий (контроллер приложения или сам
     * ExoPlayer в сервисе); `null` — только запись.
     */
    fun dislikeCurrent(app: PlastinkaApp, scope: CoroutineScope, player: Player?, announce: Boolean = false) {
        // Ведомый: «Не нравится» выполняет ведущий как свою кнопку (запись в аккаунт и пропуск).
        SyncPlayback.current?.takeIf { it.isSlave }?.let {
            it.command("dislike")
            return
        }
        val state = QueueHolder.state.value
        val track = state.currentTrack() ?: return
        if (ownTrack(track.id)) {
            toast(app, NOT_IN_CATALOG)
            return
        }
        val uid = AccountHolder.uid ?: return
        val token = app.tokenStore.load() ?: return
        QueueHolder.removeLike(track.id)
        if (player != null) {
            val hasNext = player.hasNextMediaItem()
            if (state.isWave) PlaybackService.markDislike(waitForNext = !hasNext)
            if (hasNext) player.seekToNextMediaItem() else player.pause()
        }
        writeDislike(app, scope, token, uid, track.id, announce)
    }

    /**
     * «Не нравится» любому треку из меню «…» (запись в аккаунт по явному нажатию). Играющий трек
     * идёт как [dislikeCurrent] (сердце убрано, включается следующий); остальные — только запись и
     * снятое сердце. Тост об успехе и тост с причиной ошибки.
     */
    fun dislikeTrack(app: PlastinkaApp, scope: CoroutineScope, track: Track, player: Player?) {
        if (QueueHolder.state.value.currentTrack()?.id == track.id) {
            dislikeCurrent(app, scope, player, announce = true)
            return
        }
        if (ownTrack(track.id)) {
            toast(app, NOT_IN_CATALOG)
            return
        }
        val uid = AccountHolder.uid ?: return
        val token = app.tokenStore.load() ?: return
        QueueHolder.removeLike(track.id)
        writeDislike(app, scope, token, uid, track.id, announce = true)
    }

    /** Запрос `add-multiple` в фоне; ошибка — тост с причиной, без текста исключения и адреса. */
    private fun writeDislike(
        app: PlastinkaApp,
        scope: CoroutineScope,
        token: String,
        uid: Long,
        trackId: String,
        announce: Boolean,
    ) {
        val job = scope.launch {
            try {
                app.api.addDisliked(token, uid, trackId)
                if (announce) toast(app, "Больше не будем его предлагать")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "не нравится не поставлено (трек $trackId): ${e.javaClass.simpleName}")
                if (e is YandexApi.UnauthorizedException) AuthEvents.needRelogin()
                toast(app, "Не удалось поставить «Не нравится»: ${failureReason(e)}")
            }
        }
        AccountHolder.track(job)
    }
}
