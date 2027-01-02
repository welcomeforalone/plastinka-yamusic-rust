package ru.plastinka.offline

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
 * Служба загрузки в офлайн: как [ru.plastinka.download.platform.DownloadService], только держит
 * процесс (`dataSync`) и показывает уведомление. Вся работа — в [OfflineHolder].
 */
class OfflineService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var watching = false
    private var lastStartId = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        if (intent?.action == ACTION_PAUSE) {
            OfflineHolder.setPaused(true)
            return START_NOT_STICKY
        }
        try {
            getSystemService(NotificationManager::class.java)?.createNotificationChannel(
                NotificationChannel(CHANNEL, "Офлайн", NotificationManager.IMPORTANCE_LOW).apply { setSound(null, null) },
            )
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                notification(OfflineHolder.status.value),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } catch (e: Exception) {
            Diagnostics.event("офлайн: уведомление службы не показано: ${e.javaClass.simpleName}")
            stopSelf()
            return START_NOT_STICKY
        }
        if (!watching) {
            watching = true
            scope.launch {
                OfflineHolder.status.collect { status ->
                    if (!status.active) {
                        stopSelfResult(lastStartId)
                    } else {
                        getSystemService(NotificationManager::class.java)?.notify(NOTIFICATION_ID, notification(status))
                        delay(UPDATE_EVERY_MS)
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        Diagnostics.event("офлайн: лимит времени службы")
        OfflineHolder.onTimeLimit()
        stopSelf()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private fun notification(status: OfflineStatus): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val pause = PendingIntent.getService(
            this, 2, Intent(this, OfflineService::class.java).setAction(ACTION_PAUSE),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_plastinka)
            .setContentTitle("Скачиваем для офлайна")
            .setContentText("Осталось треков: ${status.pending}")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(0, "Приостановить", pause)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    companion object {
        private const val CHANNEL = "offline"
        private const val NOTIFICATION_ID = 4108
        private const val ACTION_PAUSE = "ru.plastinka.offline.PAUSE"
        private const val UPDATE_EVERY_MS = 500L
    }
}
