package ru.plastinka.playback

import android.content.Context
import android.widget.Toast
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import ru.plastinka.data.ListenSnapshot
import ru.plastinka.data.ListenStats
import ru.plastinka.data.ListenTimeStore
import ru.plastinka.data.ListenTracker
import ru.plastinka.data.encodeListen
import ru.plastinka.data.restoredFromText
import ru.plastinka.data.todayLocal
import java.io.File

/**
 * YandexMusicTime в процессе приложения: учёт живёт здесь, а не во
 * ViewModel, потому что музыка играет в фоне с выключенным экраном. Сервис
 * воспроизведения сообщает [onPlayingChanged] (`isPlaying` Media3 — это и есть
 * «звук реально идёт»), `MainActivity` — [onVisible] (серия считается, только
 * пока приложение открыто). Пока звук идёт, раз в [TICK_MS] на главном потоке
 * переносятся секунды, файл пишется раз в 30 с при изменениях, при
 * выключении плагина, при уходе в фон и при остановке сервиса; чтение и
 * запись — на `Dispatchers.IO`. Логика в [ListenTracker] (проверяется
 * отдельно), здесь только потоки, таймеры и файлы. Только метаданные (секунды
 * по дням); аудио сюда не попадает.
 */
object ListenTimeHolder {
    /** Как часто переносим секунды, пока идёт звук. */
    private const val TICK_MS = 10_000L

    /** Как часто перепроверяем «сегодня» (смена дня), пока приложение открыто. */
    private const val VISIT_MS = 60_000L

    private val lock = Any()
    private val tracker = ListenTracker()
    private var store: ListenTimeStore? = null
    private var appContext: Context? = null
    private var sounding = false
    private var loadStarted = false

    /** Номер последнего снимка и номер записанного: старый снимок новый не затирает. */
    private var nextSerial = 0L
    private var written = 0L
    private val writeLock = Any()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private val tickTask = Runnable { sync() }
    private val visitTask = Runnable { onVisitTick() }

    private val _state = MutableStateFlow(ListenSnapshot())

    /** Своя статистика, живые секунды (через `sinceMs`) и сессия — для экрана «Статистика». */
    val state: StateFlow<ListenSnapshot> = _state

    /** Версия своих данных: растёт при каждой правке (для расписания синхронизации). */
    val rev: Long get() = synchronized(lock) { tracker.rev }

    /** Только свои данные: то, что пишется в файл и копии. */
    fun localStats(): ListenStats = synchronized(lock) { tracker.stats }

    private fun nowMs(): Long = SystemClock.elapsedRealtime()

    /** При старте процесса, после `Prefs.load`: пути файлов и состояние плагина. */
    fun init(context: Context, enabled: Boolean) {
        val dir = context.applicationContext.filesDir
        synchronized(lock) {
            if (store != null) return
            appContext = context.applicationContext
            store = ListenTimeStore(
                File(dir, ListenTimeStore.FILE_NAME),
                File(dir, "listen_time_backup"),
            )
            tracker.setEnabled(enabled, nowMs(), todayLocal())
            publish()
        }
        if (enabled) startLoad()
    }

    private fun publish() {
        _state.value = tracker.snapshot()
    }

    /** Чтение файла в фоне, один раз; секунды, накопленные до него, прибавятся к прочитанному. */
    private fun startLoad() {
        val st: ListenTimeStore
        synchronized(lock) {
            st = store ?: return
            if (loadStarted || tracker.loaded) return
            loadStarted = true
        }
        scope.launch {
            val loaded = try {
                st.load(todayLocal())
            } catch (_: Exception) {
                // Файл не прочитался: остаёмся «не загружено», на диск ничего не пишем.
                synchronized(lock) { loadStarted = false }
                return@launch
            }
            synchronized(lock) {
                tracker.loaded(loaded.stats)
                tracker.visit(todayLocal())
                publish()
            }
            // Данные подняты из резервной копии: один раз сообщаем, как на десктопе.
            loaded.restoredFrom?.let { toast(restoredFromText(it)) }
            // Статистика прочитана: можно синхронизировать с другими устройствами.
            ru.plastinka.datasync.DeviceSyncHolder.onStatsLoaded()
        }
    }

    /** Звук пошёл или остановился (из `Player.Listener.onIsPlayingChanged`, главный поток). */
    fun onPlayingChanged(isPlaying: Boolean) {
        synchronized(lock) { sounding = isPlaying }
        sync()
    }

    /** Тик и смена звука: переносит секунды, пишет файл, если пора, и ставит следующий тик. */
    private fun sync() {
        val now = nowMs()
        val job: Pair<ListenStats, Long>?
        val again: Boolean
        synchronized(lock) {
            tracker.sync(sounding, now, todayLocal())
            job = if (tracker.takeDue(now)) tracker.persistSnapshot() to ++nextSerial else null
            again = tracker.enabled && sounding
            publish()
        }
        main.removeCallbacks(tickTask)
        if (again) main.postDelayed(tickTask, TICK_MS)
        job?.let { (stats, serial) -> write(stats, serial) }
    }

