package ru.plastinka.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.R
import ru.plastinka.data.BackupParse
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Prefs
import ru.plastinka.data.exportFileName
import ru.plastinka.data.parseBackup
import ru.plastinka.data.readBackupBytes
import ru.plastinka.data.restoreConfirmText
import ru.plastinka.data.Streak
import ru.plastinka.data.StatsView
import ru.plastinka.data.daysText
import ru.plastinka.data.flame
import ru.plastinka.data.formatLong
import ru.plastinka.data.formatShort
import ru.plastinka.data.shareText
import ru.plastinka.data.todayLocal
import ru.plastinka.datasync.DeviceSyncHolder
import ru.plastinka.datasync.SyncReason
import ru.plastinka.datasync.localText
import ru.plastinka.datasync.platformTitle
import ru.plastinka.datasync.shownStats
import ru.plastinka.playback.ListenTimeHolder

private val dayNames = listOf("Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс")

/**
 * Экран «Статистика» (YandexMusicTime): время по периодам, серия дней и
 * рекорд, неделя Пн–Вс, «Поделиться» и «Сбросить время». Живые секунды идут
 * раз в секунду, пока звук играет. [devices] — место под блок «Устройства»
 * (синхронизация между устройствами).
 */
@Composable
fun ListenStatsScreen(onBack: () -> Unit, devices: (@Composable ColumnScope.() -> Unit)? = { DevicesBlock() }) {
    val snapshot by ListenTimeHolder.state.collectAsStateWithLifecycle()
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    val counting = snapshot.sinceMs != null
    LaunchedEffect(counting) {
        now = SystemClock.elapsedRealtime()
        while (counting) {
            delay(1_000)
            now = SystemClock.elapsedRealtime()
        }
    }
    var confirmReset by remember { mutableStateOf(false) }
    // Разобранная копия ждёт подтверждения в диалоге; отмена её выбрасывает.
    var pendingRestore by remember { mutableStateOf<ListenStats?>(null) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val exportLauncher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) scope.launch { exportTo(context, uri) }
    }
    val restoreLauncher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            scope.launch {
                when (val parsed = readBackup(context, uri)) {
                    is BackupParse.Ok -> pendingRestore = parsed.stats
                    BackupParse.TooBig -> toast(context, "Файл больше 4 МБ: это не копия статистики")
                    BackupParse.NotOurs -> toast(
                        context,
                        "Файл не похож на копию статистики Plastinka. Текущие данные не изменены",
                    )
                    null -> {}
                }
            }
        }
    }
    val sync by DeviceSyncHolder.ui.collectAsStateWithLifecycle()
    // Открыли «Статистику»: обновить данные других устройств, если давно не обновляли.
    LaunchedEffect(Unit) { DeviceSyncHolder.request(SyncReason.OpenStats) }
    // Числа и серия — сумма устройств, когда синхронизация включена и другие устройства есть.
    val shown = remember(snapshot.rev, sync.others, Prefs.listenTime, Prefs.listenSync, Prefs.syncDeviceId) {
        shownStats(snapshot.stats, Prefs.listenTime, Prefs.listenSync, Prefs.syncDeviceId, sync.others)
    }

    SettingsPageScaffold("Статистика", onBack) {
        when {
            !Prefs.listenTime -> Note("Плагин YandexMusicTime выключен. Включите его в «Настройки → Плагины».")
            !snapshot.loaded -> Note("Загружаем статистику…")
            else -> {
                val data = snapshot.view(now, todayLocal(), shown)
                Column(
                    Modifier.padding(horizontal = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    PairRow(
                        { StatCard("Сегодня", formatLong(data.totals.day), it) },
                        { StatCard("За неделю", formatLong(data.totals.week), it) },
                    )
                    PairRow(
                        { StatCard("За месяц", formatLong(data.totals.month), it) },
                        { StatCard("За год", formatLong(data.totals.year), it) },
                    )
                    PairRow(
                        { StatCard("Всего", formatLong(data.totals.total), it) },
                        { StatCard("Эта сессия", formatLong(data.session), it) },
                    )
                    PairRow(
                        { StatCard("Прошлая сессия", formatLong(data.previous), it) },
                        {},
                    )
                    PairRow(
                        { StatCard("Серия дней подряд", daysText(data.streak), it, flameDays = data.streak) },
                        { StatCard("Рекорд", daysText(data.best), it, flameDays = data.best) },
                    )
                }
                Spacer(Modifier.height(20.dp))
                SectionTitle("Карта прослушиваний")
                Spacer(Modifier.height(12.dp))
                ListenHeatmapCard(shown.days, todayLocal())
                Spacer(Modifier.height(20.dp))
                SectionTitle("Эта неделя")
                Spacer(Modifier.height(12.dp))
                WeekCard(data)
                devices?.invoke(this)
                Spacer(Modifier.height(20.dp))
                Column(
                    Modifier.padding(horizontal = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    PairRow(
                        { Pill("Поделиться", it, kind = PillKind.Tonal, fillWidth = true, onClick = { share(context, data) }) },
                        { Pill("Скопировать", it, kind = PillKind.Tonal, fillWidth = true, onClick = { copyStats(context, data) }) },
                    )
                    Pill(
                        "Экспортировать",
                        kind = PillKind.Tonal,
                        fillWidth = true,
                        onClick = { launchPicker(context) { exportLauncher.launch(exportFileName(todayLocal())) } },
                    )
                    Pill(
                        "Восстановить из файла",
                        kind = PillKind.Tonal,
                        fillWidth = true,
                        onClick = {
                            launchPicker(context) {
                                restoreLauncher.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
                            }
                        },
                    )
                    Pill(
                        "Сбросить время",
                        kind = PillKind.Danger,
                        fillWidth = true,
                        onClick = { confirmReset = true },
                    )
                }
            }
        }
    }

    pendingRestore?.let { copy ->
        AlertDialog(
            onDismissRequest = { pendingRestore = null },
            containerColor = Pl.surface2,
            title = { PlText("Восстановить статистику из копии?", PlType.headline) },
            text = { PlText(restoreConfirmText(copy, todayLocal()), PlType.secondary, Pl.text2) },
            confirmButton = {
                TextButton(onClick = {
                    pendingRestore = null
                    if (ListenTimeHolder.restore(copy)) toast(context, "Статистика восстановлена")
                }) { PlText("Восстановить", PlType.secondaryStrong, Pl.accent) }
            },
            dismissButton = {
                TextButton(onClick = { pendingRestore = null }) {
                    PlText("Отмена", PlType.secondaryStrong, Pl.text2)
                }
            },
        )
    }

    if (confirmReset) {
        AlertDialog(
            onDismissRequest = { confirmReset = false },
            containerColor = Pl.surface2,
            title = { PlText("Сбросить время прослушивания?", PlType.headline) },
            text = {
                PlText(
                    "Время по дням и прошлая сессия обнулятся. Серия и рекорд останутся. Отменить нельзя.",
                    PlType.secondary,
                    Pl.text2,
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    confirmReset = false
                    ListenTimeHolder.resetTime()
                }) { PlText("Сбросить", PlType.secondaryStrong, Pl.error) }
            },
            dismissButton = {
                TextButton(onClick = { confirmReset = false }) {
                    PlText("Отмена", PlType.secondaryStrong, Pl.text2)
                }
            },
        )
    }
}

