package ru.plastinka.ui

import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.R
import ru.plastinka.data.AlbumCard
import ru.plastinka.data.ArtistCard
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.RecentItem
import ru.plastinka.data.mergeHistory
import ru.plastinka.data.recentItems
import ru.plastinka.data.PlaylistCard
import ru.plastinka.data.Prefs

/**
 * Маршруты внутри вкладки «Коллекция». Хаб — корень стека. Данные, нужные для
 * первого кадра (название, обложка), едут в самом маршруте.
 */
sealed interface CollectionRoute {
    data object Hub : CollectionRoute
    data object Liked : CollectionRoute
    data object Playlists : CollectionRoute
    data object Albums : CollectionRoute
    data object Artists : CollectionRoute
    data object History : CollectionRoute
    data object TopMonth : CollectionRoute

    /** Статистика плагина YandexMusicTime. */
    data object ListenStats : CollectionRoute
    data class Playlist(val uid: Long, val kind: Long, val title: String, val cover: String?) : CollectionRoute
    data class Album(val id: String, val title: String, val cover: String?) : CollectionRoute
    data class Artist(val id: String, val name: String, val cover: String?) : CollectionRoute

    /** «Все треки» исполнителя. */
    data class ArtistTracks(val id: String, val name: String) : CollectionRoute
}

private const val SEP = "\u0001"

private fun CollectionRoute.encode(): String = when (this) {
    CollectionRoute.Hub -> "H"
    CollectionRoute.Liked -> "L"
    CollectionRoute.Playlists -> "P"
    CollectionRoute.Albums -> "A"
    CollectionRoute.Artists -> "R"
    CollectionRoute.History -> "S"
    CollectionRoute.TopMonth -> "T"
    CollectionRoute.ListenStats -> "W"
    is CollectionRoute.Playlist -> listOf("p", uid, kind, title, cover.orEmpty()).joinToString(SEP)
    is CollectionRoute.Album -> listOf("a", id, title, cover.orEmpty()).joinToString(SEP)
    is CollectionRoute.Artist -> listOf("r", id, name, cover.orEmpty()).joinToString(SEP)
    is CollectionRoute.ArtistTracks -> listOf("t", id, name).joinToString(SEP)
}

private fun decodeRoute(text: String): CollectionRoute? {
    val p = text.split(SEP)
    return when (p.firstOrNull()) {
        "H" -> CollectionRoute.Hub
        "L" -> CollectionRoute.Liked
        "P" -> CollectionRoute.Playlists
        "A" -> CollectionRoute.Albums
        "R" -> CollectionRoute.Artists
        "S" -> CollectionRoute.History
        "T" -> CollectionRoute.TopMonth
        "W" -> CollectionRoute.ListenStats
        "p" -> CollectionRoute.Playlist(
            p.getOrNull(1)?.toLongOrNull() ?: return null,
            p.getOrNull(2)?.toLongOrNull() ?: return null,
            p.getOrNull(3) ?: return null,
            p.getOrNull(4)?.takeIf { it.isNotEmpty() },
        )
        "a" -> CollectionRoute.Album(
            p.getOrNull(1) ?: return null,
            p.getOrNull(2) ?: return null,
            p.getOrNull(3)?.takeIf { it.isNotEmpty() },
        )
        "r" -> CollectionRoute.Artist(
            p.getOrNull(1) ?: return null,
            p.getOrNull(2) ?: return null,
            p.getOrNull(3)?.takeIf { it.isNotEmpty() },
        )
        "t" -> CollectionRoute.ArtistTracks(
            p.getOrNull(1) ?: return null,
            p.getOrNull(2) ?: return null,
        )
        else -> null
    }
}

/** Ключ сохранённого состояния экрана: маршрут и его место в стеке (один маршрут может встретиться дважды). */
internal fun stateKey(position: Int, route: CollectionRoute): String = "$position:${route.encode()}"

/** Стек маршрутов переживает пересоздание активности: хранится списком строк. */
internal val StackSaver = Saver<List<CollectionRoute>, List<String>>(
    save = { stack -> stack.map { it.encode() } },
    restore = { saved ->
        saved.mapNotNull(::decodeRoute).ifEmpty { listOf(CollectionRoute.Hub) }
    },
)

/**
 * Вкладка «Коллекция»: хаб и вложенные экраны. Системная «назад» снимает
 * верхний маршрут; переключение вкладок стек не сбрасывает. Состояние
 * прокрутки каждого экрана хранится, пока маршрут в стеке.
 */
