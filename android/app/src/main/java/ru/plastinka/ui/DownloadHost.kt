package ru.plastinka.ui

import android.Manifest
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.data.Prefs
import ru.plastinka.download.platform.DownloadHolder

/**
 * Один хост системных диалогов скачивания на уровне приложения: смотрит на флаги
 * [DownloadHolder] и открывает выбор папки (`OpenDocumentTree`) и запрос разрешения на
 * уведомления (Android 13+, один раз). Нет приложения выбора папки — тост, ждущие выброшены.
 */
@Composable
fun DownloadHost() {
    val ui by DownloadHolder.state.collectAsStateWithLifecycle()
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        DownloadHolder.onPicked(uri)
    }
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        // Отказ скачивание не останавливает: уведомление просто не показывается.
    }
    LaunchedEffect(ui.askFolder) {
        if (!ui.askFolder) return@LaunchedEffect
        try {
            picker.launch(Prefs.downloadTree?.let(Uri::parse))
        } catch (_: Exception) {
            DownloadHolder.pickUnavailable()
        }
    }
    LaunchedEffect(ui.askNotifications) {
        if (!ui.askNotifications) return@LaunchedEffect
        DownloadHolder.notificationsAsked()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            try {
                notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
            } catch (_: Exception) {
                // Диалога нет: скачивание идёт без разрешения.
            }
        }
    }
}
