package ru.plastinka.ui

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.AccountInfo
import ru.plastinka.data.DeviceCode
import ru.plastinka.data.PlaylistCard
import ru.plastinka.data.Prefs
import ru.plastinka.data.WaveActivity
import ru.plastinka.data.WaveSettings
import ru.plastinka.data.YandexApi
import ru.plastinka.data.isGone
import ru.plastinka.data.listedTrack
import ru.plastinka.data.ownTrack
import ru.plastinka.data.restoreArtist
import ru.plastinka.data.restoreArtistTracks
import ru.plastinka.data.restoreSearch
import ru.plastinka.playback.LocalLikesHolder
import ru.plastinka.offline.OfflineGate
import ru.plastinka.offline.OfflineHolder
import ru.plastinka.offline.PassRecord
import ru.plastinka.playback.AuthEvents
import ru.plastinka.data.SearchKind
import ru.plastinka.data.Track
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

data class LoginUi(
    val phase: LoginPhase = LoginPhase.Idle,
    val code: DeviceCode? = null,
    val error: String? = null,
    /** Пометка над кодом («Вход больше не действует…»). */
    val notice: String? = null,
    /** Токен получен, но не сохранён: экран предлагает «Повторить» сохранение. */
    val retrySave: Boolean = false,
)

sealed interface LoginPhase {
    data object Idle : LoginPhase
    data object Requesting : LoginPhase
    data object Waiting : LoginPhase
    data object Done : LoginPhase
}

data class LibraryUi(
    val loading: Boolean = false,
    val tracks: List<Track> = emptyList(),
    val error: String? = null,
    val account: AccountInfo? = null,
    /** Идёт загрузка «Мне нравится» (отдельно от проверки аккаунта). */
    val likesLoading: Boolean = false,
    /** Список лайков загружен: только тогда его правят по изменениям сердец. */
    val likesLoaded: Boolean = false,
    /** Готовый текст ошибки «Мне нравится», только если показать нечего. */
    val likesError: String? = null,
)

/**
 * Разделы коллекции. `null` в списке — ещё не получен (строка хаба без числа).
 * Ошибка раздела хранится, только если показать нечего: прежний список не теряется.
 */
data class CollectionUi(
    val loading: Boolean = false,
    val playlists: List<ru.plastinka.data.PlaylistCard>? = null,
    val albums: List<ru.plastinka.data.AlbumCard>? = null,
    val artists: List<ru.plastinka.data.ArtistCard>? = null,
    /** Исполнители топа месяца для полки; `null` — не загружены или сбой (полки нет). */
    val top: List<ru.plastinka.data.TopArtist>? = null,
    /** Полки «Встречали в Моей волне», «Новые релизы», «Собираем для вас»: `null` — нет (полку не показываем). */
    val met: List<ru.plastinka.data.ArtistCard>? = null,
    val releases: List<ru.plastinka.data.AlbumCard>? = null,
    val personal: List<ru.plastinka.data.PlaylistCard>? = null,
    val playlistsError: String? = null,
    val albumsError: String? = null,
    val artistsError: String? = null,
)

/**
 * «Все треки» исполнителя: загруженные страницы по 100. `key` — исполнитель, чьи это
 * треки (чужой ключ экран не показывает). Ошибка первой страницы — `error`, ошибка
 * следующей — `moreFailed`: загруженное остаётся.
 */
data class ArtistTracksUi(
    val key: String? = null,
    val loading: Boolean = false,
    val loadingMore: Boolean = false,
    val loaded: Boolean = false,
    val items: List<ru.plastinka.data.Track> = emptyList(),
    val total: Int = 0,
    val nextPage: Int = 0,
    /** Сервис прислал пустую страницу: дальше грузить нечего. */
    val exhausted: Boolean = false,
    val error: String? = null,
    val moreFailed: Boolean = false,
) {
    val hasNext: Boolean get() = loaded && !exhausted && items.size < total
}

/** Страница «Топ месяца». `data == null` — ещё не получена; ошибка хранится, только если показать нечего. */
data class MonthTopUi(
    val loading: Boolean = false,
    val data: ru.plastinka.data.MonthTop? = null,
    val error: String? = null,
)

/**
 * Серверная история. `days == null` — ещё не получена. `error` — ошибка последнего запроса,
 * даже если старые дни есть (успех её сбрасывает); экран решает, как её показать.
 */
data class HistoryUi(
    val loading: Boolean = false,
    val days: List<ru.plastinka.data.HistoryDay>? = null,
    val error: String? = null,
)

/** Загруженное для ключа (плейлист, альбом, исполнитель): экран берёт данные, только если ключ его. */
data class Keyed<T>(
    val key: String? = null,
    val loading: Boolean = false,
    val data: T? = null,
    val error: String? = null,
)

/** Хранилище ключей Android не приняло токен (как `token_saved` на десктопе). */
private const val KEYSTORE_UNAVAILABLE =
    "Хранилище ключей Android недоступно. Без него Plastinka не запомнит вход. Перезапустите телефон и повторите."

/** Сообщение об ошибке поиска. */
private const val PLAY_ALBUM_FAILED = "Не удалось включить альбом. Проверьте соединение."
private const val PLAY_PLAYLIST_FAILED = "Не удалось включить плейлист. Проверьте соединение."
private const val PLAY_ARTIST_FAILED = "Не удалось включить исполнителя. Проверьте соединение."
private const val SEARCH_FAILED = "Не удалось выполнить поиск. Проверьте соединение."

/** Состояние одной вкладки поиска. */
data class SearchSlot(
    /** Идёт запрос первой страницы (или ждёт паузу ввода). */
    val loading: Boolean = false,
    val loadingMore: Boolean = false,
    /** Ошибка первой страницы. */
    val error: String? = null,
    /** Ошибка следующей страницы: список остаётся, внизу «Повторить». */
    val moreFailed: Boolean = false,
    val loaded: Boolean = false,
    val result: ru.plastinka.data.SearchResult = ru.plastinka.data.SearchResult(),
    val nextPage: Int = 0,
)

/** Следующая страница дописывается к списку без повторов (ключи элементов LazyColumn уникальны). */
internal fun ru.plastinka.data.SearchResult.append(next: ru.plastinka.data.SearchResult) = copy(
    // Трек из списка FckCensor или от гостя мог уже стоять на прежней странице.
    tracks = tracks + next.tracks.filter { added -> tracks.none { it.id == added.id } },
    albums = (albums + next.albums).distinctBy { it.id },
    artists = (artists + next.artists).distinctBy { it.id },
    playlists = (playlists + next.playlists).distinctBy { it.uid to it.kind },
    hasNext = next.hasNext,
    // Исправление запроса берётся с первой страницы и при догрузке не теряется.
    corrected = corrected ?: next.corrected,
)

