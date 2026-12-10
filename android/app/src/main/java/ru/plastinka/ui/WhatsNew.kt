package ru.plastinka.ui

import android.content.Context
import android.os.Build
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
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

/** Окно «Что нового в X.Y.Z» один раз после обновления; закрытие запоминает версию. */
@Composable
fun WhatsNewDialog(release: Changelog.Release, onDismiss: () -> Unit) {
    val close = {
        Prefs.markWhatsNewSeen(release.version)
        onDismiss()
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Pl.surface2,
        title = { PlText("Что нового в ${release.version}", PlType.headline) },
        text = {
            ChangelogItems(
                release.items,
                Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState()),
            )
        },
        confirmButton = {
            TextButton(onClick = close) { PlText("Понятно", PlType.secondaryStrong, Pl.accent) }
        },
    )
}
