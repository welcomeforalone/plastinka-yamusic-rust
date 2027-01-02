package ru.plastinka.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.CopyName
import ru.plastinka.data.FckState
import ru.plastinka.data.Prefs
import ru.plastinka.data.SlopStatus
import ru.plastinka.data.Slopless
import ru.plastinka.data.Track
import ru.plastinka.datasync.DeviceSyncHolder
import ru.plastinka.datasync.SyncReason
import ru.plastinka.datasync.localText
import ru.plastinka.datasync.rowText
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

/** «Плагины»: FckCensor, Slopless, CopyTrackName, VibeColorizer, YandexMusicTime. FckCensor включён по умолчанию, остальные выключены. */
@Composable
fun PluginsScreen(onBack: () -> Unit, onOpenStats: () -> Unit = {}) {
    SettingsPageScaffold("Плагины", onBack) {
        SettingCards {
            FckCensorCard()
            SloplessCard()
            CopyNameCard()
            VibeCard()
            ListenTimeCard(onOpenStats)
        }
    }
}

// ----------------------------------------------------------------- VibeColorizer

@Composable
private fun VibeCard() {
    ToggleCard(
        title = "VibeColorizer",
        hint = "Цвет «Моей волны» и спектра под обложку играющего трека",
        checked = Prefs.vibeColorizer,
        onChange = Prefs::changeVibeColorizer,
    )
}

// ----------------------------------------------------------------- YandexMusicTime

@Composable
private fun ListenTimeCard(onOpenStats: () -> Unit) {
    ToggleCard(
        title = "YandexMusicTime",
        hint = "Время прослушивания по дням и серия дней подряд",
        checked = Prefs.listenTime,
        onChange = Prefs::changeListenTime,
        details = if (Prefs.listenTime) {
            { ListenTimeDetails(onOpenStats) }
        } else {
            null
        },
    )
}

@Composable
private fun ListenTimeDetails(onOpenStats: () -> Unit) {
    SubToggle(
        title = "Серия дней подряд",
        hint = "Огонёк с числом дней рядом с аватаркой. Пропущенный день обнуляет серию; " +
            "если скрыть огонёк, счёт не сбрасывается",
        checked = Prefs.listenStreak,
        onChange = Prefs::changeListenStreak,
    )
    SubToggle(
        title = "Пункт «Статистика» в меню",
        hint = "Строка в «Коллекции» с временем по периодам и серией",
        checked = Prefs.listenMenu,
        onChange = Prefs::changeListenMenu,
    )
    StatusRow(
        "Экран статистики",
        "Открывается и при скрытой строке в «Коллекции»",
        "Открыть",
        onAction = onOpenStats,
    )
    StatusRow(
        "Резервные копии",
        "Каждый день, последние 30 копий. Если файл статистики пропадёт или испортится, " +
            "Plastinka восстановит его сама",
    )
    SubToggle(
        title = "Синхронизировать между устройствами",
        hint = "Через ваш аккаунт Яндекса, тем же входом",
        checked = Prefs.listenSync,
        onChange = Prefs::changeListenSync,
    )
    if (Prefs.listenSync) {
        val sync by DeviceSyncHolder.ui.collectAsStateWithLifecycle()
        val synced = sync.syncedAt?.let { localText(it, "HH:mm") }
        // Длинная кнопка рядом с текстом не помещается — ставим под ним.
        StatusRow(
            "Состояние синхронизации",
            rowText(sync.busy, synced, sync.others.size, sync.error),
            if (sync.busy) null else "Синхронизировать",
            below = true,
        ) { DeviceSyncHolder.request(SyncReason.Button) }
    }
}

/** Строка состояния плагина в его карточке: текст и, если нужно, небольшая кнопка справа или ([below]) под ним. */
@Composable
private fun StatusRow(
    title: String,
    text: String,
    action: String? = null,
    below: Boolean = false,
    onAction: () -> Unit = {},
) {
    SubBlock {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) { SettingHead(title, text, PlType.bodyMedium) }
            if (action != null && !below) {
                Spacer(Modifier.width(12.dp))
                PlButton(action, kind = ButtonKind.OnCard, height = 36.dp, onClick = onAction)
            }
        }
        if (action != null && below) PlButton(action, kind = ButtonKind.OnCard, height = 36.dp, onClick = onAction)
    }
}

