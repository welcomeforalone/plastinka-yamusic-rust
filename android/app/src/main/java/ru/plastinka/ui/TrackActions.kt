package ru.plastinka.ui

import android.content.Context
import android.widget.Toast
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.PlastinkaApp
import ru.plastinka.R
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.FckCensor
import ru.plastinka.data.Prefs
import ru.plastinka.data.ReplaceOutcome
import ru.plastinka.data.Track
import ru.plastinka.data.TrackShare
import ru.plastinka.download.platform.DownloadHolder
import ru.plastinka.offline.OfflineHolder
import ru.plastinka.offline.OfflineState
import ru.plastinka.playback.AccountHolder
import ru.plastinka.playback.PlaybackService
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

/** Пункт меню про исполнителей трека: нет ссылок, одна страница сразу или лист выбора. */
internal sealed interface ArtistMenuEntry {
    data object None : ArtistMenuEntry

    class Single(val artist: ArtistRef, val route: CollectionRoute) : ArtistMenuEntry

    data object Many : ArtistMenuEntry
}

/** Как в ссылке на исполнителя в строке трека: один с номером — сразу страница, несколько — лист. */
internal fun artistMenuEntry(track: Track): ArtistMenuEntry {
    val linkable = linkableArtists(track)
    val only = linkable.singleOrNull()
    val route = only?.let(::artistRouteOf)
    return when {
        only != null && route != null -> ArtistMenuEntry.Single(only, route)
        linkable.isEmpty() -> ArtistMenuEntry.None
        else -> ArtistMenuEntry.Many
    }
}

/** Модель приложения для действий меню (лайк, «Не нравится», волна по треку); задаёт `MainScreen`. */
val LocalAppModel = staticCompositionLocalOf<AppViewModel?> { null }

/**
 * Открыть текст песни играющего трека на экране плеера; задаёт `MainScreen` (из списка — открывает
 * плеер) и сам плеер (текст поверх него). `null` — открыть нечем, текст покажет лист.
 */
val LocalOpenCurrentLyrics = staticCompositionLocalOf<(() -> Unit)?> { null }

private fun toastShort(context: Context, text: String) {
    Toast.makeText(context.applicationContext, text, Toast.LENGTH_SHORT).show()
}

/**
 * «Играть следующим» и «Добавить в конец очереди». Очереди нет — трек просто включается; ведомый
 * «Слушать вместе» очередью не управляет. Результат — короткий тост.
 */
private fun enqueueTrack(context: Context, track: Track, next: Boolean) {
    val result = PlaybackService.instance?.enqueue(track, next) ?: PlaybackService.EnqueueResult.NoQueue
    when (result) {
        PlaybackService.EnqueueResult.Done ->
            toastShort(context, if (next) "Сыграет следующим" else "Добавлено в конец очереди")
        PlaybackService.EnqueueResult.Slave -> toastShort(context, "Очередью управляет ведущее устройство")
        PlaybackService.EnqueueResult.NoQueue -> {
            val player = PlayerHolder.current
            if (player == null) {
                toastShort(context, "Плеер ещё не готов, попробуйте через секунду")
            } else {
                player.playQueue(listOf(track), 0, track.displayTitle, exact = true)
            }
        }
    }
}

/**
 * Кнопка «…» с нижним листом действий трека: есть у каждого трека, даже недоступного. Состав листа
 * считает [menuTiles] и [menuEntries]; здесь только показ и запуск действий. Читает настройки
 * плагинов, поэтому при смене переключателя лист перерисовывается сам.
 */
