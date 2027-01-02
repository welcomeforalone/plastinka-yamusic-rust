package ru.plastinka.data

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.json.put
import ru.plastinka.offline.LIKES_LIMITS
import ru.plastinka.offline.LIKES_LIMIT_DEFAULT
import ru.plastinka.offline.PLAYED_LIMITS
import ru.plastinka.offline.PLAYED_LIMIT_DEFAULT
import ru.plastinka.offline.SPACE_LIMITS_GB
import ru.plastinka.offline.SPACE_LIMIT_DEFAULT_GB
import ru.plastinka.playback.EqControl
import ru.plastinka.playback.Normalizer
import ru.plastinka.playback.SpectrumHub

/**
 * Качество звука. Ключи и значения запроса те же, что на десктопе
 * (src/api/stream.rs). HE-AAC не просим: декодер читает только AAC-LC.
 */
enum class AudioQuality(
    val key: String,
    val title: String,
    val hint: String,
    /** Параметр `quality` запроса `get-file-info`. */
    val level: String,
    /** Параметр `codecs` запроса `get-file-info`. */
    val codecs: String,
) {
    Lossless(
        "lossless",
        "Превосходное",
        "Музыка в lossless и других высококачественных форматах для быстрого интернета и хорошей акустики",
        "lossless",
        "flac,flac-mp4,aac-mp4,aac,mp3",
    ),
    Normal(
        "normal",
        "Оптимальное",
        "Сбалансированный звук для большинства устройств",
        "nq",
        "aac-mp4,aac,mp3",
    ),
    Low(
        "low",
        "Экономичное",
        "Стабильное звучание при медленном интернете",
        "lq",
        "aac-mp4,aac,mp3",
    ),
    ;

    companion object {
        /** Непонятное или пустое значение — «Оптимальное» по умолчанию. */
        fun fromKey(key: String?): AudioQuality = entries.firstOrNull { it.key == key } ?: Normal
    }
}

/**
 * Настройки приложения: SharedPreferences `plastinka`, только метаданные
 * (ничего про звук и токен). Поля — состояние Compose: смена сразу видна в
 * интерфейсе; сервис воспроизведения живёт в том же процессе и читает те же
 * поля. Значения по умолчанию — как на десктопе (src/ui/mod.rs,
 * src/plugins/mod.rs): FckCensor включён, остальные плагины выключены.
 */
object Prefs {
    private const val FILE = "plastinka"

    private const val KEY_ACCENT = "accent"
    private const val KEY_THEME = "theme"
    private const val KEY_THEME_MODE = "theme_mode"
    private const val KEY_VISUALIZER = "visualizer"
    private const val KEY_VIBE = "vibe_colorizer"
    private const val KEY_BLUR = "blur_cover"
    private const val KEY_PIP_AUTO = "pip_auto_enter"
    private const val KEY_QUALITY = "audio_quality"
    private const val KEY_NORMALIZE = "normalize"
    private const val KEY_LRCLIB = "lyrics_lrclib"
    private const val KEY_GENIUS = "lyrics_genius"
    private const val KEY_EQ = "equalizer"
    private const val KEY_FCKCENSOR = "plugin_fckcensor"
    private const val KEY_FCK_EXPLICIT = "plugin_fckcensor_explicit"
    private const val KEY_FCK_REGION = "plugin_fckcensor_region"
    private const val KEY_SLOPLESS = "plugin_slopless"
    private const val KEY_SLOP_AUTOSKIP = "plugin_slopless_autoskip"
    private const val KEY_SLOP_DISLIKE = "plugin_slopless_dislike"
    private const val KEY_COPY_NAME = "plugin_copy_name"
    private const val KEY_COPY_FORMAT = "plugin_copy_name_format"
    private const val KEY_LISTEN_TIME = "plugin_listen_time"
    private const val KEY_LISTEN_SYNC = "plugin_listen_time_sync"
    private const val KEY_LISTEN_STREAK = "plugin_listen_streak"
    private const val KEY_LISTEN_MENU = "plugin_listen_menu"
    private const val KEY_AUTO_UPDATE = "auto_update"
    private const val KEY_UPDATE_CHECKED = "update_checked_at"
    private const val KEY_UPDATE_TOASTED = "update_toasted_version"
    private const val KEY_HISTORY_SYNC = "history_sync"
    private const val KEY_DOWNLOAD_TREE = "download_tree"
    private const val KEY_DOWNLOAD_NOTIF_ASKED = "download_notif_asked"
    private const val KEY_WAVE_ACTIVITY = "wave_activity"
    private const val KEY_WAVE_ACTIVITY_NAME = "wave_activity_name"
    private const val KEY_WAVE_DIVERSITY = "wave_diversity"
    private const val KEY_WAVE_MOOD = "wave_mood"
    private const val KEY_WAVE_LANGUAGE = "wave_language"
    private const val KEY_SYNC_ENABLED = "sync_enabled"
    private const val KEY_SYNC_ID = "sync_device_id"
    private const val KEY_SYNC_NAME = "sync_device_name"
    private const val KEY_WHATS_NEW = "whats_new_seen"
    private const val KEY_SYNC_DELAY = "sync_delay_ms"
    private const val KEY_SYNC_PAIRED = "sync_paired"