/**
 * Огонёк серии у аватарки: второй вход в «Статистику». Только когда плагин
 * включён и статистика прочитана; [onOpen] `null` — открывать некуда, огонька нет.
 * Серия та же, что на экране «Статистика» ([shownStats]); обновляется из потоков.
 */
@Composable
fun HeaderStreak(onOpen: (() -> Unit)?) {
    val snapshot by ListenTimeHolder.state.collectAsStateWithLifecycle()
    val sync by DeviceSyncHolder.ui.collectAsStateWithLifecycle()
    if (onOpen == null || !Prefs.listenTime || !Prefs.listenStreak || !snapshot.loaded) return
    val days = remember(snapshot.rev, sync.others, Prefs.listenSync, Prefs.syncDeviceId) {
        shownStats(snapshot.stats, true, Prefs.listenSync, Prefs.syncDeviceId, sync.others).streak.count
    }
    StreakChip(days, onOpen)
    Spacer(Modifier.width(8.dp))
}

/** «Таблетка» 36 dp: огонёк цвета серии и число дней; нулевая серия — серый огонёк. */
@Composable
fun StreakChip(days: Long, onClick: () -> Unit) {
    val c = flame(days).color
    val description = "Статистика, серия ${daysText(days)}"
    Row(
        Modifier
            .height(36.dp)
            .clip(CircleShape)
            .background(Pl.surface3, CircleShape)
            .clickable(onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = description }
            .padding(start = 10.dp, end = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PlIcon(R.drawable.ic_flame, 20.dp, Color(c.r, c.g, c.b))
        PlText(days.toString(), PlType.secondaryStrong, maxLines = 1)
    }
}

/** Пояснение вместо статистики (плагин выключен, файл читается). */
@Composable
private fun Note(text: String) {
    PlText(text, PlType.body, Pl.text2, Modifier.padding(horizontal = 20.dp))
}

/** Две карточки в ряд поровну; пустая вторая — просто пустое место. */
@Composable
private fun PairRow(first: @Composable (Modifier) -> Unit, second: @Composable (Modifier) -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        first(Modifier.weight(1f))
        second(Modifier.weight(1f))
    }
}