@Composable
fun TrackMoreButton(
    track: Track,
    modifier: Modifier = Modifier,
    iconSize: Dp = 22.dp,
    tint: Color = Pl.text2,
) {
    val openRoute = LocalOpenRoute.current
    val model = LocalAppModel.current
    val openCurrentLyrics = LocalOpenCurrentLyrics.current
    var open by remember { mutableStateOf(false) }
    var artists by remember { mutableStateOf(false) }
    var replacing by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf(false) }
    var playlists by remember { mutableStateOf(false) }
    var lyrics by remember { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    val context = LocalContext.current

    val perform: (MenuAction) -> Unit = { action ->
        when (action) {
            MenuAction.PlayNext -> enqueueTrack(context, track, next = true)
            MenuAction.AddToQueue -> enqueueTrack(context, track, next = false)
            MenuAction.WaveByTrack -> {
                toastShort(context, "Запускаем «Мою волну» по треку")
                model?.startWave(PlayerHolder.current, restart = true, seedTrack = track)
            }
            MenuAction.AddToPlaylist -> playlists = true
            MenuAction.SaveFile -> DownloadHolder.request(listOf(track))
            MenuAction.RemoveDownloaded -> OfflineHolder.remove(track.id)
            MenuAction.ShowLyrics -> {
                // Играющий трек — экран текста плеера; любой другой — лист с текстом.
                val playing = QueueHolder.state.value.currentTrack()?.id == track.id
                if (playing && openCurrentLyrics != null) openCurrentLyrics() else lyrics = true
            }
            MenuAction.GoAlbum -> albumRouteOf(track)?.let { route -> openRoute?.invoke(route) }
            MenuAction.GoArtist -> (artistMenuEntry(track) as? ArtistMenuEntry.Single)?.let { openRoute?.invoke(it.route) }
            MenuAction.GoArtists -> artists = true
            MenuAction.About -> about = true
            MenuAction.ReplaceWith -> replacing = true
            MenuAction.PickFile -> picking = true
            MenuAction.ClearReplacement -> {
                val fck = (context.applicationContext as? PlastinkaApp)?.fckCensor
                fck?.replaceAsync({ fck.clearReplacement(track.id) }) { outcome: ReplaceOutcome ->
                    Toast.makeText(context.applicationContext, outcome.message, Toast.LENGTH_LONG).show()
                }
            }
            MenuAction.Report -> openUrl(context, TrackShare.REPORT_URL)
        }
    }

    Box(
        modifier
            .size(40.dp)
            .clip(RoundedCornerShape(Radius.control))
            .clickable { open = true },
        contentAlignment = Alignment.Center,
    ) {
        PlIcon(R.drawable.ic_more, iconSize, tint)
    }
    if (open) {
        val input = MenuInput(
            track = track,
            canNavigate = openRoute != null,
            signedIn = AccountHolder.uid != null,
            queueable = isQueueable(track),
            fckCensor = Prefs.fckCensor,
            replacementLabel = FckCensor.current?.replacementLabel(track.id),
            stored = track.id in OfflineState.ids,
            playedOnly = track.id in OfflineState.playedOnly,
        )
        TrackMenuSheet(
            track = track,
            tiles = menuTiles(input),
            entries = menuEntries(input),
            tileRemoves = input.tileRemoves,
            onTile = { tile ->
                when (tile) {
                    MenuTile.Like -> model?.toggleLike(track)
                    MenuTile.Dislike -> model?.dislikeTrack(track)
                    MenuTile.Share -> sharing = true
                    MenuTile.Download ->
                        if (input.tileRemoves) OfflineHolder.remove(track.id) else OfflineHolder.request(track)
                }
            },
            onEntry = perform,
            onDismiss = { open = false },
        )
    }
    if (artists && openRoute != null) {
        ArtistsSheet(linkableArtists(track), onDismiss = { artists = false }) { route ->
            artists = false
            openRoute(route)
        }
    }
    if (replacing) ReplaceSheet(track, onDismiss = { replacing = false })
    if (picking) FilePickHost(track.id, onFinished = { picking = false })
    if (sharing) ShareSheet(track, onDismiss = { sharing = false })
    if (playlists) AddToPlaylistSheet(track, onDismiss = { playlists = false })
    if (lyrics) TrackLyricsSheet(track, onDismiss = { lyrics = false })
    if (about) AboutSheet(track, onDismiss = { about = false })
}

/** Группа строки меню: обычные действия, замены звука FckCensor, «Сообщить о проблеме». */
private fun menuGroup(action: MenuAction): Int = when (action) {
    MenuAction.ReplaceWith, MenuAction.PickFile, MenuAction.ClearReplacement -> 1
    MenuAction.Report -> 2
    else -> 0
}

/** Начинает ли [action] новую группу после [previous]: перед ней зазор, как разделитель на десктопе. */
internal fun startsMenuGroup(previous: MenuAction?, action: MenuAction): Boolean =
    previous != null && menuGroup(previous) != menuGroup(action)

/** Плитки, которые сами закрывают лист: «Нравится» остаётся открытым — можно переключать. */
private fun MenuTile.closesSheet(): Boolean = this != MenuTile.Like

private val MenuTile.caption: String
    get() = when (this) {
        MenuTile.Like -> "Нравится"
        MenuTile.Dislike -> "Не нравится"
        MenuTile.Share -> "Поделиться"
        MenuTile.Download -> "Скачать"
    }

/** Подпись плитки у скачанного трека: в две строки, чтобы влезть в ширину. */
private const val REMOVE_CAPTION = "Удалить из\nскачанного"

private val TILE_GAP = 8.dp
private val TILE_PAD = 3.dp

/**
 * Стиль подписей плиток при ширине ряда [width]: на узком экране и при крупном шрифте все подписи
 * вместе становятся мельче, чтобы ни одна не обрезалась.
 */
