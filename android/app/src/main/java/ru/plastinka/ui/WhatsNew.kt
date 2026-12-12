package ru.plastinka.ui

import android.content.Context
import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import ru.plastinka.data.Changelog
import ru.plastinka.data.Prefs

/** Пункты списка изменений с точкой слева. */
@Composable
private fun ChangelogItems(items: List<String>, modifier: Modifier = Modifier) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (item in items) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                PlText("•", PlType.body, Pl.text3)
                PlText(item, PlType.body, Pl.text2, Modifier.weight(1f))
            }
        }
    }
}

/** «Настройки → Что нового»: версии от новой к старой. */
@Composable
fun WhatsNewScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val releases = remember(context) { Changelog.releases(context) }
    SettingsPageScaffold("Что нового", onBack) {
        if (releases.isEmpty()) {
            PlText("Список изменений недоступен", PlType.secondary, Pl.text2, Modifier.padding(horizontal = 20.dp))
        }
        for (release in releases) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PlText("Версия ${release.version}", PlType.title, modifier = Modifier.weight(1f))
                PlText(release.date, PlType.secondary, Pl.text3)
            }
            Spacer(Modifier.height(10.dp))
            ChangelogItems(release.items, Modifier.padding(horizontal = 20.dp))
            Spacer(Modifier.height(24.dp))
        }
    }
}

/**
 * Версия, для которой нужно показать «Что нового» после обновления, или `null`. При первой
 * установке показывать нечего: версия просто запоминается. Обновление узнаём по времени
 * установки пакета (у обновлённого оно отличается от времени первой установки).
 */
fun pendingWhatsNew(context: Context): Changelog.Release? {
    val info = try {
        if (Build.VERSION.SDK_INT >= 33) {
            context.packageManager.getPackageInfo(context.packageName, android.content.pm.PackageManager.PackageInfoFlags.of(0))
        } else {
            @Suppress("DEPRECATION")
            context.packageManager.getPackageInfo(context.packageName, 0)
        }
    } catch (_: Exception) {
        return null
    }
    val version = info.versionName ?: return null
    val seen = Prefs.whatsNewSeen
    if (seen == version) return null
    val updated = seen != null || info.lastUpdateTime != info.firstInstallTime
    if (!updated) {
        Prefs.markWhatsNewSeen(version)
        return null
    }
    return Changelog.find(context, version) ?: run {
        Prefs.markWhatsNewSeen(version)
        null
    }
}

/**
 * Окно «Что нового в X.Y.Z» один раз после обновления; закрытие запоминает версию. Вид как на ПК:
 * карточка по центру экрана, заголовок и дата по центру, список прокручивается, кнопка во всю
 * ширину. Карточка не выше экрана: в альбомной ориентации сжимается список, а не кнопка.
 */
@Composable
fun WhatsNewDialog(release: Changelog.Release, onDismiss: () -> Unit) {
    val close = {
        Prefs.markWhatsNewSeen(release.version)
        onDismiss()
    }
    val shape = RoundedCornerShape(20.dp)
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier
                .padding(16.dp)
                .widthIn(max = 460.dp)
                .fillMaxWidth()
                .clip(shape)
                .background(Pl.surface2, shape)
                .border(1.dp, Pl.outline, shape)
                .padding(vertical = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Column(
                Modifier.padding(horizontal = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                PlText("Что нового в ${release.version}", PlType.title, maxLines = 1)
                PlText(release.date, PlType.secondary, Pl.text3, maxLines = 1)
            }
            ChangelogItems(
                release.items,
                Modifier
                    .weight(1f, fill = false)
                    .heightIn(max = 460.dp)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp),
            )
            Pill("Понятно", Modifier.padding(horizontal = 24.dp), fillWidth = true, onClick = close)
        }
    }
}
