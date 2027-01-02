package ru.plastinka.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.data.AlbumCard
import ru.plastinka.data.YandexApi
import ru.plastinka.data.imageUrl

/** Экран альбома: шапка с исполнителем, «Слушать»/«Перемешать» и треки по порядку. */
@Composable
fun AlbumScreen(
    id: String,
    title: String,
    coverUri: String?,
    model: AppViewModel,
    player: PlayerController?,
    onBack: () -> Unit,
    onOpenRoute: (CollectionRoute) -> Unit,
) {
    val loaded by model.album.state.collectAsStateWithLifecycle()
    val playing = rememberPlayingState(player)
    LaunchedEffect(id) { model.loadAlbum(id) }

    val state = loaded.takeIf { it.key == id }
    val details = state?.data
    val tracks = details?.tracks.orEmpty()
    val card = details?.card
    val shownTitle = card?.displayTitle ?: title
    val source = ru.plastinka.data.HistoryContext.Album(id, shownTitle)
    val coverUrl = imageUrl(card?.coverUri ?: coverUri, "400x400")
    val error = state?.error
    Column(Modifier.fillMaxSize()) {
        BackBar(onBack, DETAIL_BAR_HEIGHT)
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
            item {
                TracksHeader(
                    cover = { Cover(coverUrl, id, HEADER_COVER, Radius.card, Modifier.coverShadow(Radius.card)) },
                    // «Сингл» и «Сборник» называются своим именем; в подписи ниже тип не повторяется.
                    kind = card?.kind?.title ?: "Альбом",
                    title = shownTitle,
                    totalMs = tracks.sumOf { it.durationMs ?: 0L },
                    count = tracks.size,
                    onPlay = { player?.playList(tracks, shownTitle, source) },
                    onShuffle = { player?.playList(tracks, shownTitle, source, shuffle = true) },
                    onDownload = downloadAllAction(tracks),
                    subtitleContent = card?.let { c ->
                        { AlbumSubtitle(c, tracks.size, tracks.sumOf { it.durationMs ?: 0L }, onOpenRoute) }
                    },
                )
            }
            when {
                error != null -> item { ErrorState(error) { model.loadAlbum(id, force = true) } }
                details == null -> item { LoadingBox() }
                tracks.isEmpty() -> item { EmptyState(icon = null, title = "В альбоме нет треков") }
                else -> trackItems(tracks, playing, player, model, shownTitle, source)
            }
        }
    }
}

/**
 * Две строки под названием: исполнители («secondaryStrong», нажимаются, если у кого-то есть id)
 * и «год · N треков · длительность». Один исполнитель с id открывается сразу,
 * несколько — через лист «Исполнители», как у строки трека.
 */
@Composable
private fun AlbumSubtitle(
    card: AlbumCard,
    count: Int,
    totalMs: Long,
    onOpenRoute: (CollectionRoute) -> Unit,
) {
    var sheet by remember { mutableStateOf(false) }
    val linkable = card.artists.filter { it.id?.let(YandexApi::isNumericId) == true }
    if (sheet) {
        ArtistsSheet(linkable, onDismiss = { sheet = false }) { route ->
            sheet = false
            onOpenRoute(route)
        }
    }
    Column {
        if (card.artists.isNotEmpty()) {
            PlText(
                card.artistNames,
                PlType.secondaryStrong,
                if (linkable.isNotEmpty()) Pl.text else Pl.text2,
                if (linkable.isEmpty()) {
                    Modifier
                } else {
                    Modifier.clickable {
                        val only = linkable.singleOrNull()?.let(::artistRouteOf)
                        if (only != null) onOpenRoute(only) else sheet = true
                    }
                },
                maxLines = 1,
            )
        }
        PlText(
            albumHeaderCaption(card.kind, card.year, count, totalMs, withKind = false),
            PlType.secondary.copy(fontFeatureSettings = "tnum"),
            Pl.text2,
            maxLines = 1,
        )
    }
}