    private const val KEY_OFFLINE_LIKES = "offline_likes"
    private const val KEY_OFFLINE_LIKES_LIMIT = "offline_likes_limit"
    private const val KEY_OFFLINE_PLAYED = "offline_played"
    private const val KEY_OFFLINE_PLAYED_LIMIT = "offline_played_limit"
    private const val KEY_OFFLINE_SPACE = "offline_space_gb"
    private const val KEY_OFFLINE_QUALITY = "offline_quality"
    private const val KEY_OFFLINE_WIFI = "offline_wifi_only"
    private const val KEY_OFFLINE_PAUSED = "offline_paused"
    private const val KEY_OFFLINE_UID = "offline_uid"

    private var store: SharedPreferences? = null

    // Офлайн («Настройки → Офлайн»). «Сбросить всё» эти настройки не трогает: меньший предел
    // места удалил бы скачанное.

    /** Скачивать «Мне нравится» (по умолчанию выключено). */
    var offlineLikes by mutableStateOf(false)
        private set

    /** Сколько лайков держать; 0 — все. */
    var offlineLikesLimit by mutableStateOf(LIKES_LIMIT_DEFAULT)
        private set

    /** Сохранять прослушанное (по умолчанию выключено). */
    var offlinePlayed by mutableStateOf(false)
        private set
    var offlinePlayedLimit by mutableStateOf(PLAYED_LIMIT_DEFAULT)
        private set

    /** Предел места на все копии, ГБ. */
    var offlineSpaceGb by mutableStateOf(SPACE_LIMIT_DEFAULT_GB)
        private set

    /** Своё качество копий; `null` — как в плеере. */
    var offlineQuality by mutableStateOf<AudioQuality?>(null)
        private set
    var offlineWifiOnly by mutableStateOf(true)
        private set
    var offlinePaused by mutableStateOf(false)
        private set

    /** Аккаунт, чьи копии лежат на устройстве и чья проверка Плюса запомнена; 0 — нет. */
    var offlineUid: Long = 0
        private set

    var visualizer by mutableStateOf(true)
        private set
    var vibeColorizer by mutableStateOf(false)
        private set
    var blurCover by mutableStateOf(true)
        private set

    /** Уходить в мини-плеер (PiP) при сворачивании приложения во время игры. */
    var pipAutoEnter by mutableStateOf(false)
        private set
    var quality by mutableStateOf(AudioQuality.Normal)
        private set
    var normalize by mutableStateOf(false)
        private set
    var lyricsLrclib by mutableStateOf(true)
        private set
    var lyricsGenius by mutableStateOf(false)
        private set

    // Плагины: FckCensor включён по умолчанию (ключа нет — включён), остальные выключены
    // (автопропуск Slopless включён вместе с плагином, как на десктопе).
    var fckCensor by mutableStateOf(true)
        private set

