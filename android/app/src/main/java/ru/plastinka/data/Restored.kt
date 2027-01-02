package ru.plastinka.data

/*
 * Удалённое из каталога Яндекса, которое знает список FckCensor (как `src/plugins/restored.rs`).
 *
 * У части исполнителей удалены все треки. Список хранит их под своими номерами: от
 * [OWN_TRACKS] у треков, у альбомов тоже свои. Яндекс о таких номерах не знает, поэтому треки,
 * альбомы, страницу исполнителя и поиск дополняем сами. Звук — по прямой ссылке из хранилищ
 * списка, поэтому треки остаются `available = false`: без плагина они не играют.
 */

/** С этого номера идут треки, которых в Яндексе нет. */
private val OWN_TRACKS = 600_000_000_000_000uL

/** Сколько найденного в списке добавлять в поиск. */
private const val SEARCH_TRACKS = 10
private const val SEARCH_ALBUMS = 5
private const val SEARCH_ARTISTS = 3

/** Трек есть только в списке: Яндексу его номер слать нельзя. */
fun ownTrack(id: String): Boolean = id.toULongOrNull()?.let { it >= OWN_TRACKS } == true

private fun byArtist(artists: List<ArtistRef>, id: String) = artists.any { it.id == id }

/** Трек целиком из списка: нужны название, исполнители и звук. */
fun CensorList.listedTrack(id: String): Track? {
    val patch = tracks[id] ?: return null
    if (id !in urls) return null
    val albumId = trackAlbums[id]?.takeIf { it in albums }
    val album = albumId?.let(albums::get)
    return Track(
        id = id,
        sourceTitle = patch.title ?: return null,
        sourceArtists = patch.artists ?: return null,
        albumId = albumId,
        albumTitle = album?.title,
        durationMs = durations[id],
        available = false,
        sourceCoverUri = patch.coverUri ?: album?.coverUri,
        // У Яндекса текста точно нет: ищем сразу в запасных источниках.
        lyrics = LyricsHint(synced = false, text = false),
    )
}

/** Карточка альбома целиком из списка. Исполнителей может не быть: тогда берём их у первого трека. */
fun CensorList.listedAlbum(id: String): AlbumCard? {
    val patch = albums[id] ?: return null
    val artists = patch.artists
        ?: patch.volumes.firstNotNullOfOrNull { tracks[it]?.artists }
        ?: return null
    return AlbumCard(
        id = id,
        sourceTitle = patch.title ?: return null,
        version = null,
        year = patch.year,
        kind = if (patch.volumes.size == 1) AlbumKind.Single else AlbumKind.Album,
        sourceArtists = artists,
        sourceCoverUri = patch.coverUri,
        trackCount = patch.volumes.size,
    )
}

/** Треки исполнителя из списка: сначала популярные, дальше по номеру. */
fun CensorList.artistTracks(artist: String): List<Track> {
    val order = popular[artist].orEmpty().withIndex().associate { it.value to it.index }
    return tracks.asSequence()
        .filter { (_, patch) -> patch.artists?.let { byArtist(it, artist) } == true }
        .mapNotNull { (id, _) -> listedTrack(id) }
        .sortedWith(compareBy<Track>({ order[it.id] ?: Int.MAX_VALUE }, { it.id.length }, { it.id }))
        .toList()
}

/** Альбомы из списка, свежие первыми. */
fun CensorList.listedAlbums(): List<AlbumCard> =
    albums.keys
        .sortedWith(
            Comparator { a, b ->
                val byDate = compareValues(albums[b]?.released, albums[a]?.released)
                if (byDate != 0) byDate else a.compareTo(b)
            },
        )
        .mapNotNull(::listedAlbum)

/** Дополняет страницу исполнителя тем, что удалено из Яндекса. */
fun CensorList.restoreArtist(details: ArtistDetails): ArtistDetails {
    val id = details.card.id
    val known = details.popular.mapTo(HashSet()) { it.id }
    val addedTracks = artistTracks(id).filter { it.id !in known }
    val knownAlbums = details.albums.mapTo(HashSet()) { it.id }
    val addedAlbums = listedAlbums().filter { byArtist(it.sourceArtists, id) && it.id !in knownAlbums }
    var card = details.card
    if (addedTracks.isNotEmpty()) card = card.copy(tracksCount = (card.tracksCount ?: 0) + addedTracks.size)
    var albums = details.albums
    if (addedAlbums.isNotEmpty()) {
        card = card.copy(
            albumsCount = card.albumsCount + addedAlbums.size,
            coverUri = card.coverUri ?: addedAlbums.firstNotNullOfOrNull { it.sourceCoverUri },
        )
        // Сортировка устойчивая: порядок внутри года не меняется.
        albums = (albums + addedAlbums).sortedByDescending { it.year ?: Int.MIN_VALUE }
    }
    return details.copy(card = card, popular = details.popular + addedTracks, albums = albums)
}

