package ru.plastinka.ui

import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.ColumnScope
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.R
import ru.plastinka.data.PlusDetails
import ru.plastinka.data.Prefs
import ru.plastinka.data.UpdateHolder
import ru.plastinka.data.summary
import ru.plastinka.data.plusLine

private const val UNOFFICIAL = "Неофициальный клиент, не связан с ООО «Яндекс»"

/** Раздел «Настройки»: главная и подэкраны. Системное «назад» с подэкрана — на главную. */
@Composable
fun SettingsScreen(library: LibraryUi, model: AppViewModel) {
    var page by rememberSaveable { mutableStateOf(SettingsPage.Main) }
    // Со статистики «назад» ведёт в «Плагины», откуда её открыли; с остальных — на главную.
    val back = { page = if (page == SettingsPage.ListenStats) SettingsPage.Plugins else SettingsPage.Main }
    BackHandler(enabled = page != SettingsPage.Main && LocalTabActive.current) { back() }
    PageAppear(page) {
        when (page) {
            SettingsPage.Main -> SettingsMain(
                library = library,
                onLogout = model::logout,
                onOpen = { page = it },
            )
            SettingsPage.Appearance -> AppearanceScreen(onBack = back)
            SettingsPage.Sound -> SoundScreen(onBack = back)
            SettingsPage.Offline -> OfflineScreen(onBack = back)
            SettingsPage.Downloads -> DownloadsScreen(onBack = back)
            SettingsPage.Equalizer -> EqualizerScreen(onBack = back)
            SettingsPage.Lyrics -> LyricsSettingsScreen(onBack = back)
            SettingsPage.Plugins -> PluginsScreen(onBack = back, onOpenStats = { page = SettingsPage.ListenStats })
            SettingsPage.ListenStats -> ListenStatsScreen(onBack = back)
            SettingsPage.SyncTogether -> SyncSettingsScreen(onBack = back)
            SettingsPage.WhatsNew -> WhatsNewScreen(onBack = back)
            SettingsPage.Updates -> UpdatesScreen(onBack = back)
            SettingsPage.About -> AboutScreen(onBack = back)
        }
    }
}

@Composable
private fun appVersion(): String {
    val context = LocalContext.current
    return remember(context) {
        try {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: ""
        } catch (_: Exception) {
            ""
        }
    }
}