// ----------------------------------------------------------------- FckCensor

@Composable
private fun FckCensorCard() {
    ToggleCard(
        title = "FckCensor",
        hint = "Названия, обложки и звук без цензуры и удалённые из Яндекса треки: из списка FkCensorData, " +
            "explicit-версия из каталога Яндекса или ваш файл. Звук играет потоком",
        checked = Prefs.fckCensor,
        onChange = Prefs::changeFckCensor,
        details = if (Prefs.fckCensor) {
            { FckCensorDetails() }
        } else {
            null
        },
    )
}

@Composable
private fun FckCensorDetails() {
    val app = LocalContext.current.applicationContext as? PlastinkaApp
    val state by (app?.fckCensor?.state ?: remember { MutableStateFlow<FckState>(FckState.Off) })
        .collectAsStateWithLifecycle()
    when (val s = state) {
        FckState.Off, FckState.Loading -> StatusRow("Список", "Загружаем список…")
        is FckState.Ready -> StatusRow(
            "Список",
            if (s.count == 0) "Список загружен, замен в нём нет" else "Замен в списке: ${s.count}",
            "Обновить",
        ) { app?.fckCensor?.retry() }
        is FckState.Failed -> StatusRow(
            "Список не загружен",
            "${s.message.replaceFirstChar { it.uppercase() }}. Замены не действуют, пока список не получен",
            "Повторить",
        ) { app?.fckCensor?.retry() }
    }
    SubToggle(
        title = "Искать версию без цензуры",
        hint = "Если на Яндексе есть explicit-версия трека, играет она. " +
            "В поиск Яндекса уходят исполнитель и название трека",
        checked = Prefs.fckExplicit,
        onChange = Prefs::changeFckExplicit,
    )
    SubToggle(
        title = "Показывать скрытое в регионе",
        hint = "Поиск и страницы исполнителей дополняются запросом без входа: так видно то, что Яндекс " +
            "прячет по региону аккаунта. Текст поиска уходит в Яндекс второй раз, без токена",
        checked = Prefs.fckRegion,
        onChange = Prefs::changeFckRegion,
    )
    val replaced = app?.fckCensor?.replacementCount() ?: 0
    StatusRow(
        "Ручные замены",
        "$replaced ${replacementsWord(replaced)}. Меню трека «…» → «Заменить на…» или «Свой файл…»",
    )
    PlText(
        "Названия и обложки меняются сразу. Ручные замены действуют сразу, в том числе в очереди; " +
            "явно выбранный файл только читается и нигде не копируется. Звук из списка и explicit-версия " +
            "заменяются со следующего трека, играющий доиграет как есть.",
        PlType.caption,
        Pl.text3,
    )
}

// ----------------------------------------------------------------- Slopless

/** «1 замена / 2 замены / 5 замен» (без числа). */
private fun replacementsWord(n: Int): String {
    val mod100 = n % 100
    val mod10 = n % 10
    return when {
        mod100 in 11..14 -> "замен"
        mod10 == 1 -> "замена"
        mod10 in 2..4 -> "замены"
        else -> "замен"
    }
}

/** «1 исполнитель / 2 исполнителя / 5 исполнителей». */
private fun artistsCount(n: Int): String {
    val mod100 = n % 100
    val mod10 = n % 10
    val word = when {
        mod100 in 11..14 -> "исполнителей"
        mod10 == 1 -> "исполнитель"
        mod10 in 2..4 -> "исполнителя"
        else -> "исполнителей"
    }
    return "$n $word"
}