@Composable
fun CollectionTab(
    library: LibraryUi,
    model: AppViewModel,
    player: PlayerController?,
    onOpenSettings: () -> Unit,
    request: RouteRequest? = null,
    onRequestHandled: () -> Unit = {},
) {
    var stack by rememberSaveable(stateSaver = StackSaver) {
        mutableStateOf<List<CollectionRoute>>(listOf(CollectionRoute.Hub))
    }
    // Переход из плеера: маршрут ложится на стек один раз на запрос.
    LaunchedEffect(request?.seq) {
        request?.let {
            stack = pushRouteUnique(stack, it.route)
            onRequestHandled()
        }
    }
    val holder = rememberSaveableStateHolder()
    val push = { route: CollectionRoute -> stack = stack + route }
    val pop = {
        if (stack.size > 1) {
            stack.lastOrNull()?.let { holder.removeState(stateKey(stack.lastIndex, it)) }
            stack = stack.dropLast(1)
        }
    }
    BackHandler(enabled = stack.size > 1 && LocalTabActive.current) { pop() }

    val top = stack.lastOrNull() ?: CollectionRoute.Hub
    holder.SaveableStateProvider(stateKey(stack.lastIndex, top)) {
        PageAppear(stateKey(stack.lastIndex, top)) {
            when (top) {
                CollectionRoute.Hub -> CollectionHub(
                    library = library,
                    model = model,
                    player = player,
                    onOpenSettings = onOpenSettings,
                    onOpen = push,
                )
                CollectionRoute.Liked -> LikesTab(library, model, player, onBack = pop)
                CollectionRoute.Playlists -> PlaylistsScreen(
                    model = model,
                    onBack = pop,
                    onOpen = { card -> push(CollectionRoute.Playlist(card.uid, card.kind, card.title, card.coverUri)) },
                )
                is CollectionRoute.Playlist, is CollectionRoute.Album, is CollectionRoute.Artist,
                is CollectionRoute.ArtistTracks ->
                    DetailRouteScreen(top, model, player, onBack = pop, push = push, below = stack.getOrNull(stack.lastIndex - 1))
                CollectionRoute.Albums -> AlbumsScreen(
                    model = model,
                    onBack = pop,
                    onOpen = { card -> push(CollectionRoute.Album(card.id, card.displayTitle, card.coverUri)) },
                )
                CollectionRoute.History -> HistoryScreen(model, player, onBack = pop)
                CollectionRoute.ListenStats -> ListenStatsScreen(onBack = pop)
                CollectionRoute.TopMonth -> TopMonthScreen(
                    model = model,
                    player = player,
                    onBack = pop,
                    onOpenArtist = { top -> push(CollectionRoute.Artist(top.card.id, top.card.name, top.card.coverUri)) },
                )
                CollectionRoute.Artists -> ArtistsScreen(
                    model = model,
                    onBack = pop,
                    onAllTop = { push(CollectionRoute.TopMonth) },
                    onOpen = { card -> push(CollectionRoute.Artist(card.id, card.name, card.coverUri)) },
                )
            }
        }
    }
}

/** Экраны плейлиста, альбома и исполнителя: общие для «Коллекции» и «Поиска». */
@Composable
internal fun DetailRouteScreen(
    route: CollectionRoute,
    model: AppViewModel,
    player: PlayerController?,
    onBack: () -> Unit,
    push: (CollectionRoute) -> Unit,
    /** Маршрут прямо под этим в стеке: «Все треки» не кладут дубль страницы исполнителя. */
    below: CollectionRoute? = null,
) {
    when (route) {
        is CollectionRoute.Playlist -> PlaylistScreen(
            uid = route.uid,
            kind = route.kind,
            title = route.title,
            coverUri = route.cover,
            model = model,
            player = player,
            onBack = onBack,
        )
        is CollectionRoute.Album -> AlbumScreen(
            id = route.id,
            title = route.title,
            coverUri = route.cover,
            model = model,
            player = player,
            onBack = onBack,
            onOpenRoute = push,
        )
        is CollectionRoute.Artist -> ArtistScreen(
            id = route.id,
            name = route.name,
            coverUri = route.cover,
            model = model,
            player = player,
            onBack = onBack,
            onOpenAlbum = { card -> push(CollectionRoute.Album(card.id, card.displayTitle, card.coverUri)) },
            onOpenAllTracks = { push(CollectionRoute.ArtistTracks(route.id, route.name)) },
        )
        is CollectionRoute.ArtistTracks -> ArtistTracksScreen(
            id = route.id,
            name = route.name,
            model = model,
            player = player,
            onBack = onBack,
            onOpenArtist = {
                val artist = CollectionRoute.Artist(route.id, route.name, null)
                // Обычный путь «Исполнитель → Все треки»: страница уже под нами, просто назад.
                if (sameRouteTarget(below, artist)) onBack() else push(artist)
            },
        )
        else -> Unit
    }
}