/**
 * Загрузчик одного экрана с ключом. Уже загруженный ключ не перезапрашивается
 * (кроме `force`), смена ключа отменяет прежний запрос.
 */
class KeyedLoader<T>(
    private val scope: kotlinx.coroutines.CoroutineScope,
    private val failure: String,
) {
    private val _state = MutableStateFlow(Keyed<T>())
    val state: StateFlow<Keyed<T>> = _state
    private var job: Job? = null

    fun load(key: String, force: Boolean = false, block: suspend () -> T) {
        val cur = _state.value
        if (!force && cur.key == key && (cur.data != null || cur.loading)) return
        job?.cancel()
        _state.value = Keyed(key = key, loading = true, data = cur.data.takeIf { cur.key == key })
        job = scope.launch {
            _state.value = try {
                Keyed(key = key, data = block())
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                // Для несуществующего или недоступного объекта сервис отвечает ошибкой, не данными.
                Keyed(key = key, error = if (e is ru.plastinka.data.NotFoundException) "Не найдено" else failure)
            }
        }
    }

    fun reset() {
        job?.cancel()
        _state.value = Keyed()
    }
}

class AppViewModel(app: Application) : AndroidViewModel(app) {

    private val plastinka = app as PlastinkaApp

    private val _login = MutableStateFlow(LoginUi())

    /** Пометка экрана входа («Вход больше не действует…»): живёт, пока не войдём или не выйдем. */
    private val _loginNotice = MutableStateFlow<String?>(null)
    val login: StateFlow<LoginUi> = combine(_login, _loginNotice) { ui, notice -> ui.copy(notice = notice) }
        .stateIn(viewModelScope, SharingStarted.Eagerly, LoginUi())

    /** Полученный токен, который не удалось сохранить: только в памяти, до успеха или нового входа. */
    private var unsavedToken: String? = null

    private val _library = MutableStateFlow(LibraryUi())
    val library: StateFlow<LibraryUi> = _library

    /** Адрес аватара из Яндекс ID: только в памяти, на диск не пишется. `null` — аватара нет. */
    private val _avatarUrl = MutableStateFlow<String?>(null)
    val avatarUrl: StateFlow<String?> = _avatarUrl
    private var avatarJob: Job? = null

    private val _query = MutableStateFlow("")
    val query: StateFlow<String> = _query

    private var pollJob: Job? = null

    // Состояние, а не геттер: экран перерисовывается и при входе, и при выходе.
    private val _loggedIn = MutableStateFlow(plastinka.tokenStore.load() != null)
    val loggedInState: StateFlow<Boolean> = _loggedIn

    val loggedIn: Boolean get() = _loggedIn.value

    /** Выбранная вкладка поиска: сохраняется при смене запроса. */
    private val _searchTab = MutableStateFlow(SearchKind.All)
    val searchTab: StateFlow<SearchKind> = _searchTab

    /** Состояние каждой вкладки для текущего запроса; нет записи — вкладку ещё не открывали. */
    private val _searchSlots = MutableStateFlow<Map<SearchKind, SearchSlot>>(emptyMap())
    val searchSlots: StateFlow<Map<SearchKind, SearchSlot>> = _searchSlots

    private val searchJobs = mutableMapOf<SearchKind, Job>()

    /** Номер запроса: ответ с прежним номером (запрос уже сменился) отбрасывается. */
    private var searchGen = 0

    fun setQuery(text: String) {
        _query.value = text
        searchGen++
        searchJobs.values.forEach { it.cancel() }
        searchJobs.clear()
        _searchSlots.value = emptyMap()
        if (text.isBlank()) return
        runSearch(_searchTab.value, page = 0, debounce = true)
    }

    fun selectSearchTab(kind: SearchKind) {
        _searchTab.value = kind
        if (_query.value.isBlank()) return
        // Вкладку ещё не открывали или прошлый запрос не удался — запрашиваем (заново).
        val slot = _searchSlots.value[kind]
        if (slot == null || slot.error != null) runSearch(kind, page = 0, debounce = false)
    }

    /** «Повторить» после ошибки первой страницы. */
    fun retrySearch(kind: SearchKind) {
        if (_query.value.isBlank() || _searchSlots.value[kind]?.loading == true) return
        runSearch(kind, page = 0, debounce = false)
    }

    /** Следующая страница вкладки по типу: вызывается при прокрутке к концу списка. */
    fun loadMoreSearch(kind: SearchKind) {
        val slot = _searchSlots.value[kind] ?: return
        if (kind == SearchKind.All || !slot.loaded || slot.loading || slot.loadingMore) return
        if (!slot.result.hasNext) return
        runSearch(kind, page = slot.nextPage, debounce = false)
    }

    private fun updateSlot(kind: SearchKind, change: (SearchSlot) -> SearchSlot) {
        _searchSlots.value = _searchSlots.value + (kind to change(_searchSlots.value[kind] ?: SearchSlot()))
    }