    /** FckCensor: искать на Яндексе explicit-версию цензурного трека (включено по умолчанию, как на десктопе). */
    var fckExplicit by mutableStateOf(true)
        private set

    /** FckCensor: дополнять каталог скрытым по региону аккаунта (включено по умолчанию, как на десктопе). */
    var fckRegion by mutableStateOf(true)
        private set
    var slopless by mutableStateOf(false)
        private set
    var slopAutoskip by mutableStateOf(true)
        private set

    /** Автоматическое «Не нравится» — запись в аккаунт, только после согласия пользователя. */
    var slopDislike by mutableStateOf(false)
        private set
    var copyName by mutableStateOf(false)
        private set

    /** YandexMusicTime: время прослушивания и серия дней (выключен по умолчанию, как на десктопе). */
    var listenTime by mutableStateOf(false)
        private set

    /** YandexMusicTime: синхронизировать статистику между устройствами через DataSync (включено по умолчанию, как на десктопе). */
    var listenSync by mutableStateOf(true)
        private set

    /** Автопроверка обновлений на GitHub при запуске, не чаще раза в 6 часов (по умолчанию выключена, как на десктопе). */
    var autoUpdate by mutableStateOf(false)
        private set

    /** Когда в последний раз начиналась автопроверка (мс, часы устройства); 0 — не было. */
    var updateCheckedAt: Long = 0
        private set

    /**
     * Папка скачивания: адрес дерева SAF (`content://…/tree/…`); `null` — не выбрана. «Сбросить всё»
     * её не трогает, как ПК не трогает `download_dir`.
     */
    var downloadTree: String? by mutableStateOf(null)
        private set

    /** Разрешение на уведомления уже просили при первом скачивании (спрашиваем один раз). */
    var downloadNotifAsked: Boolean = false
        private set

    /** Версия, о которой уже сказали тостом: на одну версию один тост. */
    var updateToasted: String = ""
        private set

    /** YandexMusicTime: огонёк серии в заголовках (включено по умолчанию, как на десктопе); счёт серии идёт и при скрытом огоньке. */
    var listenStreak by mutableStateOf(true)
        private set

    /** YandexMusicTime: строка «Статистика» в «Коллекции» (включено по умолчанию, как на десктопе). */
    var listenMenu by mutableStateOf(true)
        private set

    /** «История с других устройств»: общий журнал прослушиваний через DataSync (включено по умолчанию, не зависит от плагина). */
    var historySync by mutableStateOf(true)
        private set

    /** Сервис воспроизведения подписывается, чтобы сразу перепроверить играющий трек. */
    @Volatile
    var onSlopChanged: (() -> Unit)? = null

    var copyFormat by mutableStateOf(CopyName.DEFAULT_FORMAT)
        private set

    /** Выбор настроек «Моей волны» (не запись в аккаунт: только на устройстве). */
    var waveSettings by mutableStateOf(WaveSettings())
        private set

    /** Эквалайзер: параметры, выбранный пресет и свои пресеты (только метаданные). */
    var eq by mutableStateOf(EqState())
        private set

    /** «Слушать вместе»: включено ли (по умолчанию выключено). */
    var syncEnabled by mutableStateOf(false)
        private set

    /** Идентификатор устройства (§1): 32 hex, создаётся один раз; не секрет. */
    var syncDeviceId by mutableStateOf("")
        private set

    /** Имя устройства для других устройств; по умолчанию модель телефона. */
    var syncDeviceName by mutableStateOf("")
        private set

    /** Версия, для которой окно «Что нового» уже показано (или не нужно: первая установка). */
    var whatsNewSeen: String? = null
        private set

    /** Поправка задержки, мс (−500…+500). */
    var syncDelayMs by mutableStateOf(0)
        private set

    /** Сопряжённые устройства: id, имя, ОС (без секретов, §7). */
    var syncPaired by mutableStateOf<List<ru.plastinka.sync.PairedDevice>>(emptyList())
        private set