@Composable
private fun SettingsMain(
    library: LibraryUi,
    onLogout: () -> Unit,
    onOpen: (SettingsPage) -> Unit,
) {
    var confirmLogout by remember { mutableStateOf(false) }
    var confirmReset by remember { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    val searching = isSearching(query)
    // «Назад» при непустом запросе сначала сбрасывает его.
    BackHandler(enabled = query.isNotEmpty() && LocalTabActive.current) { query = "" }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(top = 14.dp, bottom = 16.dp)) {
        PlText("Настройки", PlType.display, modifier = Modifier.padding(horizontal = PAGE_INSET))
        Spacer(Modifier.height(14.dp))
        SettingsSearchField(query) { query = it }
        Spacer(Modifier.height(12.dp))
        if (searching) {
            SettingsSearchResults(query, onOpen)
            return@Column
        }
        SettingCards {
            SettingCard {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Avatar(44.dp)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        PlText(library.account?.displayName ?: "", PlType.bodyStrong, maxLines = 1)
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Box(Modifier.size(8.dp).background(Pl.growth, CircleShape))
                            Spacer(Modifier.width(6.dp))
                            PlText(
                                if (ru.plastinka.offline.OfflineState.passMode) {
                                    "Без сети"
                                } else {
                                    plusLine(library.account?.plus ?: PlusDetails())
                                },
                                PlType.secondary,
                                Pl.text2,
                                maxLines = 2,
                            )
                        }
                    }
                    Spacer(Modifier.width(12.dp))
                    PlButton("Выйти", kind = ButtonKind.Danger, height = 36.dp, onClick = { confirmLogout = true })
                }
            }
        }
        RowGroup("Основное") {
            SettingsRow(R.drawable.ic_palette, "Оформление", "Акцент и визуализатор") {
                onOpen(SettingsPage.Appearance)
            }
        }
        RowGroup("Плеер") {
            SettingsRow(R.drawable.ic_volume, "Звук", "Качество потока и громкость") {
                onOpen(SettingsPage.Sound)
            }
            SettingsRow(R.drawable.ic_equalizer, "Эквалайзер", "Десять полос, пресеты и предусилитель") {
                onOpen(SettingsPage.Equalizer)
            }
            SettingsRow(
                R.drawable.ic_lyrics,
                "Текст песни",
                lyricsSummary(Prefs.lyricsLrclib, Prefs.lyricsGenius),
            ) { onOpen(SettingsPage.Lyrics) }
            SettingsRow(R.drawable.ic_download, "Офлайн", "Треки для прослушивания без сети") {
                onOpen(SettingsPage.Offline)
            }
            SettingsRow(R.drawable.ic_download, "Сохранение файлами", rememberDownloadFolderLabel() ?: "Папка не выбрана") {
                onOpen(SettingsPage.Downloads)
            }
        }
        RowGroup("Расширения") {
            SettingsRow(R.drawable.ic_plug, "Плагины", "FckCensor, Slopless, YandexMusicTime и другие") {
                onOpen(SettingsPage.Plugins)
            }
        }
        RowGroup("Сеть") {
            SettingsRow(R.drawable.ic_devices, "Слушать вместе", if (Prefs.syncEnabled) "Включено" else "Одна музыка на двух устройствах") {
                onOpen(SettingsPage.SyncTogether)
            }
            SettingCards {
                ToggleCard(
                    title = "История с других устройств",
                    hint = "Прослушивания с других ваших устройств в «Истории». " +
                        "Хранятся в базе приложения в аккаунте Яндекса.",
                    checked = Prefs.historySync,
                    onChange = Prefs::changeHistorySync,
                    icon = R.drawable.ic_history,
                )
            }
        }
        RowGroup("Система") {
            SettingsRow(R.drawable.ic_sparkles, "Что нового", "Что изменилось в каждой версии") {
                onOpen(SettingsPage.WhatsNew)
            }
            val updateState by UpdateHolder.state.collectAsStateWithLifecycle()
            SettingsRow(R.drawable.ic_retry, "Обновления", updateState.summary(UpdateHolder.installedVersion)) {
                onOpen(SettingsPage.Updates)
            }
            SettingsRow(R.drawable.ic_about, "О программе", "Версия, лицензии, отчёт о сбое") {
                onOpen(SettingsPage.About)
            }
        }
        Spacer(Modifier.height(16.dp))
        PlButton(
            "Сбросить всё",
            Modifier.padding(horizontal = PAGE_INSET),
            kind = ButtonKind.Danger,
            fillWidth = true,
            onClick = { confirmReset = true },
        )
        Spacer(Modifier.height(16.dp))
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            PlText("Plastinka ${appVersion()}", PlType.captionStrong, Pl.text3, textAlign = TextAlign.Center)
            PlText(UNOFFICIAL, PlType.caption, Pl.text3, textAlign = TextAlign.Center)
        }
    }

    if (confirmReset) {
        PlDialog(
            title = "Сбросить все настройки?",
            onDismiss = { confirmReset = false },
            text = "Оформление, звук, эквалайзер, текст песни и плагины вернутся к значениям по умолчанию. " +
                "Аккаунт, свои пресеты эквалайзера и настройки «Моей волны» останутся.",
            confirm = "Сбросить",
            confirmKind = ButtonKind.Danger,
            onConfirm = {
                confirmReset = false
                resetAllSettings()
            },
        )
    }

    if (confirmLogout) {
        PlDialog(
            title = "Выйти из аккаунта?",
            onDismiss = { confirmLogout = false },
            confirm = "Выйти",
            confirmKind = ButtonKind.Danger,
            onConfirm = {
                confirmLogout = false
                onLogout()
            },
        )
    }
}

/** Поле поиска по настройкам: то же поле ввода с крестиком очистки. */
@Composable
private fun SettingsSearchField(query: String, onChange: (String) -> Unit) {
    val focus = LocalFocusManager.current
    PlField(
        value = query,
        onValueChange = onChange,
        placeholder = "Найти настройку",
        modifier = Modifier.padding(horizontal = PAGE_INSET),
        icon = R.drawable.ic_search,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
        trailing = if (query.isEmpty()) {
            null
        } else {
            {
                Box(
                    Modifier
                        .size(40.dp)
                        .clip(RoundedCornerShape(Radius.control))
                        .clickable { onChange("") }
                        .semantics { contentDescription = "Очистить" },
                    contentAlignment = Alignment.Center,
                ) {
                    PlIcon(R.drawable.ic_close, 16.dp, Pl.text2)
                }
            }
        },
    )
}

