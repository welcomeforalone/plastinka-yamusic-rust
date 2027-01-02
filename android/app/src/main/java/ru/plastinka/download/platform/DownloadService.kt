package ru.plastinka.download.platform

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import ru.plastinka.Diagnostics
import ru.plastinka.MainActivity
import ru.plastinka.R

/**
 * Служба скачивания: только держит процесс (foreground, `dataSync`) и показывает уведомление с
 * прогрессом и кнопкой «Отменить». Вся работа — в [DownloadHolder]. Запускает и останавливает её
 * держатель; сама останавливается, когда скачивание кончилось. Не вышло показать уведомление
 * (запрет старта, разрешения) — служба закрывается, скачивание идёт без неё.
 */
class DownloadService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var watching = false

    /**
     * Последний принятый запуск. Служба останавливается через `stopSelfResult(lastStartId)`: если
     * держатель уже успел запустить её снова (новая пачка), система не даст остановить.
     */
    private var lastStartId = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        if (intent?.action == ACTION_CANCEL) {
            DownloadHolder.cancel()
            return START_NOT_STICKY
        }
        try {
            createChannel()
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                notification(DownloadHolder.state.value),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } catch (e: Exception) {
            Diagnostics.event("скачивание: уведомление службы не показано: ${e.javaClass.simpleName}")
            stopSelf()
            return START_NOT_STICKY
        }
        if (!watching) {
            watching = true
            // Не чаще раза в ~500 мс: StateFlow склеивает частые изменения.
            scope.launch {
                DownloadHolder.state.collect { ui ->
                    if (!ui.active) {
                        stopSelfResult(lastStartId)
                    } else {
                        getSystemService(NotificationManager::class.java)?.notify(NOTIFICATION_ID, notification(ui))
                        delay(UPDATE_EVERY_MS)
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    /** Android 15: лимит времени службы `dataSync` вышел — скачивание отменяется, службы нет, без падения. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        Diagnostics.event("скачивание: лимит времени службы")
        DownloadHolder.cancel()
        stopSelf()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private fun createChannel() {
        getSystemService(NotificationManager::class.java)?.createNotificationChannel(
            NotificationChannel(CHANNEL, "Сохранение файлами", NotificationManager.IMPORTANCE_LOW).apply { setSound(null, null) },
        )
    }

    private fun notification(ui: DownloadUi): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val cancel = PendingIntent.getService(
            this, 1, Intent(this, DownloadService::class.java).setAction(ACTION_CANCEL),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_plastinka)
            .setContentTitle("Сохранение файлами")
            .setContentText(ui.progress.ifEmpty { "Сохранение…" })
            .setProgress(ui.total.coerceAtLeast(1), ui.done, false)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(0, "Отменить", cancel)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    companion object {
        private const val CHANNEL = "downloads"
        private const val NOTIFICATION_ID = 4107
        private const val ACTION_CANCEL = "ru.plastinka.download.CANCEL"
        private const val UPDATE_EVERY_MS = 500L
    }
}