    /** Служба «Слушать вместе» подписывается: включение и выключение запускают и останавливают её. */
    @Volatile
    var onSyncEnabledChanged: (() -> Unit)? = null

    /** Загрузка при старте приложения. Битое или неизвестное значение — по умолчанию. */
    fun load(context: Context) {
        val prefs = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        store = prefs
        val all = try {
            prefs.all
        } catch (_: Exception) {
            emptyMap<String, Any?>()
        }
        fun bool(key: String, default: Boolean) = all[key] as? Boolean ?: default
        visualizer = bool(KEY_VISUALIZER, true)
        vibeColorizer = bool(KEY_VIBE, false)
        blurCover = bool(KEY_BLUR, true)
        pipAutoEnter = bool(KEY_PIP_AUTO, false)
        quality = AudioQuality.fromKey(all[KEY_QUALITY] as? String)
        normalize = bool(KEY_NORMALIZE, false)
        lyricsLrclib = bool(KEY_LRCLIB, true)
        lyricsGenius = bool(KEY_GENIUS, false)
        eq = EqState.fromJson(all[KEY_EQ] as? String)
        fckCensor = bool(KEY_FCKCENSOR, true)
        fckExplicit = bool(KEY_FCK_EXPLICIT, true)
        fckRegion = bool(KEY_FCK_REGION, true)
        slopless = bool(KEY_SLOPLESS, false)
        slopAutoskip = bool(KEY_SLOP_AUTOSKIP, true)
        slopDislike = bool(KEY_SLOP_DISLIKE, false)
        copyName = bool(KEY_COPY_NAME, false)
        listenTime = bool(KEY_LISTEN_TIME, false)
        listenSync = bool(KEY_LISTEN_SYNC, true)
        listenStreak = bool(KEY_LISTEN_STREAK, true)
        listenMenu = bool(KEY_LISTEN_MENU, true)
        autoUpdate = bool(KEY_AUTO_UPDATE, false)
        updateCheckedAt = (all[KEY_UPDATE_CHECKED] as? Long) ?: 0L
        updateToasted = (all[KEY_UPDATE_TOASTED] as? String).orEmpty()
        downloadTree = (all[KEY_DOWNLOAD_TREE] as? String)?.takeIf { it.isNotBlank() }
        downloadNotifAsked = bool(KEY_DOWNLOAD_NOTIF_ASKED, false)
        historySync = bool(KEY_HISTORY_SYNC, true)
        offlineLikes = bool(KEY_OFFLINE_LIKES, false)
        offlineLikesLimit = (all[KEY_OFFLINE_LIKES_LIMIT] as? Int)?.takeIf { it in LIKES_LIMITS } ?: LIKES_LIMIT_DEFAULT
        offlinePlayed = bool(KEY_OFFLINE_PLAYED, false)
        offlinePlayedLimit = (all[KEY_OFFLINE_PLAYED_LIMIT] as? Int)?.takeIf { it in PLAYED_LIMITS } ?: PLAYED_LIMIT_DEFAULT
        offlineSpaceGb = (all[KEY_OFFLINE_SPACE] as? Int)?.takeIf { it in SPACE_LIMITS_GB } ?: SPACE_LIMIT_DEFAULT_GB
        offlineQuality = (all[KEY_OFFLINE_QUALITY] as? String)?.let { key -> AudioQuality.entries.firstOrNull { it.key == key } }
        offlineWifiOnly = bool(KEY_OFFLINE_WIFI, true)
        offlinePaused = bool(KEY_OFFLINE_PAUSED, false)
        offlineUid = (all[KEY_OFFLINE_UID] as? Long) ?: 0L
        copyFormat = CopyName.sanitize(all[KEY_COPY_FORMAT] as? String)
        waveSettings = WaveSettings.fromStored(
            all[KEY_WAVE_ACTIVITY] as? String,
            all[KEY_WAVE_ACTIVITY_NAME] as? String,
            all[KEY_WAVE_DIVERSITY] as? String,
            all[KEY_WAVE_MOOD] as? String,
            all[KEY_WAVE_LANGUAGE] as? String,
        )
        syncEnabled = bool(KEY_SYNC_ENABLED, false)
        syncDelayMs = ((all[KEY_SYNC_DELAY] as? Int) ?: 0).coerceIn(-500, 500)
        syncDeviceName = (all[KEY_SYNC_NAME] as? String)?.takeIf { it.isNotBlank() } ?: android.os.Build.MODEL.orEmpty()
        syncDeviceId = (all[KEY_SYNC_ID] as? String)?.takeIf { Regex("[0-9a-f]{32}").matches(it) }
            ?: java.security.SecureRandom().let { rnd ->
                ByteArray(16).also { rnd.nextBytes(it) }.joinToString("") { "%02x".format(it) }
            }.also { prefs.edit().putString(KEY_SYNC_ID, it).apply() }
        syncPaired = parsePaired(all[KEY_SYNC_PAIRED] as? String)
        whatsNewSeen = (all[KEY_WHATS_NEW] as? String)?.takeIf { it.isNotBlank() }
        FckCensor.enabled = fckCensor
        FckCensor.explicitSearch = fckExplicit
        SpectrumHub.enabled = visualizer
        Normalizer.enabled = normalize
        EqControl.settings = eq.settings.sanitized()
    }