/**
 * Дополняет «Все треки» исполнителя. Свои треки идут в конце первой страницы, а общее число
 * растёт на каждой: иначе догрузка встанет раньше.
 */
fun CensorList.restoreArtistTracks(artist: String, page: Int, found: ArtistTracksPage): ArtistTracksPage {
    val own = artistTracks(artist)
    if (own.isEmpty()) return found
    val total = found.total + own.size
    if (page != 0) return found.copy(total = total)
    val known = found.tracks.mapTo(HashSet()) { it.id }
    return found.copy(tracks = found.tracks + own.filter { it.id !in known }, total = total)
}

/** Ставит `add` в начало, без тех, кто уже найден. */
private fun <T> putFirst(items: List<T>, add: List<T>, id: (T) -> String): List<T> {
    val known = items.mapTo(HashSet()) { id(it) }
    return add.filter { id(it) !in known } + items
}

/** Дополняет первую страницу поиска. */
fun CensorList.restoreSearch(kind: SearchKind, text: String, result: SearchResult): SearchResult {
    val query = ExplicitMatch.normalize(text)
    val words = query.split(' ').filter { it.isNotEmpty() }
    if (words.isEmpty() || kind == SearchKind.Playlist) return result
    fun matches(title: String, artists: List<ArtistRef>): Boolean {
        val all = ExplicitMatch.normalize("$title ${artists.joinToString(", ") { it.name }}")
        return words.all { it in all }
    }
    // Сначала точное название, потом начало названия, потом остальное.
    fun rank(title: String): Int {
        val name = ExplicitMatch.normalize(title)
        return if (name == query) 0 else if (name.startsWith(query)) 1 else 2
    }
    fun foundTracks(): List<Track> = tracks.keys.asSequence()
        .mapNotNull(::listedTrack)
        .filter { matches(it.sourceTitle, it.sourceArtists) }
        .sortedWith(compareBy<Track>({ rank(it.sourceTitle) }, { it.id }))
        .take(SEARCH_TRACKS)
        .toList()

    fun foundAlbums(): List<AlbumCard> = listedAlbums()
        .filter { matches(it.sourceTitle, it.sourceArtists) }
        .sortedBy { rank(it.sourceTitle) }
        .take(SEARCH_ALBUMS)

    // Исполнители, чьи треки остались только в списке.
    fun foundArtists(): List<ArtistCard> {
        val wanted = tracks.asSequence()
            .filter { (id, _) -> ownTrack(id) }
            .flatMap { (_, patch) -> patch.artists.orEmpty().asSequence() }
            .filter { it.id != null && ExplicitMatch.normalize(it.name).startsWith(query) }
            .distinctBy { it.id }
            .sortedWith(compareBy<ArtistRef>({ rank(it.name) }, { it.id }))
            .take(SEARCH_ARTISTS)
            .toList()
        if (wanted.isEmpty()) return emptyList()
        val all = listedAlbums()
        return wanted.mapNotNull { artist ->
            val id = artist.id ?: return@mapNotNull null
            val own = all.filter { byArtist(it.sourceArtists, id) }
            ArtistCard(
                id = id,
                name = artist.name,
                coverUri = own.firstNotNullOfOrNull { it.sourceCoverUri },
                albumsCount = own.size,
                tracksCount = artistTracks(id).size,
            )
        }
    }

    return when (kind) {
        SearchKind.Track -> result.copy(tracks = putFirst(result.tracks, foundTracks()) { it.id })
        SearchKind.Album -> result.copy(albums = putFirst(result.albums, foundAlbums()) { it.id })
        SearchKind.Artist -> result.copy(artists = putFirst(result.artists, foundArtists()) { it.id })
        SearchKind.Playlist -> result
        SearchKind.All -> {
            val artists = foundArtists()
            // У Яндекса от исполнителя ничего не осталось, и лучшим он ставит тёзку. Ищут
            // скорее того, кого здесь вернули.
            val wanted = artists.firstOrNull { it.id in popular && ExplicitMatch.normalize(it.name) == query }
            val best = if (wanted != null && (result.best == null || result.best is SearchBest.ArtistHit)) {
                SearchBest.ArtistHit(wanted)
            } else {
                result.best
            }
            result.copy(
                best = best,
                tracks = putFirst(result.tracks, foundTracks()) { it.id },
                albums = putFirst(result.albums, foundAlbums()) { it.id },
                artists = putFirst(result.artists, artists) { it.id },
            )
        }
    }
}

/** Треки по номерам, в том же порядке: у Яндекса ([fetched]), а чего там нет — из списка. */
fun CensorList.inOrder(ids: List<String>, fetched: List<Track>): List<Track> {
    val byId = fetched.associateBy { it.id }
    return ids.mapNotNull { byId[it] ?: listedTrack(it) }
}