@Composable
private fun SloplessCard() {
    var askDislike by remember { mutableStateOf(false) }
    ToggleCard(
        title = "Slopless",
        hint = "Метки ИИ-исполнителей и ИИ-треков по базе slopless.art. " +
            "В сервис уходят только номера исполнителей, не ваш аккаунт",
        checked = Prefs.slopless,
        onChange = Prefs::changeSlopless,
        details = if (Prefs.slopless) {
            { SloplessDetails(onAskDislike = { askDislike = true }) }
        } else {
            null
        },
    )
    if (askDislike) {
        PlDialog(
            title = "Ставить «Не нравится» ИИ-трекам?",
            onDismiss = { askDislike = false },
            text = "Slopless будет отмечать пропущенные ИИ-треки как «Не нравится» в вашем аккаунте. " +
                "Это меняет рекомендации и видно на всех устройствах. Снять отметку можно в списке " +
                "«Не нравится» на сайте музыки.",
            confirm = "Разрешить",
            onConfirm = {
                askDislike = false
                Prefs.changeSlopDislike(true)
            },
        )
    }
}

@Composable
private fun SloplessDetails(onAskDislike: () -> Unit) {
    SubToggle(
        title = "Пропускать ИИ-треки",
        hint = "В очереди. Трек, включённый вручную, играет",
        checked = Prefs.slopAutoskip,
        onChange = Prefs::changeSlopAutoskip,
    )
    SubToggle(
        title = "Ставить «Не нравится»",
        hint = "Пропущенным ИИ-трекам. Это запись в ваш аккаунт: включается после подтверждения",
        checked = Prefs.slopDislike,
        onChange = { on -> if (on) onAskDislike() else Prefs.changeSlopDislike(false) },
    )
    val slop = (LocalContext.current.applicationContext as? PlastinkaApp)?.slopless
    val status by (slop?.status ?: remember { MutableStateFlow(SlopStatus()) })
        .collectAsStateWithLifecycle()
    val uri = LocalUriHandler.current
    val error = status.error
    StatusRow(
        "База",
        if (error != null) {
            "Не удалось получить данные: $error. Метки появятся, когда связь восстановится. " +
                "Проверено: ${artistsCount(status.known)}"
        } else {
            "Проверено: ${artistsCount(status.known)}"
        },
        "slopless.art",
    ) { uri.openUri(Slopless.SITE_URL) }
}

// ----------------------------------------------------------------- CopyTrackName

private val sampleTrack = Track(
    id = "0",
    sourceTitle = "Название",
    sourceArtists = listOf(ArtistRef(null, "Исполнитель")),
    albumId = null,
    albumTitle = "Альбом",
    durationMs = null,
    available = true,
    sourceCoverUri = null,
)

@Composable
private fun CopyNameCard() {
    ToggleCard(
        title = "CopyTrackName",
        hint = "Свой формат для «Поделиться» → «Скопировать название» в меню трека. Без плагина название копируется как «Исполнитель — Название»",
        checked = Prefs.copyName,
        onChange = Prefs::changeCopyName,
        details = if (Prefs.copyName) {
            { CopyFormat() }
        } else {
            null
        },
    )
}

@Composable
private fun CopyFormat() {
    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    val example = CopyName.format(Prefs.copyFormat, queue.currentTrack() ?: sampleTrack)
    SubBlock {
        PlText("Формат", PlType.bodyMedium)
        FormatField()
        PlText(
            "{artist} — исполнители, {title} — название, {album} — альбом. Сейчас: $example",
            PlType.secondary,
            Pl.text2,
        )
    }
}

/**
 * Поле формата. Пустое — формат по умолчанию (виден как подсказка). Пока
 * пользователь печатает, значение хранится как есть; когда поле теряет фокус,
 * пустое или из одних пробелов возвращается к формату по умолчанию.
 */
@Composable
private fun FormatField() {
    val focus = LocalFocusManager.current
    PlField(
        value = Prefs.copyFormat,
        onValueChange = Prefs::changeCopyFormat,
        placeholder = CopyName.DEFAULT_FORMAT,
        modifier = Modifier.onFocusChanged { state ->
            if (!state.isFocused && Prefs.copyFormat.isBlank()) {
                Prefs.changeCopyFormat(CopyName.DEFAULT_FORMAT)
            }
        },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
    )
}