@Composable
private fun CollectionHub(
    library: LibraryUi,
    model: AppViewModel,
    player: PlayerController?,
    onOpenSettings: () -> Unit,
    onOpen: (CollectionRoute) -> Unit,
) {
    val collection by model.collection.collectAsStateWithLifecycle()
    val history by model.history.collectAsStateWithLifecycle()
    val local by ru.plastinka.data.PlayLog.plays.collectAsStateWithLifecycle()
    // Данные обновляются при каждом входе на хаб; история — отдельным запросом.
    LaunchedEffect(Unit) {
        model.loadCollection()
        model.loadHistory()
    }
    val recent = remember(history.days, local, collection.playlists) {
        recentItems(mergeHistory(history.days.orEmpty(), local), collection.playlists.orEmpty())
    }

    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(top = 12.dp, bottom = 16.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 20.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PlText("Коллекция", PlType.display, modifier = Modifier.weight(1f))
            HeaderStreak { onOpen(CollectionRoute.ListenStats) }
            Avatar(36.dp, Modifier.clickable(onClick = onOpenSettings))
        }
        Spacer(Modifier.height(16.dp))
        LikedCard(
            count = library.tracks.size,
            onOpen = { onOpen(CollectionRoute.Liked) },
            onPlay = { player?.playList(library.tracks, "Мне нравится", HistoryContext.Liked) },
        )
        Spacer(Modifier.height(8.dp))
        HubRow(R.drawable.ic_playlist, "Плейлисты", collection.playlists?.size) {
            onOpen(CollectionRoute.Playlists)
        }
        HubRow(R.drawable.ic_album, "Альбомы", collection.albums?.size) { onOpen(CollectionRoute.Albums) }
        HubRow(R.drawable.ic_artist, "Исполнители", collection.artists?.size) {
            onOpen(CollectionRoute.Artists)
        }
        HubRow(R.drawable.ic_history, "История", null) { onOpen(CollectionRoute.History) }
        if (Prefs.listenTime && Prefs.listenMenu) {
            HubRow(R.drawable.ic_chart, "Статистика", null) { onOpen(CollectionRoute.ListenStats) }
        }
        val topArtists = collection.top.orEmpty()
        if (topArtists.isNotEmpty()) {
            Spacer(Modifier.height(12.dp))
            TopMonthShelf(
                topArtists,
                onAll = { onOpen(CollectionRoute.TopMonth) },
                onOpenArtist = { top -> onOpen(CollectionRoute.Artist(top.card.id, top.card.name, top.card.coverUri)) },
            )
        }
        if (recent.isNotEmpty()) {
            Spacer(Modifier.height(12.dp))
            PlText("Недавнее", PlType.title, modifier = Modifier.padding(horizontal = 20.dp))
            Spacer(Modifier.height(12.dp))
            RecentGrid(recent, onOpen)
        }
    }
}

@Composable
private fun LikedCard(count: Int, onOpen: () -> Unit, onPlay: () -> Unit) {
    val shape = RoundedCornerShape(20.dp)
    Box(Modifier.padding(horizontal = 16.dp)) {
        Row(
            Modifier
                .fillMaxWidth()
                .clip(shape)
                .background(Pl.surface1, shape)
                .border(1.dp, Pl.border, shape)
                .clickable(onClick = onOpen)
                .padding(start = 12.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GradientHeart(72.dp, 14.dp, 32.dp)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                PlText("Мне нравится", PlType.headline, maxLines = 1)
                PlText(tracksCount(count), PlType.secondary.copy(fontFeatureSettings = "tnum"), Pl.text2)
            }
            Spacer(Modifier.width(14.dp))
            PlayButton(44.dp, playing = false, onClick = onPlay)
        }
    }
}

