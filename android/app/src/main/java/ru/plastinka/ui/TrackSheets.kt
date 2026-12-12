package ru.plastinka.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.widget.Toast
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import ru.plastinka.PlastinkaApp
import ru.plastinka.R
import ru.plastinka.data.Lyrics
import ru.plastinka.data.LyricsException
import ru.plastinka.data.LyricsResult
import ru.plastinka.data.Prefs
import ru.plastinka.data.Track
import ru.plastinka.data.TrackDetails
import ru.plastinka.data.TrackShare

// ----------------------------------------------------------------- буфер обмена и отправка

/** Текст в буфер обмена; на Android 13 и новее подсказку о копировании показывает сама система. */
internal fun copyToClipboard(context: Context, label: String, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    try {
        clipboard.setPrimaryClip(ClipData.newPlainText(label, text))
    } catch (_: Exception) {
        Toast.makeText(context, "Не удалось скопировать", Toast.LENGTH_SHORT).show()
        return
    }
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
        Toast.makeText(context, "Скопировано", Toast.LENGTH_SHORT).show()
    }
}

/** Системное «Отправить…» с обычным текстом; нечем отправить — сообщение. */
internal fun sendText(context: Context, text: String) {
    try {
        val send = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, text)
        }
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: Exception) {
        Toast.makeText(context, "Не удалось открыть «Отправить»", Toast.LENGTH_SHORT).show()
    }
}

// ----------------------------------------------------------------- «Поделиться»

/**
 * Малый лист «Поделиться»: ссылка на трек, его название (формат CopyTrackName, а при выключенном
 * плагине «Исполнитель — Название») и системное «Отправить…». У трека без цифрового номера
 * (свой файл) ссылки нет, остаётся только название.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ShareSheet(track: Track, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val url = TrackShare.url(track)
    val message = TrackShare.sendText(track)
    PlBottomSheet(onDismiss) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 8.dp)) {
            PlText(
                "Поделиться",
                PlType.headline,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 12.dp),
                maxLines = 1,
            )
            if (url != null) {
                MenuRow(R.drawable.ic_external_link, "Скопировать ссылку") {
                    copyToClipboard(context, "Ссылка на трек", url)
                    onDismiss()
                }
            }
            MenuRow(R.drawable.ic_copy, "Скопировать название") {
                copyToClipboard(context, "Название трека", TrackShare.copyName(track, Prefs.copyName, Prefs.copyFormat))
                onDismiss()
            }
            if (message != null) {
                MenuRow(R.drawable.ic_share, "Отправить…") {
                    sendText(context, message)
                    onDismiss()
                }
            }
        }
    }
}

/** Строка меню и малых листов: значок и подпись, 52 dp. */
@Composable
internal fun MenuRow(icon: Int, title: String, chevron: Boolean = false, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PlIcon(icon, 22.dp, Pl.text)
        Spacer(Modifier.width(16.dp))
        PlText(title, PlType.body, modifier = Modifier.weight(1f), maxLines = 1)
        if (chevron) PlIcon(R.drawable.ic_chevron_right, 20.dp, Pl.text3)
    }
}

// ----------------------------------------------------------------- «Показать текст песни»

/** Что показывает лист с текстом чужого (не играющего) трека. */
private sealed interface TrackLyricsState {
    data object Loading : TrackLyricsState
    data class Loaded(val result: LyricsResult) : TrackLyricsState
    data class Failed(val message: String) : TrackLyricsState
}

/**
 * Текст для показа без синхронизации: обычный, а если есть только синхронный — его строки подряд
 * (метки времени не показываем, паузы — пустые строки).
 */
internal fun lyricsPlainText(lyrics: Lyrics): String =
    lyrics.plain?.takeIf { it.isNotBlank() }
        ?: lyrics.synced?.joinToString("\n") { it.text }.orEmpty()