/** Карточка: подпись и значение; [flameDays] — огонёк серии слева от значения. */
@Composable
private fun StatCard(label: String, value: String, modifier: Modifier, flameDays: Long? = null) {
    val shape = RoundedCornerShape(20.dp)
    Column(
        modifier
            .clip(shape)
            .background(Pl.surface1, shape)
            .border(1.dp, Pl.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        PlText(label, PlType.secondary, Pl.text3)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (flameDays != null) {
                val c = flame(flameDays).color
                PlIcon(R.drawable.ic_flame, 22.dp, Color(c.r, c.g, c.b))
            }
            PlText(value, PlType.headline)
        }
    }
}

/** Неделя Пн–Вс: день, дата, полоска и время; сегодняшний день выделен, будущие приглушены. */
@Composable
private fun WeekCard(data: StatsView) {
    val shape = RoundedCornerShape(20.dp)
    val longest = data.week.days.maxOrNull() ?: 0L
    Column(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(Pl.surface1, shape)
            .border(1.dp, Pl.border, shape)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        for ((index, secs) in data.week.days.withIndex()) {
            val today = index == data.todayIndex
            val future = index > data.todayIndex
            val date = data.week.monday.plusDays(index.toLong())
            val textColor = when {
                future -> Pl.textDisabled
                today -> Pl.text
                else -> Pl.text2
            }
            val rowShape = RoundedCornerShape(14.dp)
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(rowShape)
                    .background(if (today) Pl.surface3 else Color.Transparent, rowShape)
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PlText(
                    dayNames.getOrElse(index) { "" },
                    if (today) PlType.secondaryStrong else PlType.secondary,
                    textColor,
                    Modifier.width(26.dp),
                )
                PlText(
                    String.format(java.util.Locale.ROOT, "%02d.%02d", date.dayOfMonth, date.monthValue),
                    PlType.caption,
                    Pl.text3,
                    Modifier.width(44.dp),
                )
                Box(Modifier.weight(1f).height(8.dp)) {
                    if (longest > 0 && secs > 0) {
                        val fraction = (secs.toDouble() / longest.toDouble()).toFloat().coerceIn(0.02f, 1f)
                        Box(
                            Modifier
                                .fillMaxWidth(fraction)
                                .height(8.dp)
                                .background(if (today) Pl.accent else Pl.accent.copy(alpha = 0.5f), CircleShape),
                        )
                    }
                }
                PlText(
                    formatShort(secs, false),
                    if (today) PlType.secondaryStrong else PlType.secondary,
                    textColor,
                    Modifier.width(64.dp),
                    textAlign = androidx.compose.ui.text.style.TextAlign.End,
                )
            }
        }
        Spacer(Modifier.height(6.dp))
        PlText(
            "Итого за неделю: ${formatShort(data.week.total, false)}",
            PlType.secondaryStrong,
            Pl.text,
            Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

private fun toast(context: Context, text: String) {
    Toast.makeText(context.applicationContext, text, Toast.LENGTH_SHORT).show()
}

/** Запуск системного выбора файла; нет приложения для выбора — сообщение, а не сбой. */
private fun launchPicker(context: Context, launch: () -> Unit) {
    try {
        launch()
    } catch (_: Exception) {
        toast(context, "На устройстве нет приложения для выбора файлов")
    }
}

/** «Скопировать»: тот же текст, что у «Поделиться», в буфер обмена. */
private fun copyStats(context: Context, data: StatsView) {
    val text = shareText(data.totals, data.week, Streak(data.streak, data.best))
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
    try {
        clipboard?.setPrimaryClip(ClipData.newPlainText("Статистика Plastinka", text)) ?: run {
            toast(context, "Не удалось скопировать")
            return
        }
    } catch (_: Exception) {
        toast(context, "Не удалось скопировать")
        return
    }
    toast(context, "Статистика скопирована")
}

/** Причина сбоя ввода-вывода по-русски; [writing] — запись или чтение. */
private fun ioReason(e: Exception, writing: Boolean): String = when {
    e is java.io.FileNotFoundException -> "папка или файл не найдены"
    e is SecurityException -> "нет доступа"
    e is java.io.IOException && e.message?.contains("ENOSPC") == true -> "нет места на устройстве"
    writing -> "ошибка записи"
    else -> "ошибка чтения"
}

private fun displayName(context: Context, uri: Uri): String? = try {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
        if (c.moveToFirst()) c.getString(0) else null
    }
} catch (_: Exception) {
    null
}

/** Запись копии в выбранный файл. Данные берутся в момент записи, только свои. */
private suspend fun exportTo(context: Context, uri: Uri) {
    val message = withContext(Dispatchers.IO) {
        val bytes = ListenTimeHolder.exportBytes()
            ?: return@withContext "Статистика ещё не загружена"
        try {
            // "wt": обрезать старое содержимое, иначе у части провайдеров останется «хвост».
            val out = context.contentResolver.openOutputStream(uri, "wt")
                ?: return@withContext "Не удалось сохранить копию: ошибка записи"
            out.use { it.write(bytes) }
            displayName(context, uri)?.let { "Копия сохранена: $it" } ?: "Копия сохранена"
        } catch (e: Exception) {
            "Не удалось сохранить копию: ${ioReason(e, true)}"
        }
    }
    toast(context, message)
}

/** Чтение и разбор выбранного файла. `null` — ошибка чтения, сообщение уже показано. */
private suspend fun readBackup(context: Context, uri: Uri): BackupParse? = withContext(Dispatchers.IO) {
    val bytes: ByteArray? = try {
        val stream = context.contentResolver.openInputStream(uri)
        if (stream == null) {
            withContext(Dispatchers.Main) { toast(context, "Не удалось прочитать файл: ошибка чтения") }
            return@withContext null
        }
        stream.use { readBackupBytes(it) }
    } catch (e: Exception) {
        withContext(Dispatchers.Main) { toast(context, "Не удалось прочитать файл: ${ioReason(e, false)}") }
        return@withContext null
    }
    parseBackup(bytes)
}

/** «Поделиться»: системное окно выбора с текстом статистики. */
private fun share(context: android.content.Context, data: StatsView) {
    val text = shareText(data.totals, data.week, Streak(data.streak, data.best))
    try {
        val send = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, text)
        }
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: Exception) {
        // Некому принять текст: приложение это не роняет.
    }
}