/** Строка раздела: иконка, название, число справа (если есть) и шеврон. */
@Composable
private fun HubRow(@DrawableRes icon: Int, label: String, count: Int?, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(56.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PlIcon(icon, 22.dp, Pl.text2)
        Spacer(Modifier.width(14.dp))
        PlText(label, PlType.body, modifier = Modifier.weight(1f), maxLines = 1)
        if (count != null) {
            PlText(count.toString(), PlType.secondary.copy(fontFeatureSettings = "tnum"), Pl.text3)
            Spacer(Modifier.width(14.dp))
        }
        Chevron()
    }
}

/** Блок «Недавнее»: плитки в две колонки (поля 16, зазор 12). */
@Composable
private fun RecentGrid(items: List<RecentItem>, onOpen: (CollectionRoute) -> Unit) {
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        for (pair in items.chunked(2)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                for (item in pair) {
                    val ctx = item.context
                    val (title, seed, route) = when (ctx) {
                        is HistoryContext.Album ->
                            Triple(ctx.title, ctx.id, CollectionRoute.Album(ctx.id, ctx.title, item.coverUri))
                        is HistoryContext.Playlist -> {
                            val uid = ctx.uid.toLongOrNull()
                            val kind = ctx.kind.toLongOrNull()
                            Triple(
                                ctx.title, "${ctx.uid}:${ctx.kind}",
                                if (uid != null && kind != null) {
                                    CollectionRoute.Playlist(uid, kind, ctx.title, item.coverUri)
                                } else {
                                    null
                                },
                            )
                        }
                        else -> continue
                    }
                    MediaTile(
                        item.coverUri?.takeIf { it.contains("%%") }?.let { "https://${it.replace("%%", "300x300")}" },
                        seed, title, item.subtitle,
                        Modifier.weight(1f),
                        onClick = { route?.let(onOpen) },
                    )
                }
                // Нечётная плитка занимает одну колонку, вторая остаётся пустой.
                if (pair.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun PlaylistsScreen(model: AppViewModel, onBack: () -> Unit, onOpen: (PlaylistCard) -> Unit) {
    val collection by model.collection.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { if (collection.playlists == null && !collection.loading) model.loadCollection() }
    // Вкладка под полкой: свои («Вы собрали») или чужие («Вам понравились»).
    var likedTab by rememberSaveable { mutableStateOf(false) }

    Column(Modifier.fillMaxSize()) {
        BackBar(onBack)
        PlText("Плейлисты", PlType.display, modifier = Modifier.padding(horizontal = 20.dp))
        Spacer(Modifier.height(18.dp))
        val all = collection.playlists
        when {
            all == null && collection.playlistsError != null ->
                ErrorState(collection.playlistsError.orEmpty(), model::loadCollection)
            all == null -> LoadingBox()
            else -> {
                val own = remember(all) { all.filter { !it.liked } }
                val liked = remember(all) { all.filter { it.liked } }
                val shown = if (likedTab) liked else own
                LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
                    // «Собираем для вас»: подборки сервиса с описаниями; нет данных — полки нет.
                    item(key = "personal") {
                        val personal = collection.personal.orEmpty()
                        if (personal.isNotEmpty()) {
                            CardShelf("Собираем для вас", personal, columns = 2, rows = 2) { card, modifier ->
                                MediaTile(
                                    card.coverUrl("300x300"), "${card.uid}:${card.kind}", card.title, card.note,
                                    modifier, subtitleLines = 2, onClick = { onOpen(card) },
                                )
                            }
                            Spacer(Modifier.height(20.dp))
                        }
                    }
                    item(key = "tabs") {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 20.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Chip("Вы собрали · ${own.size}", selected = !likedTab, onClick = { likedTab = false })
                            Chip("Вам понравились · ${liked.size}", selected = likedTab, onClick = { likedTab = true })
                        }
                        Spacer(Modifier.height(8.dp))
                    }
                    if (shown.isEmpty()) {
                        item(key = "empty") {
                            EmptyNote(
                                if (likedTab) {
                                    "Отмечайте чужие плейлисты сердцем — они появятся здесь."
                                } else {
                                    "Своих плейлистов пока нет — создайте их в приложении сервиса."
                                },
                            )
                        }
                    } else {
                        items(shown.size, key = { index ->
                            shown.getOrNull(index)?.let { "${it.uid}:${it.kind}" } ?: index.toString()
                        }) { index ->
                            shown.getOrNull(index)?.let { card ->
                                MediaRow(
                                    card.coverUrl("100x100"), "${card.uid}:${card.kind}", 8.dp,
                                    card.title, playlistCaption(card).ifEmpty { null },
                                    onClick = { onOpen(card) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AlbumsScreen(model: AppViewModel, onBack: () -> Unit, onOpen: (AlbumCard) -> Unit) {
    val collection by model.collection.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { if (collection.albums == null && !collection.loading) model.loadCollection() }

    Column(Modifier.fillMaxSize()) {
        BackBar(onBack)
        PlText("Альбомы", PlType.display, modifier = Modifier.padding(horizontal = 20.dp))
        Spacer(Modifier.height(18.dp))
        val liked = collection.albums
        when {
            liked == null && collection.albumsError != null ->
                ErrorState(collection.albumsError.orEmpty(), model::loadCollection)
            liked == null -> LoadingBox()
            else -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
                // «Новые релизы»: на десктопе два ряда, здесь два ряда по две плитки.
                item(key = "releases") {
                    val releases = collection.releases.orEmpty()
                    if (releases.isNotEmpty()) {
                        CardShelf("Новые релизы", releases, columns = 2, rows = 2) { card, modifier ->
                            MediaTile(
                                card.coverUrl("300x300"), card.id, card.displayTitle, albumCaption(card, withArtists = true),
                                modifier, onClick = { onOpen(card) },
                            )
                        }
                        Spacer(Modifier.height(20.dp))
                    }
                }
                item(key = "title") {
                    ListTitle("Вам понравились")
                    Spacer(Modifier.height(12.dp))
                }
                if (liked.isEmpty()) {
                    item(key = "empty") { EmptyNote("Отмечайте альбомы сердцем — они появятся здесь.") }
                }
                // Две колонки, как плитки «Недавнее» в макете: поля 16, зазор 12.
                items(liked.chunked(2), key = { pair -> "a:${pair.firstOrNull()?.id}" }) { pair ->
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        for (card in pair) {
                            MediaTile(
                                card.coverUrl("300x300"), card.id, card.displayTitle, albumCaption(card, withArtists = true),
                                Modifier.weight(1f), onClick = { onOpen(card) },
                            )
                        }
                        if (pair.size == 1) Spacer(Modifier.weight(1f))
                    }
                }
            }
        }
    }
}

/** Пояснение пустого списка под заголовком. */
@Composable
private fun EmptyNote(text: String) {
    PlText(text, PlType.body, Pl.text2, Modifier.padding(horizontal = 20.dp, vertical = 12.dp))
}

@Composable
private fun ArtistsScreen(
    model: AppViewModel,
    onBack: () -> Unit,
    onAllTop: () -> Unit,
    onOpen: (ArtistCard) -> Unit,
) {
    val collection by model.collection.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { if (collection.artists == null && !collection.loading) model.loadCollection() }

    Column(Modifier.fillMaxSize()) {
        BackBar(onBack)
        PlText("Исполнители", PlType.display, modifier = Modifier.padding(horizontal = 20.dp))
        Spacer(Modifier.height(18.dp))
        val artists = collection.artists
        when {
            artists == null && collection.artistsError != null ->
                ErrorState(collection.artistsError.orEmpty(), model::loadCollection)
            artists == null -> LoadingBox()
            else -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
                // Полки сверху (топ, «Встречали в Моей волне») видны, даже если понравившихся нет.
                item(key = "top") {
                    val topArtists = collection.top.orEmpty()
                    if (topArtists.isNotEmpty()) {
                        TopMonthShelf(topArtists, onAll = onAllTop, onOpenArtist = { top -> onOpen(top.card) })
                        Spacer(Modifier.height(20.dp))
                    }
                }
                item(key = "met") {
                    val met = collection.met.orEmpty()
                    if (met.isNotEmpty()) {
                        CardShelf("Встречали в Моей волне", met, columns = 3, rows = 2) { card, modifier ->
                            ArtistTile(card, modifier, onClick = { onOpen(card) })
                        }
                        Spacer(Modifier.height(20.dp))
                    }
                }
                item(key = "title") {
                    ListTitle("Вам понравились")
                    Spacer(Modifier.height(4.dp))
                }
                if (artists.isEmpty()) {
                    item(key = "empty") { EmptyNote("Отмечайте исполнителей сердцем — они появятся здесь.") }
                }
                items(artists.size, key = { index -> artists.getOrNull(index)?.id ?: index.toString() }) { index ->
                    artists.getOrNull(index)?.let { card ->
                        MediaRow(
                            card.coverUrl("100x100"), card.id, 24.dp, card.name, artistNote(card),
                            onClick = { onOpen(card) },
                        )
                    }
                }
            }
        }
    }
}