@Composable
private fun rememberTileStyle(tiles: List<MenuTile>, width: Dp): TextStyle {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val style = PlType.caption
    return remember(tiles, width, density, measurer) {
        val room = with(density) { ((width - TILE_GAP * (tiles.size - 1)) / tiles.size.coerceAtLeast(1) - TILE_PAD * 2).toPx() }
        val widest = tiles.maxOfOrNull { measurer.measure(it.caption, style, maxLines = 1).size.width } ?: 0
        if (widest <= room) style else style.copy(fontSize = style.fontSize * (room / widest).coerceIn(0.7f, 1f))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TrackMenuSheet(
    track: Track,
    tiles: List<MenuTile>,
    entries: List<MenuEntry>,
    tileRemoves: Boolean,
    onTile: (MenuTile) -> Unit,
    onEntry: (MenuAction) -> Unit,
    onDismiss: () -> Unit,
) {
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    val isLiked = liked.contains(track.id)
    // Лист не выше 90 % экрана: длинное меню (с FckCensor) прокручивается.
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.9f).dp
    PlBottomSheet(onDismiss) {
        Column(
            Modifier
                .fillMaxWidth()
                .heightIn(max = maxHeight)
                .verticalScroll(rememberScrollState())
                .padding(bottom = 6.dp),
        ) {
            // Шапка: обложка, название, исполнители.
            Row(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Cover(track.artUrl("100x100"), track.id, 48.dp, Radius.cover)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    PlText(track.displayTitle, PlType.bodyStrong, maxLines = 1)
                    PlText(track.artistNames, PlType.secondary, Pl.text2, maxLines = 1)
                }
            }
            // Ряд плиток одинаковой ширины.
            BoxWithConstraints(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
                val captions = rememberTileStyle(tiles, maxWidth)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(TILE_GAP)) {
                    for (tile in tiles) {
                        val (icon, color) = when (tile) {
                            MenuTile.Like ->
                                if (isLiked) R.drawable.ic_heart_filled to Pl.accentText else R.drawable.ic_heart to Pl.text
                            MenuTile.Dislike -> R.drawable.ic_dislike to Pl.text
                            MenuTile.Share -> R.drawable.ic_share to Pl.text
                            MenuTile.Download -> (if (tileRemoves) R.drawable.ic_close else R.drawable.ic_download) to Pl.text
                        }
                        Column(
                            Modifier
                                .weight(1f)
                                .height(68.dp)
                                .clip(RoundedCornerShape(Radius.card))
                                .background(Pl.tint(0.07f))
                                .clickable {
                                    onTile(tile)
                                    if (tile.closesSheet()) onDismiss()
                                }
                                .padding(horizontal = TILE_PAD),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.Center,
                        ) {
                            PlIcon(icon, 22.dp, color)
                            Spacer(Modifier.height(6.dp))
                            val removes = tile == MenuTile.Download && tileRemoves
                            PlText(
                                if (removes) REMOVE_CAPTION else tile.caption,
                                captions,
                                Pl.text,
                                maxLines = if (removes) 2 else 1,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
            }
            Spacer(Modifier.height(8.dp))
            var previous: MenuAction? = null
            for (entry in entries) {
                if (startsMenuGroup(previous, entry.action)) Spacer(Modifier.height(6.dp))
                previous = entry.action
                MenuRow(
                    icon = iconOf(entry.action),
                    title = entry.title,
                    chevron = entry.action == MenuAction.AddToPlaylist,
                ) {
                    onEntry(entry.action)
                    onDismiss()
                }
            }
        }
    }
}

@DrawableRes
private fun iconOf(action: MenuAction): Int = when (action) {
    MenuAction.PlayNext -> R.drawable.ic_list_start
    MenuAction.AddToQueue -> R.drawable.ic_list_end
    MenuAction.WaveByTrack -> R.drawable.ic_radio
    MenuAction.AddToPlaylist -> R.drawable.ic_list_plus
    MenuAction.SaveFile -> R.drawable.ic_download
    MenuAction.RemoveDownloaded -> R.drawable.ic_close
    MenuAction.ShowLyrics -> R.drawable.ic_lyrics
    MenuAction.GoAlbum -> R.drawable.ic_album
    MenuAction.GoArtist, MenuAction.GoArtists -> R.drawable.ic_artist
    MenuAction.About -> R.drawable.ic_about
    MenuAction.ReplaceWith -> R.drawable.ic_search
    MenuAction.PickFile -> R.drawable.ic_plus
    MenuAction.ClearReplacement -> R.drawable.ic_close
    MenuAction.Report -> R.drawable.ic_flag
}

// ----------------------------------------------------------------- Slopless

/**
 * Трек отмечен как ИИ (Slopless включён и данные об исполнителях получены).
 * Видимой строке нужны данные об исполнителях: запрос ставится в очередь при
 * показе. Выключенный плагин ничего не спрашивает и не помечает.
 */
@Composable
fun rememberIsAi(track: Track): Boolean {
    if (!Prefs.slopless) return false
    val slop = (LocalContext.current.applicationContext as? PlastinkaApp)?.slopless ?: return false
    val version by slop.version.collectAsStateWithLifecycle()
    LaunchedEffect(track.id) { slop.wantTracks(listOf(track)) }
    return version >= 0 && slop.isAi(track)
}

/** Компактная метка «ИИ». */
@Composable
fun AiTag(modifier: Modifier = Modifier, color: Color = Pl.text2) {
    val shape = RoundedCornerShape(4.dp)
    Box(
        modifier
            .height(16.dp)
            .border(1.dp, color.copy(alpha = 0.6f), shape)
            .padding(horizontal = 5.dp),
        contentAlignment = Alignment.Center,
    ) {
        PlText("ИИ", PlType.micro, color, maxLines = 1)
    }
}
