package ru.plastinka.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import ru.plastinka.data.Prefs
import ru.plastinka.download.folderLabel
import ru.plastinka.download.platform.DownloadHolder

/** Подпись папки скачивания; `null` — папка не выбрана. Имя корня дерева спрашивается, только если по адресу понять нельзя. */
@Composable
fun rememberDownloadFolderLabel(): String? {
    val tree = Prefs.downloadTree ?: return null
    val context = LocalContext.current
    val known = folderLabel(tree, null)
    var label by remember(tree) { mutableStateOf(known) }
    LaunchedEffect(tree) {
        // По адресу понять нельзя («Выбранная папка») — спрашиваем имя корня у провайдера.
        if (known == folderLabel(tree, "")) {
            withContext(Dispatchers.IO) { rootName(context, tree) }?.let { label = folderLabel(tree, it) }
        }
    }
    return label
}

private fun rootName(context: Context, tree: String): String? = try {
    val uri = Uri.parse(tree)
    val root = DocumentsContract.buildDocumentUriUsingTree(uri, DocumentsContract.getTreeDocumentId(uri))
    context.contentResolver.query(root, arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
    }
} catch (_: Exception) {
    null
}

/** «Открыть папку»: системный просмотр корня дерева; нет приложения — тост. */
private fun openFolder(context: Context, tree: String) {
    try {
        val uri = Uri.parse(tree)
        val root = DocumentsContract.buildDocumentUriUsingTree(uri, DocumentsContract.getTreeDocumentId(uri))
        context.startActivity(
            Intent(Intent.ACTION_VIEW)
                .setDataAndType(root, DocumentsContract.Document.MIME_TYPE_DIR)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
        )
    } catch (_: Exception) {
        Toast.makeText(context, "Не удалось открыть папку. Откройте её в файловом менеджере", Toast.LENGTH_LONG).show()
    }
}

/** «Настройки → Скачивание»: папка и состояние очереди (как раздел на ПК). */
@Composable
fun DownloadsScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val ui by DownloadHolder.state.collectAsStateWithLifecycle()
    val label = rememberDownloadFolderLabel()
    SettingsPageScaffold("Скачивание", onBack) {
        GroupCard {
            Column(Modifier.fillMaxWidth().padding(start = 14.dp, end = 16.dp, top = 12.dp, bottom = 12.dp)) {
                PlText("Папка для скачивания", PlType.bodyStrong)
                Spacer(Modifier.height(2.dp))
                PlText(
                    label ?: "Не выбрана. Выбрать папку предложат при первом «Скачать»",
                    PlType.caption,
                    Pl.text3,
                )
                Spacer(Modifier.height(10.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill("Изменить…", kind = PillKind.Tonal, height = 40.dp, onClick = DownloadHolder::requestPick)
                    Pill(
                        "Открыть папку",
                        kind = PillKind.Tonal,
                        height = 40.dp,
                        enabled = label != null,
                        onClick = Prefs.downloadTree?.let { tree -> { openFolder(context, tree) } },
                    )
                }
            }
            Column(Modifier.fillMaxWidth().padding(start = 14.dp, end = 16.dp, top = 12.dp, bottom = 12.dp)) {
                PlText("Скачивание треков", PlType.bodyStrong)
                Spacer(Modifier.height(2.dp))
                PlText(
                    if (ui.active) ui.progress else DOWNLOAD_HINT,
                    PlType.caption,
                    Pl.text3,
                )
                if (ui.active) {
                    Spacer(Modifier.height(10.dp))
                    Pill("Отменить", kind = PillKind.Tonal, height = 40.dp, onClick = DownloadHolder::cancel)
                }
            }
        }
    }
}

/** Подсказка в покое: текст ПК, адаптированный под телефон. */
internal const val DOWNLOAD_HINT =
    "Скачать можно из меню трека («…») и кнопкой «Скачать всё» на странице альбома, плейлиста " +
        "и в «Мне нравится». Файл получает теги и обложку; уже скачанные треки пропускаются"
