package ru.plastinka.ui

import ru.plastinka.download.platform.DownloadHolder
import ru.plastinka.playback.AccountHolder
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.R
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.TrackFilter
import ru.plastinka.offline.OfflineState
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

/** Вложенный экран коллекции: «Мне нравится». */
@Composable
fun LikesTab(library: LibraryUi, model: AppViewModel, player: PlayerController?, onBack: () -> Unit) {
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    val soundOn = player?.isPlaying?.collectAsStateWithLifecycle()?.value ?: false
    val currentId = queue.currentTrack()?.id
    val tracks = library.tracks
    // Запрос живёт, пока открыт экран; строки для поиска считаются один раз на список.
    var query by rememberSaveable { mutableStateOf("") }
    val haystacks = remember(tracks) { tracks.map(TrackFilter::haystack) }
    val found = remember(tracks, haystacks, query) {
        TrackFilter.matching(haystacks, query)?.mapNotNull { tracks.getOrNull(it) }
    }
    var storedOnly by rememberSaveable { mutableStateOf(false) }
    val storedIds = OfflineState.ids
    val hasStored = tracks.any { it.id in storedIds }
    val shown = (found ?: tracks).let { list ->
        if (storedOnly && hasStored) list.filter { it.id in storedIds } else list
    }

    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
        item { BackBar(onBack, DETAIL_BAR_HEIGHT) }
        item {
            TracksHeader(
                cover = { GradientHeart(HEADER_COVER, Radius.card, 52.dp, shadow = true) },
                kind = "Плейлист",
                title = "Мне нравится",
                totalMs = tracks.sumOf { it.durationMs ?: 0L },
                count = tracks.size,
                onPlay = { player?.playList(tracks, "Мне нравится", HistoryContext.Liked) },
                onShuffle = { player?.playList(tracks, "Мне нравится", HistoryContext.Liked, shuffle = true) },
                // Весь список «Мне нравится», а не результат поиска по нему (на ПК так же для ListKey::Liked).
                onDownload = downloadAllAction(tracks),
            )
        }
        if (tracks.isEmpty()) {
            item {
                if (library.loading || library.likesLoading) {
                    LoadingBox()
                } else if (library.likesError != null) {
                    EmptyState(R.drawable.ic_about, "Не удалось загрузить «Мне нравится»", library.likesError) {
                        PlButton("Повторить", kind = ButtonKind.Secondary, height = 44.dp, onClick = model::retryLikes)
                    }
                } else {
                    EmptyState(
                        R.drawable.ic_heart,
                        "В «Мне нравится» пока пусто",
                        "Отмечайте треки сердцем — они появятся здесь",
                    )
                }
            }
        } else {
            // «Слушать» и «Перемешать» в шапке работают по всему списку, как на десктопе.
            item(key = "search") {
                SearchField(query, { query = it }, placeholder = "Поиск трека")
                Spacer(Modifier.height(8.dp))
            }
            if (hasStored) {
                item(key = "stored") {
                    Segmented(
                        listOf("Все", "Только скачанные"),
                        if (storedOnly) 1 else 0,
                        { storedOnly = it == 1 },
                        Modifier.padding(start = PAGE_INSET, end = PAGE_INSET, bottom = 8.dp),
                    )
                }
            }
            if (shown.isEmpty()) {
                item(key = "nothing") {
                    EmptyState(
                        R.drawable.ic_search,
                        "Ничего не нашлось",
                        "В «Мне нравится» нет треков по запросу «${query.trim()}».",
                    ) {
                        PlButton("Сбросить поиск", kind = ButtonKind.Secondary, height = 44.dp, onClick = { query = "" })
                    }
                }
            }
            // Очередь при поиске — найденные треки; ключ — id трека, он уникален в списке.
            items(shown.size, key = { shown.getOrNull(it)?.id ?: it.toString() }) { index ->
                val playFromList = rememberListPlayer(player)
                shown.getOrNull(index)?.let { track ->
                    TrackRow(
                        track,
                        current = track.id == currentId,
                        soundOn = soundOn,
                        liked = liked.contains(track.id),
                        onClick = { playFromList(shown, index, "Мне нравится", HistoryContext.Liked) },
                        onLike = { model.toggleLike(track) },
                    )
                }
            }
        }
    }
}

/** Высота верхней панели у экранов-списков с обложкой в шапке. */
val DETAIL_BAR_HEIGHT = 56.dp

/** Сторона обложки в шапке списка. */
val HEADER_COVER = 120.dp