    private fun runSearch(kind: SearchKind, page: Int, debounce: Boolean) {
        val text = _query.value.trim()
        if (text.isEmpty()) return
        val gen = searchGen
        searchJobs[kind]?.cancel()
        // Номера, которые уже на экране: гость не должен повторять их на следующих страницах.
        val shown = _searchSlots.value[kind]?.result?.takeIf { page > 0 }?.let { result ->
            when (kind) {
                SearchKind.Track -> result.tracks.map { it.id }
                SearchKind.Album -> result.albums.map { it.id }
                SearchKind.Artist -> result.artists.map { it.id }
                SearchKind.All, SearchKind.Playlist -> emptyList()
            }
        }.orEmpty().toSet()
        updateSlot(kind) {
            if (page == 0) SearchSlot(loading = true) else it.copy(loadingMore = true, moreFailed = false)
        }
        searchJobs[kind] = viewModelScope.launch {
            if (debounce) delay(350)
            val token = plastinka.tokenStore.load()
            if (token == null) {
                updateSlot(kind) { SearchSlot(error = SEARCH_FAILED) }
                return@launch
            }
            try {
                var fresh = plastinka.catalog.search(token, kind, text, page, shown)
                val list = plastinka.fckCensor.currentList()?.takeIf { page == 0 }
                if (list != null) {
                    val found = fresh
                    fresh = withContext(Dispatchers.Default) { list.restoreSearch(kind, text, found) }
                }
                if (gen != searchGen) return@launch
                updateSlot(kind) { old ->
                    val merged = if (page == 0) fresh else old.result.append(fresh)
                    SearchSlot(loaded = true, result = merged, nextPage = page + 1)
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                if (gen != searchGen) return@launch
                updateSlot(kind) { old ->
                    if (page == 0) SearchSlot(error = SEARCH_FAILED) else old.copy(loadingMore = false, moreFailed = true)
                }
            }
        }
    }

    /** Вход по коду устройства: запросить код и ждать подтверждения. */
    fun startLogin() {
        if (_login.value.phase == LoginPhase.Requesting) return
        pollJob?.cancel()
        unsavedToken = null
        _login.value = LoginUi(phase = LoginPhase.Requesting)
        viewModelScope.launch {
            try {
                val deviceId = deviceId()
                val code = plastinka.api.requestDeviceCode(deviceId)
                _login.value = LoginUi(phase = LoginPhase.Waiting, code = code)
                poll(code)
            } catch (e: Exception) {
                _login.value = LoginUi(error = e.message ?: "не удалось начать вход")
            }
        }
    }

    private suspend fun poll(code: DeviceCode) {
        val deadline = System.currentTimeMillis() + code.expiresInSeconds * 1000
        // Сетевые сбои — временны: приложение часто в фоне, пока пользователь
        // вводит код в браузере, и телефон может рвать сеть. Повторяем, как в
        // десктопном клиенте (RFC 8628). Отказ сервера — конец сразу.
        var failures = 0
        while (System.currentTimeMillis() < deadline) {
            delay(code.intervalSec * 1000)
            var token: String? = null
            try {
                token = plastinka.api.pollToken(code)
                if (token == null) failures = 0
            } catch (e: IllegalStateException) {
                _login.value = LoginUi(
                    phase = LoginPhase.Waiting,
                    code = code,
                    error = e.message,
                )
                return
            } catch (e: Exception) {
                failures++
                if (failures >= 6) {
                    _login.value = LoginUi(
                        phase = LoginPhase.Waiting,
                        code = code,
                        error = "нет соединения с сервером Яндекса. Проверьте сеть и повторите",
                    )
                    return
                }
            }
            // Сохранение вне try: его сбой не сетевой, опрос кода повторять незачем.
            if (token != null) {
                finishLogin(token)
                return
            }
        }
        _login.value = LoginUi(error = "код истёк, начните заново")
    }

    /** Токен получен: сохраняем в хранилище ключей; не вышло — экран с «Повторить», токен остаётся в памяти. */
    private suspend fun finishLogin(token: String) {
        // Новый вход: прежняя запись о проверке Плюса недействительна.
        OfflineGate.forget()
        val saved = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            plastinka.tokenStore.save(token)
        }
        if (!saved) {
            unsavedToken = token
            _login.value = LoginUi(error = KEYSTORE_UNAVAILABLE, retrySave = true)
            return
        }
        unsavedToken = null
        _loginNotice.value = null
        _loggedIn.value = true
        _login.value = LoginUi(phase = LoginPhase.Done)
        loadLibrary()
    }

    /** «Повторить» на экране «Не удалось сохранить вход»: то же сохранение того же токена. */
    fun retrySaveToken() {
        val token = unsavedToken ?: return
        viewModelScope.launch { finishLogin(token) }
    }

    private var waveJob: Job? = null
    private val _waveStarting = MutableStateFlow(false)
    val waveStarting: StateFlow<Boolean> = _waveStarting

    private val _waveError = MutableStateFlow<String?>(null)
    val waveError: StateFlow<String?> = _waveError

    init {
        // Сервис воспроизведения получил 401 от потока: токен не принят.
        viewModelScope.launch { AuthEvents.relogin.collect { relogin() } }
        // Режим без сети кончился: обновить аккаунт и списки (или показать экран подписки).
        viewModelScope.launch { OfflineGate.rechecked.collect { loadLibrary() } }
        viewModelScope.launch { QueueHolder.likedIds.collect(::syncLikedList) }
        // Местные сердца встают в «Мне нравится», когда известны список, файл и список FckCensor.
        viewModelScope.launch { LocalLikesHolder.likes.collect { insertLocalLikes() } }
        viewModelScope.launch { ru.plastinka.data.FckCensor.revision.collect { insertLocalLikes() } }
        viewModelScope.launch {
            _library.collect { lib ->
                val ready = lib.likesLoaded || (lib.account != null && ru.plastinka.playback.AccountHolder.offlineUid != null)
                LocalLikesHolder.listIds = if (ready) lib.tracks.map { it.id } else null
                if (ready) insertLocalLikes()
            }
        }
        // Трек добавлен в плейлист или плейлист создан из меню трека: коллекция и страница обновляются.
        viewModelScope.launch { PlaylistChanges.events.collect(::onPlaylistChanged) }
        // Ошибка запуска волны устаревает, когда пользователь включил другой список:
        // иначе вкладка «Волна» так и показывала бы её вместо играющего трека.
        viewModelScope.launch {
            var seen: List<Track>? = null
            ru.plastinka.playback.QueueHolder.state.collect { queue ->
                val fresh = seen != null && seen !== queue.tracks
                seen = queue.tracks
                if (fresh && !queue.isWave) _waveError.value = null
            }
        }
    }

    /** Номер запуска волны: результат прежнего запуска (его отменили сменой настроек) не применяется. */
    private var waveGen = 0