/**
 * Блок «Устройства»: это устройство и остальные из базы синхронизации. Только
 * если синхронизация включена и других устройств есть.
 */
@Composable
private fun ColumnScope.DevicesBlock() {
    val sync by DeviceSyncHolder.ui.collectAsStateWithLifecycle()
    val snapshot by ListenTimeHolder.state.collectAsStateWithLifecycle()
    if (!Prefs.listenTime || !Prefs.listenSync || sync.others.isEmpty()) return
    val today = todayLocal()
    Spacer(Modifier.height(20.dp))
    SectionTitle("Устройства")
    Spacer(Modifier.height(12.dp))
    val shape = RoundedCornerShape(20.dp)
    Column(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(Pl.surface1, shape)
            .border(1.dp, Pl.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val own = snapshot.stats.totals(today).total
        DeviceRow(Prefs.syncDeviceName, "${platformTitle("android")} · это устройство", own, null)
        for (device in sync.others) {
            DeviceRow(
                device.info.name,
                platformTitle(device.info.platform),
                device.stats.totals(today).total,
                localText(device.updated, "dd.MM HH:mm"),
            )
        }
    }
}

/** Строка устройства: имя и система слева, «всего» и время обновления справа. */
@Composable
private fun DeviceRow(name: String, caption: String, total: Long, updated: String?) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            PlText(name, PlType.bodyStrong, maxLines = 1)
            PlText(caption, PlType.secondary, Pl.text3)
        }
        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
            PlText("всего ${formatLong(total)}", PlType.secondary)
            if (updated != null) PlText("обновлено $updated", PlType.caption, Pl.text3)
        }
    }
}
