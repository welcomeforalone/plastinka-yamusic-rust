package ru.plastinka

import android.app.Application
import ru.plastinka.data.FckCensor
import ru.plastinka.data.TokenStore
import ru.plastinka.data.YandexApi
import ru.plastinka.data.playable

class PlastinkaApp : Application() {
    lateinit var tokenStore: TokenStore
        private set
    lateinit var api: YandexApi
        private set
    lateinit var fckCensor: FckCensor
        private set

    /** Каталог, дополненный скрытым по региону аккаунта. */
    val catalog: ru.plastinka.data.RegionCatalog by lazy {
        ru.plastinka.data.RegionCatalog(
            api,
            YandexApi(ru.plastinka.data.RegionCatalog.guestHttp(http)),
            enabled = {
                FckCensor.enabled && ru.plastinka.data.Prefs.fckRegion &&
                    ru.plastinka.offline.NetworkMonitor.state.value.online && !ru.plastinka.offline.OfflineState.offline
            },
            // Правило 2: ссылку на звук просим только с подтверждённым Плюсом.
            playable = { token, id ->
                if (ru.plastinka.playback.AccountHolder.uid == null) null else api.playable(token, id)
            },
        )
    }

    /** Slopless: метки ИИ-треков (работает, только если плагин включён). */
    lateinit var slopless: ru.plastinka.data.Slopless
        private set

    /** «Слушать вместе»: служба связи между устройствами (запускается только при подтверждённом Плюсе). */
    lateinit var sync: ru.plastinka.sync.SyncRuntime
        private set

    val http: okhttp3.OkHttpClient by lazy { YandexApi.defaultHttp() }

    /** Копии недоступных треков из других релизов (кэш только с номерами в `cacheDir/relink.json`). */
    lateinit var relink: ru.plastinka.data.Relink
        private set

    /** Тексты песен: кэш только в памяти, токен берётся из хранилища при каждом запросе. */
    val lyrics: ru.plastinka.data.LyricsRepository by lazy {
        ru.plastinka.data.LyricsRepository(http) { tokenStore.load() }
    }

    /**
     * Прежняя версия складывала треки в `filesDir/tracks` без ведома пользователя
     * (теперь копии лежат только в `filesDir/offline` и видны в настройках):
     * один раз в фоне удаляем этот каталог со всем содержимым. Сбой удаления
     * не страшен.
     */
    private fun removeLegacyAudio() {
        Thread {
            try {
                java.io.File(filesDir, "tracks").takeIf { it.exists() }?.deleteRecursively()
            } catch (_: Exception) {
                // Не удалось удалить: приложение это не роняет, повторим при следующем запуске.
            }
        }.apply { isDaemon = true }.start()
    }

    override fun onCreate() {
        // Первой строкой: обработчик сбоев должен стоять до всего, что может упасть.
        Diagnostics.install(this)
        super.onCreate()
        // Настройки и акцент грузим до первого кадра и до запуска сервиса воспроизведения.
        ru.plastinka.data.Prefs.load(this)
        ru.plastinka.ui.AccentState.load()
        ru.plastinka.ui.ThemeState.load()
        tokenStore = TokenStore.get(this)
        // Снимок очереди и решение ресивера кнопок наушников: до того, как система доставит нажатие.
        ru.plastinka.playback.QueueSnapshotStore.init(this)
        ru.plastinka.playback.ResumeGate.init(this)
        api = YandexApi(http)
        fckCensor = FckCensor.get(http, cacheDir, filesDir, contentResolver)
        slopless = ru.plastinka.data.Slopless.get(http, cacheDir)
        // Своя область: поиск копий живёт, пока живёт приложение (сервис воспроизведения пересоздаётся).
        relink = ru.plastinka.data.Relink(
            api,
            { tokenStore.load() },
            java.io.File(cacheDir, "relink.json"),
            kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.IO),
        )
        Thread { relink.ensureLoaded() }.apply { isDaemon = true }.start()
        removeLegacyAudio()
        // Обновления: чистка остатков загрузки. Автопроверка — при открытии окна (MainActivity),
        // а не при подъёме процесса службой от кнопки наушников.
        ru.plastinka.data.UpdateHolder.init(this, http)
        // Скачивание треков: очередь живёт вне экрана; без Плюса и после выхода отменяется.
        ru.plastinka.download.platform.DownloadHolder.init(this)
        // Офлайн: сеть, копии и запись о проверке Плюса.
        ru.plastinka.offline.NetworkMonitor.init(this)
        // Местные сердца читаются раньше офлайна: по ним он решает, что считать лайком.
        ru.plastinka.playback.LocalLikesHolder.init(this)
        ru.plastinka.offline.OfflineHolder.init(this)
        ru.plastinka.offline.OfflineGate.init(this)
        sync = ru.plastinka.sync.SyncRuntime(this).also { it.attach() }
        ru.plastinka.data.PlayLog.init(this)
        // Учёт времени прослушивания: настройки уже загружены.
        ru.plastinka.playback.ListenTimeHolder.init(this, ru.plastinka.data.Prefs.listenTime)
        // Синхронизация статистики между устройствами: токен читается в момент цикла.
        ru.plastinka.datasync.DeviceSyncHolder.init(this, http) { tokenStore.load() }
        // Общая история прослушиваний: чужие журналы из кэша видны сразу, сеть — при открытии «Истории».
        ru.plastinka.datasync.HistorySyncHolder.init(this, http) { tokenStore.load() }
        // Причины прошлых выходов (Android 11+): читаем в фоне, запуск не задерживаем.
        Thread { Diagnostics.collectExits(this) }.apply { isDaemon = true }.start()
    }
}