    fun changeSyncEnabled(on: Boolean) {
        syncEnabled = on
        store?.edit()?.putBoolean(KEY_SYNC_ENABLED, on)?.apply()
        onSyncEnabledChanged?.invoke()
    }

    fun changeSyncDeviceName(name: String) {
        syncDeviceName = name.trim().ifEmpty { android.os.Build.MODEL.orEmpty() }
        store?.edit()?.putString(KEY_SYNC_NAME, syncDeviceName)?.apply()
    }

    fun markWhatsNewSeen(version: String) {
        whatsNewSeen = version
        store?.edit()?.putString(KEY_WHATS_NEW, version)?.apply()
    }

    fun changeSyncDelay(ms: Int) {
        syncDelayMs = ms.coerceIn(-500, 500)
        store?.edit()?.putInt(KEY_SYNC_DELAY, syncDelayMs)?.apply()
    }

    fun saveSyncPaired(list: List<ru.plastinka.sync.PairedDevice>) {
        syncPaired = list
        val arr = kotlinx.serialization.json.buildJsonArray {
            for (d in list) {
                add(
                    kotlinx.serialization.json.buildJsonObject {
                        put("id", d.id)
                        put("name", d.name)
                        put("os", d.os)
                    },
                )
            }
        }
        store?.edit()?.putString(KEY_SYNC_PAIRED, arr.toString())?.apply()
    }