    /** Плагин включён или выключен в настройках. Выключение переносит накопленное и пишет файл. */
    fun setEnabled(enabled: Boolean) {
        val now = nowMs()
        val job: Pair<ListenStats, Long>?
        synchronized(lock) {
            tracker.setEnabled(enabled, now, todayLocal())
            job = if (!enabled && tracker.takeNow(now)) tracker.persistSnapshot() to ++nextSerial else null
            publish()
        }
        if (enabled) {
            startLoad()
            sync()
        } else {
            main.removeCallbacks(tickTask)
            job?.let { (stats, serial) -> write(stats, serial) }
        }
    }

    /** `MainActivity` на экране или нет. Уход с экрана пишет файл. */
    fun onVisible(visible: Boolean) {
        synchronized(lock) {
            tracker.appOpen = visible
            tracker.visit(todayLocal())
            publish()
        }
        main.removeCallbacks(visitTask)
        if (visible) main.postDelayed(visitTask, VISIT_MS) else flush()
    }

    /** `MainActivity.onResume`: отметка дня, если приложение открыли после полуночи. */
    fun onResume() {
        synchronized(lock) {
            tracker.visit(todayLocal())
            publish()
        }
    }

    private fun onVisitTick() {
        synchronized(lock) {
            tracker.visit(todayLocal())
            publish()
        }
        main.postDelayed(visitTask, VISIT_MS)
    }

    /** Переносит секунды и пишет файл прямо сейчас, если есть что (фон, остановка сервиса). */
    fun flush() {
        val now = nowMs()
        val job: Pair<ListenStats, Long>?
        synchronized(lock) {
            tracker.fold(now, todayLocal())
            job = if (tracker.takeNow(now)) tracker.persistSnapshot() to ++nextSerial else null
            publish()
        }
        job?.let { (stats, serial) -> write(stats, serial) }
    }

    /** «Сбросить время»: серия и рекорд остаются. */
    fun resetTime() {
        val now = nowMs()
        val job: Pair<ListenStats, Long>?
        synchronized(lock) {
            tracker.reset(now, todayLocal())
            job = if (tracker.takeNow(now)) tracker.persistSnapshot() to ++nextSerial else null
            publish()
        }
        // Сброс явный: свои дни в базе синхронизации удаляются, а не восстанавливаются.
        ru.plastinka.datasync.DeviceSyncHolder.noteReset()
        job?.let { (stats, serial) -> write(stats, serial) }
    }

    /** Тост на главном потоке. */
    fun toast(text: String) {
        val context = appContext ?: return
        main.post { Toast.makeText(context, text, Toast.LENGTH_SHORT).show() }
    }

    /**
     * Содержимое «Экспортировать»: переносит живые секунды и отдаёт только свои данные
     * (без других устройств) в формате `listen_time.json`. `null` — статистика не загружена.
     */
    fun exportBytes(): ByteArray? = synchronized(lock) {
        if (!tracker.loaded) return null
        tracker.fold(nowMs(), todayLocal())
        publish()
        encodeListen(tracker.persistSnapshot()).toByteArray(Charsets.UTF_8)
    }

    /**
     * «Восстановить из файла»: данные заменяются копией и сразу пишутся в файл и копии.
     * Как на десктопе, база синхронизации не помечается (`noteReset` не вызывается).
     * `false` — статистика не загружена.
     */
    fun restore(copy: ListenStats): Boolean {
        val now = nowMs()
        val job: Pair<ListenStats, Long>?
        synchronized(lock) {
            if (!tracker.loaded) return false
            tracker.restore(copy, now, todayLocal())
            job = if (tracker.takeNow(now)) tracker.persistSnapshot() to ++nextSerial else null
            publish()
        }
        job?.let { (stats, serial) -> write(stats, serial) }
        return true
    }

    /** Свои дни из резервной копии (шаг 2: синхронизация) поднимают локальную статистику. */
    fun applyRestored(restored: ListenStats): Boolean {
        val changed = synchronized(lock) {
            tracker.applyRestored(restored).also { publish() }
        }
        return changed
    }

    /** Фоновая запись снимка; не удалась — файл будет записан на следующем тике. */
    private fun write(stats: ListenStats, serial: Long) {
        val st = store ?: return
        scope.launch {
            val ok = synchronized(writeLock) {
                if (serial <= written) {
                    true
                } else {
                    st.save(stats, todayLocal()).also { if (it) written = serial }
                }
            }
            if (!ok) {
                synchronized(lock) {
                    tracker.markSaveFailed()
                    publish()
                }
            }
        }
    }
}
