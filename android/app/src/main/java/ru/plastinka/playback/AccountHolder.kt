package ru.plastinka.playback

import kotlinx.coroutines.Job
import ru.plastinka.offline.CLOCK_SLACK_MS
import ru.plastinka.offline.OfflineHolder
import ru.plastinka.offline.PASS_MS
import java.util.concurrent.ConcurrentLinkedQueue

/**
 * Аккаунт с подтверждённым Плюсом для сообщений о прослушивании. `uid`
 * ставится только после успешной проверки подписки (правило 2) и сбрасывается
 * при выходе: без него `play-audio` не шлётся. Отложенные отправки при выходе
 * отменяются.
 */
object AccountHolder {

    @Volatile
    var uid: Long? = null
        private set

    /**
     * Аккаунт, которому без сети можно играть только офлайн-копии (правило 2, исключение для
     * офлайна): проверка Плюса прошла не раньше 30 дней назад. [uid] тогда `null`, поэтому ни
     * запросы потока, ни записи в аккаунт невозможны.
     */
    @Volatile
    var offlineUid: Long? = null
        private set

    @Volatile
    private var offlineCheckedAt = 0L

    /** Действует ли пропуск без сети прямо сейчас. */
    fun offlineAllows(now: Long = System.currentTimeMillis()): Boolean =
        offlineUid != null && now - offlineCheckedAt <= PASS_MS && now >= offlineCheckedAt - CLOCK_SLACK_MS

    /** Сети нет, запись о проверке годна: играют только копии. */
    fun allowOffline(uid: Long, checkedAt: Long) {
        this.uid = null
        offlineCheckedAt = checkedAt
        offlineUid = uid
        OfflineHolder.onAccount(uid)
        onChanged?.invoke()
    }

    private val jobs = ConcurrentLinkedQueue<Job>()

    /** Подписка (служба «Слушать вместе»): аккаунт с Плюсом появился или пропал. */
    @Volatile
    var onChanged: (() -> Unit)? = null

    /** Подписка подтверждена: сообщения о прослушивании разрешены. */
    fun allow(uid: Long) {
        this.uid = uid
        offlineUid = null
        OfflineHolder.onAccount(uid)
        onChanged?.invoke()
    }

    /** Выход или потеря подписки: отправка запрещена, незавершённые отправки отменены. */
    fun clear() {
        uid = null
        offlineUid = null
        // Копии не играют без Плюса; сами файлы остаются до выхода или «Удалить всё».
        OfflineHolder.onAccountCleared()
        // Выход или потеря Плюса: скачивание отменяется (правило 2).
        ru.plastinka.download.platform.DownloadHolder.onAccountCleared()
        // Без подтверждённой подписки снимок очереди не нужен (правило 2): выход и потеря Плюса его удаляют.
        QueueSnapshotStore.deleteAsync()
        while (true) {
            jobs.poll()?.cancel() ?: break
        }
        onChanged?.invoke()
    }

    /** Запомнить фоновую отправку, чтобы её можно было отменить при выходе. */
    fun track(job: Job) {
        jobs.add(job)
        job.invokeOnCompletion { jobs.remove(job) }
    }
}