/**
 * Лист с текстом песни любого трека (источники те же, что у экрана текста: Яндекс, LRCLib, Genius).
 * Простой текст без подсветки, прокручивается; «загрузка», «Текста нет», «Без слов» и ошибка с
 * «Повторить».
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TrackLyricsSheet(track: Track, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val app = context.applicationContext as? PlastinkaApp
    var attempt by remember { mutableIntStateOf(0) }
    var state by remember(track.id, attempt) {
        mutableStateOf<TrackLyricsState>(
            app?.lyrics?.cached(track.id)?.let { TrackLyricsState.Loaded(it) } ?: TrackLyricsState.Loading,
        )
    }
    LaunchedEffect(track.id, attempt) {
        if (state !is TrackLyricsState.Loading) return@LaunchedEffect
        if (app == null) {
            state = TrackLyricsState.Failed("Не удалось загрузить текст")
            return@LaunchedEffect
        }
        state = try {
            // Недоступный трек с копией: текст Яндекса берётся у копии, как на экране текста.
            val copyId = app.relink.playingCopy(track)?.id
            val hint = if (copyId != null) app.relink.copyTrack(copyId)?.lyrics else track.lyrics
            TrackLyricsState.Loaded(app.lyrics.load(track, copyId ?: track.id, hint))
        } catch (e: CancellationException) {
            throw e
        } catch (e: LyricsException) {
            TrackLyricsState.Failed(e.message ?: "Не удалось загрузить текст")
        }
    }
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.9f).dp
    PlBottomSheet(onDismiss) {
        Column(Modifier.fillMaxWidth().heightIn(max = maxHeight).navigationBarsPadding().padding(bottom = 8.dp)) {
            Column(
                Modifier.padding(start = 20.dp, end = 20.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                PlText(track.displayTitle, PlType.headline, maxLines = 1)
                PlText(track.artistNames, PlType.secondary, Pl.text2, maxLines = 1)
            }
            when (val ui = state) {
                TrackLyricsState.Loading -> LoadingBox()
                is TrackLyricsState.Failed -> ErrorState(ui.message) { attempt++ }
                is TrackLyricsState.Loaded -> when (val result = ui.result) {
                    is LyricsResult.Found -> Column(
                        Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        PlText(lyricsPlainText(result.lyrics), PlType.lyrics, Pl.text)
                        PlText("Текст: ${result.lyrics.source.title}", PlType.caption, Pl.text3)
                    }
                    LyricsResult.Instrumental -> LyricsNote("Без слов")
                    LyricsResult.Missing -> LyricsNote("Текста нет")
                }
            }
        }
    }
}

@Composable
private fun LyricsNote(text: String) {
    Box(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 40.dp), contentAlignment = Alignment.Center) {
        PlText(text, PlType.headline, Pl.text2)
    }
}

// ----------------------------------------------------------------- «О треке»

/**
 * Строки листа «О треке» (подпись и значение). Что неизвестно — строки нет; год, жанр и лейбл
 * появляются, когда пришёл ответ сервиса ([details]).
 */
internal fun aboutRows(track: Track, details: TrackDetails?): List<Pair<String, String>> = buildList {
    add("Название" to track.title.ifEmpty { "Без названия" })
    track.version?.let { add("Версия" to it) }
    track.artistNames.takeIf { it.isNotEmpty() }?.let { add("Исполнители" to it) }
    track.albumTitle?.takeIf { it.isNotBlank() }?.let { add("Альбом" to it) }
    details?.year?.let { add("Год" to it.toString()) }
    details?.genre?.let { add("Жанр" to it) }
    details?.label?.let { add("Лейбл" to it) }
    track.durationMs?.let { add("Длительность" to formatDuration(it)) }
    if (track.explicit) add("Содержание" to "Ненормативная лексика (E)")
    add("Номер трека" to track.id)
}

/** Лист «О треке»: сведения о треке; год, жанр и лейбл дозапрашиваются при открытии. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AboutSheet(track: Track, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val app = context.applicationContext as? PlastinkaApp
    var details by remember(track.id) { mutableStateOf<TrackDetails?>(null) }
    LaunchedEffect(track.id) {
        val token = app?.tokenStore?.load() ?: return@LaunchedEffect
        details = try {
            app.api.trackDetails(token, track.id)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Сведения необязательны: без них лист показывает то, что уже известно.
            null
        }
    }
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.9f).dp
    PlBottomSheet(onDismiss) {
        Column(
            Modifier
                .fillMaxWidth()
                .heightIn(max = maxHeight)
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(start = 20.dp, end = 20.dp, bottom = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            PlText("О треке", PlType.headline, maxLines = 1)
            for ((label, value) in aboutRows(track, details)) {
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    PlText(label, PlType.caption, Pl.text3)
                    PlText(value, PlType.body)
                }
            }
        }
    }
}