    /**
     * Запустить «Мою волну»: сессия rotor с выбранными настройками + первая порция в
     * очередь. `restart` — смена настроек: прежний запуск (если ещё идёт) отменяется.
     */
    @Suppress("UNUSED_PARAMETER") // контроллер берётся в момент вызова из PlayerHolder, не тот, что был при нажатии
    fun startWave(player: PlayerController?, restart: Boolean = false, seedTrack: Track? = null) {
        val token = plastinka.tokenStore.load() ?: return
        if (_waveStarting.value && !restart) return
        // «Моя волна по треку» — только для настоящего номера: у загруженного файла его нет.
        val trackSeed = seedTrack
            ?.takeIf { ru.plastinka.data.YandexApi.isNumericId(it.id) && !ownTrack(it.id) }?.let { "track:${it.id}" }
        waveJob?.cancel()
        val gen = ++waveGen
        _waveStarting.value = true
        _waveError.value = null
        val seeds = trackSeed?.let { listOf(it) } ?: Prefs.waveSettings.seeds()
        val title = if (trackSeed != null && seedTrack != null) waveByTrackTitle(seedTrack) else "Моя волна"
        waveJob = viewModelScope.launch {
            try {
                val batch = plastinka.api.startWave(token, seeds)
                if (batch.tracks.isEmpty()) throw IllegalStateException("волна прислала 0 треков")
                // Контроллер берём сейчас: за время запроса активность могла пересоздаться.
                // Нет живого контроллера — состояние волны и очередь не трогаем.
                val live = PlayerHolder.current?.takeIf { it.controller.isConnected }
                if (live == null) {
                    Diagnostics.event("волна: запуск без подключённого контроллера, очередь не меняется")
                } else {
                    ru.plastinka.playback.PlaybackService.waveStarted(
                        batch.session, batch.batchId, batch.from, trackSeed,
                    )
                    live.playQueue(batch.tracks, 0, title, isWave = true, waveSeed = trackSeed)
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                _waveError.value = "Волна не началась: ${e.message ?: "ошибка сети"}"
            } finally {
                if (gen == waveGen) _waveStarting.value = false
            }
        }
    }

    /**
     * Выбор в настройках волны (как на десктопе): сохраняется на устройстве, в аккаунт ничего
     * не пишется; любая смена сразу запускает новую волну. Тот же выбор — ничего не меняет, но волну
     * по треку заменяет обычной.
     */
    @Suppress("UNUSED_PARAMETER")
    fun changeWaveSettings(player: PlayerController?, next: WaveSettings) {
        if (next == Prefs.waveSettings && QueueHolder.state.value.waveSeed == null) return
        Prefs.changeWaveSettings(next)
        startWave(player, restart = true)
    }

    /** Занятия для настроек волны: не загрузились — раздел «Занятие» скрыт, остальное работает. */
    sealed interface WaveStations {
        data object Idle : WaveStations
        data object Loading : WaveStations
        data class Ready(val list: List<WaveActivity>) : WaveStations
        data object Failed : WaveStations
    }

    private val _waveStations = MutableStateFlow<WaveStations>(WaveStations.Idle)
    val waveStations: StateFlow<WaveStations> = _waveStations

    /** Список занятий: при показе экрана волны и снова, если прошлый запрос не удался. */
    fun loadWaveStations() {
        val token = plastinka.tokenStore.load() ?: return
        if (_waveStations.value is WaveStations.Loading || _waveStations.value is WaveStations.Ready) return
        _waveStations.value = WaveStations.Loading
        viewModelScope.launch {
            _waveStations.value = try {
                WaveStations.Ready(plastinka.api.waveActivities(token))
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                WaveStations.Failed
            }
        }
    }

    /**
     * «Не нравится» играющему треку волны: логика общая с кнопкой в системном плеере
     * ([TrackActions.dislikeCurrent]). Только при подтверждённой подписке.
     */
    fun dislikeWaveTrack(player: PlayerController?) {
        if (!QueueHolder.state.value.isWave) return
        ru.plastinka.playback.TrackActions.dislikeCurrent(plastinka, viewModelScope, player?.controller)
    }

    /** Кнопка Play у лучшего результата: трек — сам трек, остальное — его треки (у исполнителя популярные). */
    @Suppress("UNUSED_PARAMETER") // контроллер берётся после сетевых запросов из PlayerHolder
    fun playSearchBest(player: PlayerController?, best: ru.plastinka.data.SearchBest) {
        when (best) {
            is ru.plastinka.data.SearchBest.TrackHit ->
                PlayerHolder.current?.playQueue(listOf(best.track), 0, "Поиск")
            is ru.plastinka.data.SearchBest.AlbumHit -> playAlbum(best.card)
            is ru.plastinka.data.SearchBest.PlaylistHit -> playPlaylist(best.card)
            is ru.plastinka.data.SearchBest.ArtistHit -> playLoaded(PLAY_ARTIST_FAILED) { token ->
                val tracks = artistDetails(token, best.card.id).popular
                val ctx = ru.plastinka.data.HistoryContext.Artist(best.card.id, best.card.name)
                PlayerHolder.current?.playList(tracks, best.card.name, ctx)
            }
        }
    }

    /** Включить альбом с начала (кнопка Play на карточке и у лучшего результата). */
    fun playAlbum(card: ru.plastinka.data.AlbumCard) = playLoaded(PLAY_ALBUM_FAILED) { token ->
        val tracks = albumDetails(token, card.id).tracks
        val ctx = ru.plastinka.data.HistoryContext.Album(card.id, card.displayTitle)
        PlayerHolder.current?.playList(tracks, card.displayTitle, ctx)
    }

    /** Включить плейлист с начала (кнопка Play на карточке и у лучшего результата). */
    fun playPlaylist(card: ru.plastinka.data.PlaylistCard) = playLoaded(PLAY_PLAYLIST_FAILED) { token ->
        val tracks = plastinka.api.playlistTracks(token, card.uid, card.kind)
        val ctx = ru.plastinka.data.HistoryContext.Playlist(card.uid.toString(), card.kind.toString(), card.title)
        PlayerHolder.current?.playList(tracks, card.title, ctx)
    }

    /** Загрузка и запуск списка; сбой сети — сообщение [failure], очередь остаётся прежней. */
    private fun playLoaded(failure: String, action: suspend (String) -> Unit) {
        val token = plastinka.tokenStore.load() ?: return
        viewModelScope.launch {
            try {
                action(token)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                toast(failure)
            }
        }
    }

    private val _collection = MutableStateFlow(CollectionUi())
    val collection: StateFlow<CollectionUi> = _collection
    private var collectionJob: Job? = null

    /**
     * Плейлисты, альбомы и исполнители для хаба: три независимых запроса. Сбой
     * одного не трогает остальные и не стирает уже показанный список.
     */
    fun loadCollection() {
        val token = plastinka.tokenStore.load() ?: return
        val uid = _library.value.account?.uid ?: return
        collectionJob?.cancel()
        _collection.value = _collection.value.copy(loading = true)
        collectionJob = viewModelScope.launch {
            val api = plastinka.api
            val playlists = async { attempt { api.userPlaylists(token, uid) } }
            val albums = async { attempt { api.likedAlbums(token, uid) } }
            val artists = async { attempt { api.likedArtists(token, uid) } }
            // Полка топа необязательна: сбой её не показывает, остальное работает.
            val top = async { attempt { api.topArtists(token) } }
            // Остальные полки тоже необязательны.
            val met = async { attempt { api.metArtists(token) } }
            val releases = async { attempt { api.newReleases(token) } }
            val personal = async { attempt { api.personalShelf(token) } }
            val (pl, al, ar) = Triple(playlists.await(), albums.await(), artists.await())
            val tp = top.await()
            val (mt, rl, ps) = Triple(met.await(), releases.await(), personal.await())
            val old = _collection.value
            _collection.value = CollectionUi(
                loading = false,
                playlists = pl ?: old.playlists,
                albums = al ?: old.albums,
                artists = ar ?: old.artists,
                top = tp ?: old.top,
                met = mt ?: old.met,
                releases = rl ?: old.releases,
                personal = ps ?: old.personal,
                playlistsError = if (pl == null && old.playlists == null) "Не удалось загрузить плейлисты. Проверьте соединение." else null,
                albumsError = if (al == null && old.albums == null) "Не удалось загрузить альбомы. Проверьте соединение." else null,
                artistsError = if (ar == null && old.artists == null) "Не удалось загрузить исполнителей. Проверьте соединение." else null,
            )
        }
    }

    /** Исполнители, у которых запрос «Нравится» ещё идёт: повторные нажатия игнорируются. */
    private val artistLikeBusy = HashSet<String>()
    private var likedArtistsJob: Job? = null

    /** Список понравившихся исполнителей для сердца на экране исполнителя: грузим, если его ещё нет. */
    fun ensureLikedArtists() {
        if (_collection.value.artists != null || likedArtistsJob?.isActive == true) return
        val token = plastinka.tokenStore.load() ?: return
        val uid = _library.value.account?.uid ?: return
        likedArtistsJob = viewModelScope.launch {
            val list = attempt { plastinka.api.likedArtists(token, uid) } ?: return@launch
            // Пока шёл запрос, список мог прийти иначе (хаб или нажатие): тогда он главнее.
            if (_collection.value.artists == null) {
                _collection.value = _collection.value.copy(artists = list, artistsError = null)
            }
        }
    }

    /**
     * Сердце исполнителя: список «Исполнители» меняется сразу (новый — в начало, без дублей),
     * запрос уходит в фоне. Отказ — список как был и сообщение. Список не загружен —
     * ничего не делает (сердце тогда не показано). Запись в аккаунт — только по нажатию.
     */
    fun toggleArtistLike(card: ru.plastinka.data.ArtistCard) {
        val before = _collection.value.artists ?: return
        val token = plastinka.tokenStore.load() ?: return
        val uid = _library.value.account?.uid ?: return
        if (!artistLikeBusy.add(card.id)) return
        val wasLiked = before.any { it.id == card.id }
        val target = !wasLiked
        _collection.value = _collection.value.copy(
            artists = ru.plastinka.data.ArtistLikes.apply(before, card, target),
        )
        viewModelScope.launch {
            try {
                plastinka.api.setArtistLike(token, uid, card.id, target)
            } catch (e: kotlinx.coroutines.CancellationException) {
                rollbackArtistLike(before, card, wasLiked)
                throw e
            } catch (e: Exception) {
                rollbackArtistLike(before, card, wasLiked)
                if (e is YandexApi.UnauthorizedException) relogin()
                val what = if (target) "поставить" else "снять"
                val reason = when (e) {
                    is java.io.IOException -> "нет соединения с сервером"
                    is YandexApi.UnauthorizedException -> "вход больше не действует"
                    is YandexApi.HttpStatusException -> "сервер ответил ${e.code}"
                    else -> e.javaClass.simpleName
                }
                toast("Не удалось $what «Нравится»: $reason")
            } finally {
                artistLikeBusy.remove(card.id)
            }
        }
    }

    private fun rollbackArtistLike(before: List<ru.plastinka.data.ArtistCard>, card: ru.plastinka.data.ArtistCard, wasLiked: Boolean) {
        val current = _collection.value.artists ?: return
        _collection.value = _collection.value.copy(
            artists = ru.plastinka.data.ArtistLikes.rollback(current, before, card, wasLiked),
        )
    }

    private val _monthTop = MutableStateFlow(MonthTopUi())
    val monthTop: StateFlow<MonthTopUi> = _monthTop
    private var monthTopJob: Job? = null

    /**
     * Страница «Топ месяца». Без `force` не спрашивает заново, пока данные есть
     * или запрос идёт; «Повторить» идёт с `force`.
     */
    fun loadMonthTop(force: Boolean = false) {
        val token = plastinka.tokenStore.load() ?: return
        if (!force && (_monthTop.value.data != null || monthTopJob?.isActive == true)) return
        monthTopJob?.cancel()
        _monthTop.value = _monthTop.value.copy(loading = true)
        monthTopJob = viewModelScope.launch {
            val top = attempt { plastinka.api.monthTop(token) }
            val old = _monthTop.value
            _monthTop.value = MonthTopUi(
                loading = false,
                data = top ?: old.data,
                error = if (top == null && old.data == null) "Не удалось собрать топ. Проверьте соединение." else null,
            )
        }
    }

    private val _history = MutableStateFlow(HistoryUi())
    val history: StateFlow<HistoryUi> = _history
    private var historyJob: Job? = null

    /** Серверная история: независимый запрос, её сбой не трогает плейлисты, альбомы и исполнителей. */
    fun loadHistory() {
        val token = plastinka.tokenStore.load() ?: return
        // Журналы других устройств обновляются независимо от серверной истории.
        if (Prefs.historySync) ru.plastinka.datasync.HistorySyncHolder.requestFull()
        historyJob?.cancel()
        _history.value = _history.value.copy(loading = true)
        historyJob = viewModelScope.launch {
            var error: String? = null
            val days = try {
                plastinka.api.history(token)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                error = historyErrorText(e)
                null
            }
            _history.value = HistoryUi(loading = false, days = days ?: _history.value.days, error = error)
        }
    }

    private val _sharedTracks = MutableStateFlow<Map<String, Track>>(emptyMap())

    /** Модели треков из журналов других устройств: догружаются пачкой и держатся, пока работает приложение. */
    val sharedTracks: StateFlow<Map<String, Track>> = _sharedTracks
    private val requestedShared = HashSet<String>()

    /** Догружает модели треков, которых ещё не запрашивали; запрошенные (в том числе не найденные) повторно не просятся. */
    fun loadSharedTracks(ids: Collection<String>) {
        val token = plastinka.tokenStore.load() ?: return
        val missing = synchronized(requestedShared) {
            ids.distinct().filter { it !in _sharedTracks.value && requestedShared.add(it) }
        }
        if (missing.isEmpty()) return
        viewModelScope.launch {
            try {
                // Треки только из списка FckCensor берём из него: Яндекс их номеров не знает.
                val list = if (missing.any(::ownTrack)) plastinka.fckCensor.listOrNull() else null
                val found = plastinka.api.tracks(token, missing.filterNot(::ownTrack), placeholders = false) +
                    missing.filter(::ownTrack).mapNotNull { list?.listedTrack(it) }
                _sharedTracks.value = _sharedTracks.value + found.associateBy { it.id }
                android.util.Log.d("HistorySync", "модели: запрошено ${missing.size}, пришло ${found.size}")
            } catch (e: kotlinx.coroutines.CancellationException) {
                synchronized(requestedShared) { requestedShared.removeAll(missing.toSet()) }
                throw e
            } catch (e: Exception) {
                // Сеть не ответила: в следующий раз спросим снова.
                synchronized(requestedShared) { requestedShared.removeAll(missing.toSet()) }
                android.util.Log.d("HistorySync", "модели: ошибка ${e.javaClass.simpleName}")
            }
        }
    }

    /** Причина сбоя истории (одной фразой, без точки): сеть, код ответа или непонятный ответ. */
    private fun historyErrorText(e: Exception): String = when (e) {
        is java.io.IOException -> "Проверьте соединение"
        is YandexApi.UnauthorizedException -> "Вход больше не действует"
        is YandexApi.HttpStatusException -> "Сервер ответил ошибкой ${e.code}"
        else -> "Сервер прислал историю в непонятном виде"
    }

    /** Результат или `null` при ошибке сети и API (отмена пробрасывается). */
    private suspend fun <T> attempt(block: suspend () -> T): T? = try {
        block()
    } catch (e: kotlinx.coroutines.CancellationException) {
        throw e
    } catch (_: Exception) {
        null
    }

    /** Треки плейлиста, альбом и исполнитель: у каждого свой загрузчик с ключом. */
    val playlist = KeyedLoader<ru.plastinka.data.PlaylistDetails>(
        viewModelScope, "Не удалось загрузить плейлист. Проверьте соединение.",
    )
    val album = KeyedLoader<ru.plastinka.data.AlbumDetails>(
        viewModelScope, "Не удалось загрузить альбом. Проверьте соединение.",
    )
    val artist = KeyedLoader<ru.plastinka.data.ArtistDetails>(
        viewModelScope, "Не удалось загрузить исполнителя. Проверьте соединение.",
    )

    fun loadPlaylist(uid: Long, kind: Long, force: Boolean = false) {
        val token = plastinka.tokenStore.load() ?: return
        playlist.load("$uid:$kind", force) { plastinka.api.playlistDetails(token, uid, kind) }
    }

    fun loadAlbum(id: String, force: Boolean = false) {
        val token = plastinka.tokenStore.load() ?: return
        album.load(id, force) { albumDetails(token, id) }
    }

    /** Альбом Яндекса; если FckCensor знает его состав (`volumes`), то с составом из списка. */
    private suspend fun albumDetails(token: String, id: String): ru.plastinka.data.AlbumDetails {
        val found = try {
            plastinka.catalog.album(token, id)
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            if (!isGone(e)) throw e
            // Альбома в Яндексе нет: собираем из списка FckCensor.
            return plastinka.fckCensor.restoredAlbum(plastinka.api, token, id) ?: throw e
        }
        return plastinka.fckCensor.withAlbumVolumes(plastinka.api, token, found)
    }

    /** Страница исполнителя: Яндекс, скрытое по региону и удалённое, которое знает список. */
    private suspend fun artistDetails(token: String, id: String): ru.plastinka.data.ArtistDetails {
        val found = plastinka.catalog.artist(token, id)
        val list = plastinka.fckCensor.listOrNull() ?: return found
        return withContext(Dispatchers.Default) { list.restoreArtist(found) }
    }

    private suspend fun artistTracksPage(token: String, id: String, page: Int, known: Set<String>): ru.plastinka.data.ArtistTracksPage {
        val found = plastinka.catalog.artistTracks(token, id, page, known)
        val list = plastinka.fckCensor.listOrNull() ?: return found
        return withContext(Dispatchers.Default) { list.restoreArtistTracks(id, page, found) }
    }

    fun loadArtist(id: String, force: Boolean = false) {
        val token = plastinka.tokenStore.load() ?: return
        artist.load(id, force) { artistDetails(token, id) }
    }

    private val _artistTracks = MutableStateFlow(ArtistTracksUi())
    val artistTracks: StateFlow<ArtistTracksUi> = _artistTracks
    private var artistTracksJob: Job? = null

    /** Номер загрузки списка: ответ с прежним номером (исполнитель сменился) отбрасывается. */
    private var artistTracksGen = 0

    /** Первая страница «Всех треков». Тот же исполнитель, уже загруженный или грузящийся, не перезапрашивается. */
    fun loadArtistTracks(id: String, force: Boolean = false) {
        val token = plastinka.tokenStore.load() ?: return
        val cur = _artistTracks.value
        if (!force && cur.key == id && (cur.loaded || cur.loading)) return
        artistTracksJob?.cancel()
        val gen = ++artistTracksGen
        _artistTracks.value = ArtistTracksUi(key = id, loading = true)
        artistTracksJob = viewModelScope.launch {
            try {
                val page = artistTracksPage(token, id, 0, emptySet())
                if (gen != artistTracksGen) return@launch
                _artistTracks.value = ArtistTracksUi(
                    key = id,
                    loaded = true,
                    items = page.tracks,
                    total = page.total,
                    nextPage = 1,
                    exhausted = page.fetched == 0,
                )
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                if (gen != artistTracksGen) return@launch
                _artistTracks.value = ArtistTracksUi(
                    key = id,
                    error = if (e is ru.plastinka.data.NotFoundException) {
                        "Не найдено"
                    } else {
                        "Не удалось загрузить треки. Проверьте соединение."
                    },
                )
            }
        }
    }

    /**
     * Следующая страница: вызывается при прокрутке к концу и по «Повторить». Страница уже
     * грузится, список другого исполнителя или конец — ничего не делает.
     */
    fun loadMoreArtistTracks(id: String) {
        val token = plastinka.tokenStore.load() ?: return
        val cur = _artistTracks.value
        if (cur.key != id || !cur.hasNext || cur.loading || cur.loadingMore) return
        val gen = artistTracksGen
        val page = cur.nextPage
        _artistTracks.value = cur.copy(loadingMore = true, moreFailed = false)
        artistTracksJob = viewModelScope.launch {
            try {
                val next = artistTracksPage(token, id, page, cur.items.mapTo(HashSet()) { it.id })
                if (gen != artistTracksGen) return@launch
                val old = _artistTracks.value
                val known = old.items.mapTo(HashSet()) { it.id }
                _artistTracks.value = old.copy(
                    loadingMore = false,
                    items = old.items + next.tracks.filter { known.add(it.id) },
                    total = maxOf(old.total, next.total),
                    nextPage = page + 1,
                    exhausted = next.fetched == 0,
                )
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                if (gen != artistTracksGen) return@launch
                _artistTracks.value = _artistTracks.value.copy(loadingMore = false, moreFailed = true)
            }
        }
    }

    private var libraryJob: Job? = null

    /** Загружает библиотеку, только если её ещё нет и загрузка не идёт (например, не после поворота экрана). */
    fun ensureLibrary() {
        if (!loggedIn) return
        if (_library.value.account != null || libraryJob?.isActive == true) return
        loadLibrary()
    }

    /**
     * Сначала статус аккаунта: Плюс есть — главный экран открывается сразу, не дожидаясь
     * лайков. Ошибка статуса не считается подпиской (правило 2). Уже подтверждённый
     * аккаунт сбой сети не выбрасывает: `AccountHolder` очищается только при выходе,
     * отсутствии Плюса и повторном входе.
     */
    fun loadLibrary() {
        val token = plastinka.tokenStore.load() ?: return
        _library.value = _library.value.copy(loading = true, error = null)
        libraryJob?.cancel()
        libraryJob = viewModelScope.launch {
            val known = _library.value.account != null
            val status = try {
                plastinka.api.accountStatus(token)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                // Сети нет при запуске: годная запись о проверке открывает скачанное.
                val pass = if (e is java.io.IOException && !known) OfflineGate.pass() else null
                if (e is YandexApi.UnauthorizedException) {
                    relogin()
                } else if (pass != null) {
                    openOffline(pass)
                } else if (known) {
                    _library.value = _library.value.copy(loading = false)
                    toast("Не удалось обновить данные аккаунта. Проверьте соединение")
                } else {
                    _library.value = LibraryUi(loading = false, error = e.message ?: "ошибка загрузки")
                }
                return@launch
            }
            ru.plastinka.playback.ResumeGate.setPlus(status.hasPlus)
            OfflineGate.onStatus(status)
            if (!status.hasPlus) {
                ru.plastinka.playback.AccountHolder.clear()
                _library.value = LibraryUi(account = status)
                return@launch
            }
            // Сообщения о прослушивании разрешены только при подтверждённом Плюсе.
            ru.plastinka.playback.AccountHolder.allow(status.uid)
            loadAvatar(token)
            _library.value = _library.value.copy(
                loading = false,
                error = null,
                account = status,
                likesLoading = true,
                likesError = null,
            )
            fetchLikes(token, status.uid)
        }
        viewModelScope.launch { plastinka.fckCensor.refresh() }
    }

    /** Без сети (правило 2): только копии; список «Мне нравится» — из снимка на устройстве. */
    private suspend fun openOffline(pass: PassRecord) {
        ru.plastinka.playback.AccountHolder.allowOffline(pass.uid, pass.checkedAt)
        val tracks = OfflineHolder.likesSnapshot(pass.uid)
        // Снимок мог отстать от файла сердец: для треков из списка прав файл.
        val local = LocalLikesHolder.likes.value?.ids(pass.uid)?.toHashSet()
        QueueHolder.setLikes(tracks.map { it.id }.filterTo(HashSet()) { local == null || !ownTrack(it) || it in local })
        _library.value = LibraryUi(
            tracks = tracks,
            account = AccountInfo(pass.uid, pass.name, true),
        )
    }

    /** Добавляет в «Мне нравится» сердца, которые храним у себя (как `insert_local_likes` на ПК). */
    private fun insertLocalLikes() {
        val lib = _library.value
        val uid = lib.account?.uid ?: return
        if (!lib.likesLoaded && ru.plastinka.playback.AccountHolder.offlineUid == null) return
        val local = LocalLikesHolder.likes.value ?: return
        val list = plastinka.fckCensor.currentList()
        // Сердца ставятся и тем, что уже стоят в списке (из снимка без сети).
        val liked = local.ids(uid).toHashSet()
        val tracks = if (list == null) lib.tracks else local.insert(uid, lib.tracks, { it.id }, list::listedTrack)
        // Сначала сердца, потом список: иначе сверка с сердцами убрала бы только что вставленное.
        QueueHolder.addLikes(tracks.mapNotNullTo(HashSet()) { track -> track.id.takeIf { it in liked } })
        // Без сети список из снимка: снятое после него сердце не возвращаем.
        if (!lib.likesLoaded) tracks.filter { ownTrack(it.id) && it.id !in liked }.forEach { QueueHolder.removeLike(it.id) }
        if (tracks.size != lib.tracks.size) _library.value = _library.value.copy(tracks = tracks)
    }

    /** «Повторить» в «Мне нравится»: перезагружаются только лайки. */
    fun retryLikes() {
        val token = plastinka.tokenStore.load() ?: return
        val uid = _library.value.account?.uid ?: return
        if (libraryJob?.isActive == true) return
        _library.value = _library.value.copy(likesLoading = true, likesError = null)
        libraryJob = viewModelScope.launch { fetchLikes(token, uid) }
    }

    private suspend fun fetchLikes(token: String, uid: Long) {
        try {
            val ids = plastinka.api.likedIds(token, uid)
            val tracks = plastinka.api.tracks(token, ids)
            // Пока набор сердец заменяется, список не сверяем с ним (likesLoaded = false).
            _library.value = _library.value.copy(likesLoaded = false)
            QueueHolder.setLikes(ids.toSet())
            OfflineHolder.onLikesLoaded(tracks)
            _library.value = _library.value.copy(
                tracks = tracks,
                likesLoaded = true,
                likesLoading = false,
                likesError = null,
            )
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            if (e is YandexApi.UnauthorizedException) {
                relogin()
                return
            }
            // Список уже был — остаётся, ошибка только тостом; иначе экран покажет блок с «Повторить».
            val had = _library.value.tracks.isNotEmpty()
            _library.value = _library.value.copy(
                likesLoading = false,
                likesError = if (had) null else likesErrorText(e),
            )
            if (had) toast("Не удалось обновить «Мне нравится»")
        }
    }

    private fun likesErrorText(e: Exception): String =
        if (e is java.io.IOException) {
            "Нет соединения с сервером. Проверьте интернет и попробуйте ещё раз."
        } else {
            e.message?.takeIf { it.isNotBlank() } ?: "Неизвестная ошибка"
        }

    private fun toast(text: String) {
        android.widget.Toast.makeText(getApplication<PlastinkaApp>(), text, android.widget.Toast.LENGTH_SHORT).show()
    }

    /** Один запрос после подтверждения входа и Плюса; уже полученный адрес не перезапрашивается. */
    private fun loadAvatar(token: String) {
        if (_avatarUrl.value != null || avatarJob?.isActive == true) return
        avatarJob = viewModelScope.launch { _avatarUrl.value = plastinka.api.avatarUrl(token) }
    }

    fun logout() {
        // Копии, индекс, снимок и запись о Плюсе удаляются вместе с токеном.
        OfflineHolder.deleteEverything()
        plastinka.tokenStore.clear()
        ru.plastinka.playback.ResumeGate.forgetPlus()
        ru.plastinka.datasync.DeviceSyncHolder.onLogout()
        ru.plastinka.datasync.HistorySyncHolder.onLogout()
        resetSession(clearHistory = true)
        _loginNotice.value = null
    }

    /**
     * Токен не принят (401): как на десктопе, экран входа с пометкой и сразу запрос кода.
     * Токен из хранилища не удаляется: новый вход его перезапишет, а при перезапуске
     * приложение проверит его ещё раз. Не в аккаунте — ничего не делает.
     */
    fun relogin() {
        if (!_loggedIn.value) return
        OfflineGate.forget()
        resetSession(clearHistory = false)
        _loginNotice.value = "Вход больше не действует. Войдите заново."
        startLogin()
    }

    /** Общий сброс состояния аккаунта для выхода и повторного входа (очередь останавливает уход с главного экрана). */
    private fun resetSession(clearHistory: Boolean) {
        avatarJob?.cancel()
        _avatarUrl.value = null
        ru.plastinka.playback.AccountHolder.clear() // отложенные play-audio отменяются
        _loggedIn.value = false
        unsavedToken = null
        knownTracks.clear()
        removedLikes.clear()
        libraryJob?.cancel() // запоздавший ответ не должен вернуть аккаунт после выхода
        QueueHolder.set(emptyList(), -1, "")
        _library.value = LibraryUi()
        collectionJob?.cancel()
        likedArtistsJob?.cancel()
        historyJob?.cancel()
        monthTopJob?.cancel()
        _monthTop.value = MonthTopUi()
        _history.value = HistoryUi()
        if (clearHistory) {
            ru.plastinka.data.PlayLog.clear()
            _sharedTracks.value = emptyMap()
            synchronized(requestedShared) { requestedShared.clear() }
        }
        playlist.reset()
        album.reset()
        artist.reset()
        artistTracksJob?.cancel()
        artistTracksGen++
        _artistTracks.value = ArtistTracksUi()
        _collection.value = CollectionUi()
        _waveStations.value = WaveStations.Idle
        _login.value = LoginUi()
    }

    /** «Не нравится» из меню трека (запись в аккаунт по нажатию); играющему включается следующий. */
    fun dislikeTrack(track: Track) {
        ru.plastinka.playback.TrackActions.dislikeTrack(plastinka, viewModelScope, track, PlayerHolder.current?.controller)
    }

    /**
     * Плейлисты изменились: новый встаёт в начало списка коллекции, у прежнего растёт число треков;
     * открытая (или недавно открытая) страница этого плейлиста перечитывается в фоне.
     */
    private fun onPlaylistChanged(change: PlaylistChange) {
        val old = _collection.value
        val list = old.playlists
        if (list != null) {
            val updated = if (change.createdTitle != null) {
                if (list.any { it.uid == change.uid && it.kind == change.kind }) {
                    list
                } else {
                    listOf(PlaylistCard(change.uid, change.kind, change.createdTitle, null, 0)) + list
                }
            } else {
                list.map { if (it.uid == change.uid && it.kind == change.kind) it.copy(trackCount = it.trackCount + 1) else it }
            }
            _collection.value = old.copy(playlists = updated)
        }
        if (change.createdTitle == null && playlist.state.value.key == "${change.uid}:${change.kind}") {
            loadPlaylist(change.uid, change.kind, force = true)
        }
    }

    fun toggleLike(track: Track) {
        knownTracks[track.id] = track
        ru.plastinka.playback.TrackActions.toggleLike(plastinka, viewModelScope, track.id)
    }

    /** Треки, которые нажимали в приложении: из них строка встаёт в «Мне нравится», когда сердце поставлено. */
    private val knownTracks = HashMap<String, Track>()

    /** Строки, ушедшие из списка при снятии сердца: при откате возвращаются на то же место. */
    private val removedLikes = HashMap<String, Pair<Int, Track>>()

    /**
     * «Мне нравится» меняется сразу, как `edit_likes` на десктопе. Источник правды —
     * [QueueHolder.likedIds]: его меняют и приложение, и шторка. Ушёл id — строка исчезает,
     * добавился — трек встаёт в начало (откат ошибки — на прежнее место), если он известен
     * (из нажатия в приложении или из очереди); неизвестный появится при следующей загрузке.
     */
    private fun syncLikedList(ids: Set<String>) {
        val lib = _library.value
        if (!lib.likesLoaded) return
        var list = lib.tracks
        val gone = list.withIndex().filter { it.value.id !in ids }
        var changed = gone.isNotEmpty()
        if (changed) {
            gone.forEach { removedLikes[it.value.id] = it.index to it.value }
            list = list.filter { it.id in ids }
        }
        val have = list.mapTo(HashSet()) { it.id }
        for (id in ids) {
            if (id in have) continue
            val rolledBack = QueueHolder.consumeRollback(id)
            val old = removedLikes.remove(id)
            if (rolledBack && old != null) {
                list = list.toMutableList().also { it.add(old.first.coerceIn(0, it.size), old.second) }
                have.add(id)
                changed = true
                continue
            }
            val track = knownTracks[id] ?: old?.second
                ?: QueueHolder.state.value.tracks.firstOrNull { it.id == id }
                ?: continue
            list = listOf(track) + list
            have.add(id)
            changed = true
        }
        if (changed) _library.value = _library.value.copy(tracks = list)
    }

    private fun deviceId(): String {
        val prefs = getApplication<PlastinkaApp>()
            .getSharedPreferences("plastinka", android.content.Context.MODE_PRIVATE)
        var id = prefs.getString("device_id", null)
        if (id == null) {
            id = java.util.UUID.randomUUID().toString()
            prefs.edit().putString("device_id", id).apply()
        }
        return id
    }
}
