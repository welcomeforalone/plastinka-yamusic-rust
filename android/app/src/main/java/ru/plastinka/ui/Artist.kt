package ru.plastinka.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.data.AlbumCard
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.ArtistCard
import ru.plastinka.data.Prefs
import ru.plastinka.data.SlopLabel

/** Сколько популярных треков показываем (как на десктопе); «Слушать» и очередь берут весь список. */
private const val POPULAR_SHOWN = 5

/** Экран исполнителя: шапка, популярные треки и лента альбомов. */
@Composable
fun ArtistScreen(
    id: String,
    name: String,
    coverUri: String?,
    model: AppViewModel,
    player: PlayerController?,
    onBack: () -> Unit,
    onOpenAlbum: (AlbumCard) -> Unit,
    onOpenAllTracks: () -> Unit,
) {
    val loaded by model.artist.state.collectAsStateWithLifecycle()
    val playing = rememberPlayingState(player)
    LaunchedEffect(id) { model.loadArtist(id) }
    LaunchedEffect(id) { model.ensureLikedArtists() }
    val likedArtists by model.collection.collectAsStateWithLifecycle()

    val state = loaded.takeIf { it.key == id }
    val details = state?.data
    val shownName = details?.card?.name ?: name
    val source = ru.plastinka.data.HistoryContext.Artist(id, shownName)
    val popular = details?.popular.orEmpty()
    val albums = details?.albums.orEmpty()
    val aiArtist = rememberIsAiArtist(id)
    val stats = artistStatsText(details?.card, albums.size, details?.listeners)
    val coverUrl = (details?.card?.coverUri ?: coverUri)?.takeIf { it.contains("%%") }
        ?.let { "https://${it.replace("%%", "400x400")}" }
    val error = state?.error
    Box(Modifier.fillMaxSize()) {
        DetailGlow()
        Column(Modifier.fillMaxSize()) {
            BackBar(onBack, DETAIL_BAR_HEIGHT)
            LazyColumn(Modifier.fillMaxSize()) {
                item {
                    TracksHeader(
                        cover = { Cover(coverUrl, id, 116.dp, 58.dp, Modifier.coverShadow(58.dp)) },
                        title = shownName,
                        totalMs = 0L,
                        count = popular.size,
                        onPlay = { player?.playList(popular, shownName, source) },
                        onShuffle = { player?.playList(popular, shownName, source, shuffle = true) },
                        subtitleContent = {
                            Column {
                                if (stats.isNotEmpty()) {
                                    PlText(stats, PlType.secondary.copy(fontFeatureSettings = "tnum"), Pl.text2)
                                }
                                if (aiArtist) {
                                    Row(
                                        Modifier.padding(top = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        AiTag()
                                        PlText("по данным slopless.art", PlType.secondary, Pl.text2)
                                    }
                                }
                            }
                        },
                        // Пока список понравившихся исполнителей неизвестен, сердце не показываем.
                        titleAction = likedArtists.artists?.let { list ->
                            {
                                HeartButton(
                                    liked = list.any { it.id == id },
                                    onClick = {
                                        model.toggleArtistLike(
                                            details?.card ?: ArtistCard(id, shownName, coverUri, albums.size),
                                        )
                                    },
                                    size = 28.dp,
                                )
                            }
                        },
                    )
                }
                when {
                    error != null -> item { ErrorState(error) { model.loadArtist(id, force = true) } }
                    details == null -> item { LoadingBox() }
                    else -> {
                        if (popular.isEmpty() && albums.isEmpty()) {
                            item {
                                Centered {
                                    PlText("Пока ничего нет", PlType.bodyStrong, textAlign = TextAlign.Center)
                                }
                            }
                        }
                        if (popular.isNotEmpty()) {
                            item {
                                SectionHeader("Популярные треки", bottom = 4.dp, link = "Все треки", onAll = onOpenAllTracks)
                            }
                            trackItems(popular, playing, player, model, shownName, source, shown = POPULAR_SHOWN)
                        }
                        if (albums.isNotEmpty()) {
                            item { SectionHeader("Альбомы") }
                            item {
                                LazyRow(
                                    contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 20.dp),
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    items(albums, key = { it.id }) { card ->
                                        MediaTile(
                                            card.coverUrl("200x200"),
                                            card.id,
                                            card.displayTitle,
                                            albumCaption(card, withArtists = false),
                                            Modifier.width(140.dp),
                                            onClick = { onOpenAlbum(card) },
                                        )
                                    }
                                }
                                Spacer(Modifier.height(16.dp))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SectionHeader(text: String) {
    PlText(text, PlType.title, modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 8.dp))
}

/**
 * Исполнитель отмечен как ИИ (Slopless включён и ответ получен). Данные просим при показе;
 * экран перерисовывается, когда ответ пришёл (`version`).
 */
@Composable
private fun rememberIsAiArtist(id: String): Boolean {
    if (!Prefs.slopless) return false
    val slop = (LocalContext.current.applicationContext as? PlastinkaApp)?.slopless ?: return false
    val version by slop.version.collectAsStateWithLifecycle()
    LaunchedEffect(id) { slop.wantArtists(listOf(id)) }
    return version >= 0 && slop.artistLabel(id) == SlopLabel.Ai
}