/** Группа строк-переходов прямо на острове: подпись и строки. */
@Composable
private fun RowGroup(title: String, content: @Composable ColumnScope.() -> Unit) {
    Column {
        PlText(
            title,
            PlType.caption,
            Pl.text2,
            Modifier.padding(start = PAGE_INSET, end = PAGE_INSET, top = 16.dp, bottom = 4.dp),
        )
        content()
    }
}

/** Результаты поиска: найденные настройки по разделам; нажатие открывает раздел. */
@Composable
private fun SettingsSearchResults(query: String, onOpen: (SettingsPage) -> Unit) {
    val found = remember(query) { searchSettings(query) }
    if (found.isEmpty()) {
        EmptyState(icon = null, title = "Ничего не нашлось", text = "Проверьте запрос или попробуйте другое слово")
        return
    }
    for ((page, entries) in found.groupBy { it.page }) {
        PlText(
            page.title,
            PlType.caption,
            Pl.text2,
            Modifier
                .fillMaxWidth()
                .clickable { onOpen(page) }
                .padding(horizontal = PAGE_INSET, vertical = 12.dp),
        )
        SettingCards {
            for (entry in entries) {
                SettingCard(onClick = { onOpen(page) }) { SettingHead(entry.title, entry.hint) }
            }
        }
    }
}

/** Отчёт о сбое в буфер обмена (только по нажатию пользователя). */
private fun copyReport(context: Context, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
    try {
        clipboard?.setPrimaryClip(ClipData.newPlainText("Отчёт о сбое Plastinka", text)) ?: return
    } catch (_: Exception) {
        Toast.makeText(context, "Не удалось скопировать", Toast.LENGTH_SHORT).show()
        return
    }
    Toast.makeText(context, "Отчёт скопирован", Toast.LENGTH_SHORT).show()
}

/** «Сбросить всё»: акцент и настройки возвращаются к значениям по умолчанию. */
private fun resetAllSettings() {
    AccentState.selectPreset(Accent.Red)
    ThemeState.reset()
    Prefs.resetAll()
}

@Composable
@OptIn(ExperimentalFoundationApi::class)
private fun AboutScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // null — файлы ещё читаются (не на главном потоке).
    var summary by remember { mutableStateOf<Diagnostics.Summary?>(null) }
    LaunchedEffect(Unit) { summary = withContext(Dispatchers.IO) { Diagnostics.summary() } }
    val debuggable = remember(context) { Diagnostics.isDebuggable(context) }
    SettingsPageScaffold("О программе", onBack) {
        SettingCards {
            SettingCard {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    PlText("Plastinka", PlType.title)
                    // Проверочный хук только для отладочной сборки: долгое нажатие роняет приложение.
                    PlText(
                        "Версия ${appVersion()}",
                        PlType.secondary,
                        Pl.text2,
                        if (debuggable) {
                            Modifier.combinedClickable(
                                onClick = {},
                                onLongClick = { throw IllegalStateException("Проверка отчёта о сбое") },
                            )
                        } else {
                            Modifier
                        },
                    )
                    Spacer(Modifier.height(4.dp))
                    PlText(UNOFFICIAL, PlType.body, Pl.text2)
                }
            }
            SettingCard {
                SettingHead("Отчёт о сбое")
                Spacer(Modifier.height(8.dp))
                val data = summary
                val lines = listOfNotNull(
                    data?.lastCrash?.let { "Последний сбой: $it" },
                    data?.lastExit?.let { "Прошлый выход: $it" },
                )
                if (data != null) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        for (line in lines.ifEmpty { listOf("Сбоев не было") }) {
                            PlText(line, PlType.secondary, Pl.text2)
                        }
                    }
                }
                Spacer(Modifier.height(12.dp))
                PlButton(
                    "Скопировать",
                    kind = ButtonKind.OnCard,
                    height = 44.dp,
                    fillWidth = true,
                    onClick = {
                        scope.launch {
                            // Файлы читаем в фоне, в буфер кладём уже на главном потоке.
                            val text = withContext(Dispatchers.IO) { Diagnostics.report() }
                            copyReport(context, text)
                        }
                    },
                )
            }
            SettingCard {
                SettingHead("Лицензии")
                Spacer(Modifier.height(8.dp))
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (line in listOf(
                        "Inter — шрифт (SIL OFL 1.1)",
                        "Lucide — иконки (ISC)",
                        "Jetpack Compose, Media3, OkHttp, Coil, kotlinx.serialization (Apache-2.0)",
                    )) {
                        PlText(line, PlType.secondary, Pl.text2)
                    }
                }
            }
        }
    }
}