    /** Битая или пустая запись — пустой список. */
    private fun parsePaired(text: String?): List<ru.plastinka.sync.PairedDevice> {
        if (text == null) return emptyList()
        return try {
            (kotlinx.serialization.json.Json.parseToJsonElement(text) as? kotlinx.serialization.json.JsonArray)
                ?.mapNotNull { el ->
                    val o = el as? kotlinx.serialization.json.JsonObject ?: return@mapNotNull null
                    fun f(k: String) = (o[k] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content
                    val id = f("id")?.takeIf { Regex("[0-9a-f]{32}").matches(it) } ?: return@mapNotNull null
                    ru.plastinka.sync.PairedDevice(id, f("name") ?: "", f("os") ?: "unknown")
                }.orEmpty()
        } catch (_: Exception) {
            emptyList()
        }
    }

    /** Строка акцента (`red` или `#RRGGBB`) или `null`. */
    fun accentKey(): String? = try {
        store?.getString(KEY_ACCENT, null)
    } catch (_: Exception) {
        null
    }

    fun saveAccentKey(key: String) {
        store?.edit()?.putString(KEY_ACCENT, key)?.apply()
    }

    /** Ключ семейства темы (`classic`, `midnight`…) или `null`. */
    fun themeKey(): String? = try {
        store?.getString(KEY_THEME, null)
    } catch (_: Exception) {
        null
    }

    fun saveThemeKey(key: String) {
        store?.edit()?.putString(KEY_THEME, key)?.apply()
    }

    /** Режим тона (`dark`, `light`, `system`) или `null`. */
    fun themeModeKey(): String? = try {
        store?.getString(KEY_THEME_MODE, null)
    } catch (_: Exception) {
        null
    }

    fun saveThemeModeKey(key: String) {
        store?.edit()?.putString(KEY_THEME_MODE, key)?.apply()
    }

    fun changeVisualizer(on: Boolean) {
        visualizer = on
        SpectrumHub.enabled = on
        store?.edit()?.putBoolean(KEY_VISUALIZER, on)?.apply()
    }

    fun changeVibeColorizer(on: Boolean) {
        vibeColorizer = on
        store?.edit()?.putBoolean(KEY_VIBE, on)?.apply()
    }

    fun changePipAutoEnter(on: Boolean) {
        pipAutoEnter = on
        store?.edit()?.putBoolean(KEY_PIP_AUTO, on)?.apply()
    }

    fun changeBlurCover(on: Boolean) {
        blurCover = on
        store?.edit()?.putBoolean(KEY_BLUR, on)?.apply()
    }

    /** Качество сменилось: сервис перезапускает играющий трек с той же позиции. */
    @Volatile
    var onQualityChanged: (() -> Unit)? = null

    fun changeQuality(value: AudioQuality) {
        // То же значение выбрано повторно: ничего не меняется, трек не перезапускаем.
        if (value == quality) return
        quality = value
        store?.edit()?.putString(KEY_QUALITY, value.key)?.apply()
        onQualityChanged?.invoke()
    }

    fun changeNormalize(on: Boolean) {
        normalize = on
        Normalizer.enabled = on
        store?.edit()?.putBoolean(KEY_NORMALIZE, on)?.apply()
    }

    fun changeLyricsLrclib(on: Boolean) {
        lyricsLrclib = on
        store?.edit()?.putBoolean(KEY_LRCLIB, on)?.apply()
    }

    fun changeLyricsGenius(on: Boolean) {
        lyricsGenius = on
        store?.edit()?.putBoolean(KEY_GENIUS, on)?.apply()
    }

    /**
     * Новое состояние эквалайзера. Звуковой поток получает параметры сразу
     * (слышно во время перетаскивания); на диск — только при [save], то есть
     * по окончании жеста, а не на каждый пиксель.
     */
    fun changeEq(state: EqState, save: Boolean) {
        eq = state
        EqControl.settings = state.settings.sanitized()
        if (save) saveEq()
    }

    /** Записывает текущее состояние эквалайзера (конец жеста, смена пресетов). */
    fun saveEq() {
        store?.edit()?.putString(KEY_EQ, eq.toJson())?.apply()
    }

    /** Новый выбор настроек волны; пустой выбор стирает записи. */
    fun changeWaveSettings(value: WaveSettings) {
        waveSettings = value
        store?.edit()
            ?.putOrRemove(KEY_WAVE_ACTIVITY, value.activity?.tag)
            ?.putOrRemove(KEY_WAVE_ACTIVITY_NAME, value.activity?.name)
            ?.putOrRemove(KEY_WAVE_DIVERSITY, value.diversity?.key)
            ?.putOrRemove(KEY_WAVE_MOOD, value.mood?.key)
            ?.putOrRemove(KEY_WAVE_LANGUAGE, value.language?.key)
            ?.apply()
    }

    /**
     * «Сбросить всё»: звук, оформление (акцент и тему возвращают `AccentState` и `ThemeState`, см. экран настроек), текст
     * песни, эквалайзер и плагины возвращаются к значениям по умолчанию (FckCensor — во «включён»). Остаются
     * свои пресеты эквалайзера и настройки «Моей волны» (как на десктопе). Согласие на
     * «Не нравится» Slopless сбрасывается вместе с плагином. Каждое значение меняется
     * тем же методом, что при ручной смене, поэтому плеер, спектр, нормализатор и
     * плагины сразу получают новое; качество перезапускает трек, только если менялось.
     */
    fun resetAll() {
        changeVisualizer(true)
        changeVibeColorizer(false)
        changeBlurCover(true)
        changePipAutoEnter(false)
        changeQuality(AudioQuality.Normal)
        changeNormalize(false)
        changeLyricsLrclib(true)
        changeLyricsGenius(false)
        changeEq(EqState(custom = eq.custom), save = true)
        if (!fckCensor) changeFckCensor(true)
        if (!fckExplicit) changeFckExplicit(true)
        if (!fckRegion) changeFckRegion(true)
        if (slopless) changeSlopless(false)
        if (!slopAutoskip) changeSlopAutoskip(true)
        changeSlopDislike(false)
        changeCopyName(false)
        changeCopyFormat(CopyName.DEFAULT_FORMAT)
        // Выключение сохраняет накопленное; сама статистика остаётся (как на десктопе).
        if (listenTime) changeListenTime(false)
        if (!listenSync) changeListenSync(true)
        if (!listenStreak) changeListenStreak(true)
        if (!listenMenu) changeListenMenu(true)
        // Метка последней проверки остаётся: это не настройка.
        if (autoUpdate) changeAutoUpdate(false)
        if (!historySync) changeHistorySync(true)
        if (syncEnabled) changeSyncEnabled(false)
        changeSyncDelay(0)
    }

    private fun SharedPreferences.Editor.putOrRemove(key: String, value: String?): SharedPreferences.Editor =
        if (value == null) remove(key) else putString(key, value)

    // ------------------------------------------------------------ плагины

    fun changeListenStreak(on: Boolean) {
        listenStreak = on
        store?.edit()?.putBoolean(KEY_LISTEN_STREAK, on)?.apply()
    }

    fun changeAutoUpdate(on: Boolean) {
        autoUpdate = on
        store?.edit()?.putBoolean(KEY_AUTO_UPDATE, on)?.apply()
    }

    fun markUpdateChecked(nowMs: Long) {
        updateCheckedAt = nowMs
        store?.edit()?.putLong(KEY_UPDATE_CHECKED, nowMs)?.apply()
    }

    fun changeDownloadTree(tree: String?) {
        downloadTree = tree
        store?.edit()?.putOrRemove(KEY_DOWNLOAD_TREE, tree)?.apply()
    }

    fun markDownloadNotifAsked() {
        downloadNotifAsked = true
        store?.edit()?.putBoolean(KEY_DOWNLOAD_NOTIF_ASKED, true)?.apply()
    }

    fun markUpdateToasted(version: String) {
        updateToasted = version
        store?.edit()?.putString(KEY_UPDATE_TOASTED, version)?.apply()
    }

    fun changeListenMenu(on: Boolean) {
        listenMenu = on
        store?.edit()?.putBoolean(KEY_LISTEN_MENU, on)?.apply()
    }

    fun changeFckCensor(on: Boolean) {
        fckCensor = on
        FckCensor.enabled = on
        store?.edit()?.putBoolean(KEY_FCKCENSOR, on)?.apply()
        // Включили — список подгружается сразу, замены действуют со следующего трека.
        FckCensor.current?.onToggle()
    }

    /** Действует со следующего запроса поиска или страницы. */
    fun changeFckRegion(on: Boolean) {
        fckRegion = on
        store?.edit()?.putBoolean(KEY_FCK_REGION, on)?.apply()
    }

    /** Действует со следующего трека, которому понадобится поиск; играющий доиграет как есть. */
    fun changeFckExplicit(on: Boolean) {
        fckExplicit = on
        FckCensor.explicitSearch = on
        store?.edit()?.putBoolean(KEY_FCK_EXPLICIT, on)?.apply()
    }

    fun changeSlopless(on: Boolean) {
        slopless = on
        store?.edit()?.putBoolean(KEY_SLOPLESS, on)?.apply()
        onSlopChanged?.invoke()
    }

    fun changeSlopAutoskip(on: Boolean) {
        slopAutoskip = on
        store?.edit()?.putBoolean(KEY_SLOP_AUTOSKIP, on)?.apply()
        onSlopChanged?.invoke()
    }

    /** Вызывать только после явного согласия (диалог на странице плагинов). */
    fun changeSlopDislike(on: Boolean) {
        slopDislike = on
        store?.edit()?.putBoolean(KEY_SLOP_DISLIKE, on)?.apply()
    }

    /** Включение читает файл статистики, выключение переносит накопленное и пишет его. */
    fun changeListenTime(on: Boolean) {
        listenTime = on
        store?.edit()?.putBoolean(KEY_LISTEN_TIME, on)?.apply()
        ru.plastinka.playback.ListenTimeHolder.setEnabled(on)
        ru.plastinka.datasync.DeviceSyncHolder.onSettingsChanged()
    }

    /** Переключатель «Синхронизировать между устройствами». */
    fun changeListenSync(on: Boolean) {
        listenSync = on
        store?.edit()?.putBoolean(KEY_LISTEN_SYNC, on)?.apply()
        ru.plastinka.datasync.DeviceSyncHolder.onSettingsChanged()
    }

    /** Выключение останавливает синхронизацию и стирает кэш чужих журналов, включение запускает полный цикл. */
    fun changeOfflineLikes(on: Boolean) {
        offlineLikes = on
        store?.edit()?.putBoolean(KEY_OFFLINE_LIKES, on)?.apply()
    }

    fun changeOfflineLikesLimit(limit: Int) {
        offlineLikesLimit = limit
        store?.edit()?.putInt(KEY_OFFLINE_LIKES_LIMIT, limit)?.apply()
    }

    fun changeOfflinePlayed(on: Boolean) {
        offlinePlayed = on
        store?.edit()?.putBoolean(KEY_OFFLINE_PLAYED, on)?.apply()
    }

    fun changeOfflinePlayedLimit(limit: Int) {
        offlinePlayedLimit = limit
        store?.edit()?.putInt(KEY_OFFLINE_PLAYED_LIMIT, limit)?.apply()
    }

    fun changeOfflineSpace(gb: Int) {
        offlineSpaceGb = gb
        store?.edit()?.putInt(KEY_OFFLINE_SPACE, gb)?.apply()
    }

    fun changeOfflineQuality(value: AudioQuality?) {
        offlineQuality = value
        store?.edit()?.putOrRemove(KEY_OFFLINE_QUALITY, value?.key)?.apply()
    }

    fun changeOfflineWifiOnly(on: Boolean) {
        offlineWifiOnly = on
        store?.edit()?.putBoolean(KEY_OFFLINE_WIFI, on)?.apply()
    }

    fun changeOfflinePaused(on: Boolean) {
        offlinePaused = on
        store?.edit()?.putBoolean(KEY_OFFLINE_PAUSED, on)?.apply()
    }

    fun changeOfflineUid(uid: Long) {
        offlineUid = uid
        store?.edit()?.putLong(KEY_OFFLINE_UID, uid)?.apply()
    }

    fun changeHistorySync(on: Boolean) {
        historySync = on
        store?.edit()?.putBoolean(KEY_HISTORY_SYNC, on)?.apply()
        ru.plastinka.datasync.HistorySyncHolder.onSettingsChanged()
    }

    fun changeCopyName(on: Boolean) {
        copyName = on
        store?.edit()?.putBoolean(KEY_COPY_NAME, on)?.apply()
    }

    /** Формат копирования: пока пользователь печатает, храним как есть (пустой — формат по умолчанию при копировании). */
    fun changeCopyFormat(value: String) {
        copyFormat = value.take(CopyName.MAX_FORMAT)
        store?.edit()?.putString(KEY_COPY_FORMAT, copyFormat)?.apply()
    }
}