/** Тень обложки в шапке списка: 0 8 24, чёрный 35 %. */
@Composable
fun Modifier.coverShadow(radius: Dp): Modifier = shadow(
    12.dp,
    RoundedCornerShape(radius),
    clip = false,
    ambientColor = Color.Transparent,
    spotColor = Color.Black.copy(alpha = Pl.shadowAlpha(0.35f)),
)

/** Плитка с сердцем на градиенте акцента: от заливки к её нажатому тону под углом 160°. */
@Composable
fun GradientHeart(size: Dp, radius: Dp, icon: Dp, shadow: Boolean = false) {
    val from = Pl.accentFill
    val to = Pl.accentPressed
    Box(
        Modifier
            .size(size)
            .then(if (shadow) Modifier.coverShadow(radius) else Modifier)
            .clip(RoundedCornerShape(radius))
            .drawBehind {
                // Направление 160° как в CSS: вниз и чуть вправо; длина линии — до дальних углов.
                val direction = Offset(0.342f, 0.94f)
                val half = (this.size.width * direction.x + this.size.height * direction.y) / 2f
                drawRect(
                    Brush.linearGradient(
                        listOf(from, to),
                        start = center - direction * half,
                        end = center + direction * half,
                    ),
                )
            },
        contentAlignment = Alignment.Center,
    ) {
        PlIcon(R.drawable.ic_heart_filled, icon, Pl.onAccent)
    }
}

/** «15 ч 42 мин» / «51 мин». */
fun durationText(totalMs: Long): String {
    val minutesTotal = totalMs / 60_000
    val hours = minutesTotal / 60
    val minutes = minutesTotal % 60
    return if (hours > 0) "$hours ч $minutes мин" else "$minutes мин"
}

/**
 * Общая шапка списка треков («Мне нравится», альбом, плейлист, исполнитель), как на десктопе:
 * обложка слева, справа вид списка, название и подписи; ниже ряд кнопок и описание.
 */
@Composable
fun TracksHeader(
    cover: @Composable () -> Unit,
    /** Вид списка над названием: «Альбом», «Плейлист», «Исполнитель». */
    kind: String,
    title: String,
    totalMs: Long,
    count: Int,
    onPlay: () -> Unit,
    onShuffle: () -> Unit,
    /** Своя подпись вместо «N треков · длительность»; может содержать нажимаемые части. */
    subtitleContent: (@Composable () -> Unit)? = null,
    /** Кнопка в конце ряда (сердце исполнителя); видна и без треков. */
    action: (@Composable () -> Unit)? = null,
    /** «Сохранить всё файлами»; `null` — без неё (исполнитель, нет Плюса). */
    onDownload: (() -> Unit)? = null,
    /** Описание плейлиста под кнопками. */
    description: String? = null,
) {
    Column(Modifier.fillMaxWidth().padding(start = PAGE_INSET, end = PAGE_INSET, top = 4.dp, bottom = 14.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            cover()
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                PlText(kind, PlType.caption, Pl.text2, maxLines = 1)
                PlText(title, PlType.heading, maxLines = 3)
                if (subtitleContent != null) {
                    subtitleContent()
                } else if (count > 0) {
                    PlText(
                        "${tracksCount(count)} · ${durationText(totalMs)}",
                        PlType.secondary.copy(fontFeatureSettings = "tnum"),
                        Pl.text2,
                    )
                }
            }
        }
        if (count > 0 || action != null) {
            Spacer(Modifier.height(14.dp))
            HeaderActions(count > 0, onPlay, onShuffle, onDownload, action)
        }
        if (description != null) {
            Spacer(Modifier.height(10.dp))
            PlText(description, PlType.secondary, Pl.text2, maxLines = 3)
        }
    }
}

/** Ряд кнопок шапки: «Слушать» занимает остаток, рядом квадратные. Без треков ([playable]) — только [action]. */
@Composable
fun HeaderActions(
    playable: Boolean,
    onPlay: () -> Unit,
    onShuffle: () -> Unit,
    onDownload: (() -> Unit)? = null,
    action: (@Composable () -> Unit)? = null,
) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (playable) {
            PlButton("Слушать", Modifier.weight(1f), height = 44.dp, icon = R.drawable.ic_play_filled, onClick = onPlay)
            SquareButton(R.drawable.ic_shuffle, onShuffle, description = "Перемешать")
            if (onDownload != null) SquareButton(R.drawable.ic_download, onDownload, description = "Сохранить всё файлами")
        }
        action?.invoke()
    }
}

/** «Сохранить всё файлами» для списка: только с подтверждённым Плюсом (правило 2) и непустым списком. */
internal fun downloadAllAction(tracks: List<ru.plastinka.data.Track>): (() -> Unit)? =
    if (AccountHolder.uid != null && tracks.isNotEmpty()) ({ DownloadHolder.request(tracks) }) else null
