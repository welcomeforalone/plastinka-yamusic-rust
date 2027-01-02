package ru.plastinka.offline

import ru.plastinka.data.AudioQuality
import ru.plastinka.data.Track

/*
 * Решения очереди загрузки без Android, корутин и диска: что запускать и что делать с итогом.
 * Исполняет их [OfflineHolder].
 */

/** Почему загрузка в офлайн стоит. */
enum class OfflineBlock(val text: String) {
    Paused("Загрузка приостановлена"),
    TimeLimit("Система ограничила время фоновой загрузки. Продолжим при следующем открытии приложения"),
    NoNetwork("Нет сети: загрузка продолжится, когда она появится"),
    Wifi("Ждём Wi-Fi"),
    Backoff("Сервер не отвечает, повторим позже"),
    DiskLow("На устройстве свободно меньше 1 ГБ"),
}

/** Что видят настройки, «Скачанное» и служба. */
data class OfflineStatus(
    val used: Long = 0,
    val count: Int = 0,
    val running: Int = 0,
    /** Сколько ещё ждёт загрузки (вместе с идущими). */
    val pending: Int = 0,
    val block: OfflineBlock? = null,
    /** Предел места заполнен: дальше по очереди не качаем. */
    val full: Boolean = false,
    /** Новые загрузки ждут, пока буферизуется играющий трек. */
    val yielding: Boolean = false,
) {
    /** Службе есть что держать: идущие загрузки или короткое ожидание плеера. */
    val active: Boolean get() = running > 0 || (yielding && pending > 0 && block == null)
}

/** Настройки и сеть на момент решения. */
data class Conditions(
    val paused: Boolean,
    val wifiOnly: Boolean,
    val online: Boolean,
    val unmetered: Boolean,
)

/** Что лежит на устройстве и чего хочется. */
data class QueueInput(
    val index: OfflineIndex,
    val likes: List<Track>?,
    val settings: OfflineSettings,
    val quality: AudioQuality,
    /** Плюс подтверждён: без него ничего не качаем. */
    val signedIn: Boolean,
    val playingId: String?,
)

data class QueuePlan(
    /** Идущие загрузки надо прервать. */
    val cancelAll: Boolean = false,
    val start: List<Candidate> = emptyList(),
    /** Ручные просьбы, которым нет места: убрать из очереди и сказать почему. */
    val noRoom: List<Candidate> = emptyList(),
    /** Сколько треков ещё ждёт (вместе с идущими). */
    val queued: Int = 0,
)

/** Чем кончилась загрузка одного трека. */
sealed interface DownloadResult {
    data object Saved : DownloadResult
    data object Skipped : DownloadResult
    data object NoRoom : DownloadResult
    data object DiskLow : DownloadResult
    data object Unauthorized : DownloadResult
    data class Failed(val text: String) : DownloadResult
    data object Dropped : DownloadResult
}

/** Что сделать после итога, кроме пересчёта очереди. */
data class FinishEffect(
    /** Убрать ручную просьбу об этом треке. */
    val drop: Candidate? = null,
    val toast: String? = null,
    /** Токен не принят: прервать всё и показать вход. */
    val unauthorized: Boolean = false,
    /** Через столько миллисекунд позвать [OfflineQueue.resume]. */
    val pauseMs: Long? = null,
)

class OfflineQueue(private val now: () -> Long = System::currentTimeMillis) {
    /** Номера идущих загрузок. */
    val running = LinkedHashSet<String>()
    private val skip = HashSet<String>()
    private val refresh = HashSet<String>()
    private val failures = HashMap<String, Int>()
    private var failuresInRow = 0
    private var backoffLevel = 0
    private var pausedUntil = 0L
    private var diskLow = false

    /** Копии этой важности и ниже уже не поместились: не качаем их впустую. */
    private var roomFloor: Priority? = null

    var full = false
        private set

    /** Лимит времени службы `dataSync` вышел. */
    var timedOut = false

    /** Играющий трек буферизуется: новые загрузки не начинаются, идущие не рвутся. */
    var buffering = false

    fun block(c: Conditions): OfflineBlock? = when {
        c.paused -> OfflineBlock.Paused
        timedOut -> OfflineBlock.TimeLimit
        !c.online -> OfflineBlock.NoNetwork
        c.wifiOnly && !c.unmetered -> OfflineBlock.Wifi
        diskLow -> OfflineBlock.DiskLow
        now() < pausedUntil -> OfflineBlock.Backoff
        else -> null
    }

    /** Что запустить сейчас; запущенные сразу попадают в [running]. */
    fun plan(input: QueueInput, c: Conditions): QueuePlan {
        val blocked = block(c) != null
        if (blocked) running.clear()
        val queue = if (input.signedIn) {
            candidates(input.index, input.likes, input.settings, skip, refresh)
        } else {
            emptyList()
        }
        full = false
        val start = ArrayList<Candidate>()
        val noRoom = ArrayList<Candidate>()
        if (!blocked && !buffering) {
            for (next in queue) {
                if (running.size >= PARALLEL) break
                if (next.id in running) continue
                val manual = Reason.Manual in next.reasons
                val floor = roomFloor
                val estimate = if (next.id in refresh) 0 else estimateBytes(next.track?.durationMs, input.quality)
                if ((!manual && floor != null && next.priority <= floor) ||
                    !planEviction(
                        input.index.entries.values,
                        input.settings.capBytes,
                        estimate,
                        next.priority,
                        input.playingId,
                    ).fits
                ) {
                    if (manual) {
                        skip.add(next.id)
                        noRoom.add(next)
                        continue
                    }
                    full = true
                    break
                }
                running.add(next.id)
                start.add(next)
            }
        }
        // Всё, что не помещается в предел, не «ждёт загрузки».
        val queued = if (full) running.size else maxOf(queue.size - noRoom.size, running.size)
        return QueuePlan(blocked, start, noRoom, queued)
    }

    fun finish(next: Candidate, result: DownloadResult): FinishEffect {
        running.remove(next.id)
        val manual = Reason.Manual in next.reasons
        return when (result) {
            DownloadResult.Saved -> {
                failuresInRow = 0
                backoffLevel = 0
                failures.remove(next.id)
                refresh.remove(next.id)
                FinishEffect()
            }
            DownloadResult.Skipped -> {
                skip.add(next.id)
                refresh.remove(next.id)
                FinishEffect(drop = next.takeIf { manual })
            }
            DownloadResult.NoRoom -> {
                skip.add(next.id)
                if (manual) {
                    FinishEffect(drop = next, toast = NO_ROOM_TEXT)
                } else {
                    val floor = roomFloor
                    if (floor == null || next.priority > floor) roomFloor = next.priority
                    FinishEffect()
                }
            }
            DownloadResult.DiskLow -> {
                diskLow = true
                FinishEffect(toast = "Не хватает места на устройстве".takeIf { manual })
            }
            DownloadResult.Unauthorized -> {
                running.clear()
                FinishEffect(unauthorized = true)
            }
            is DownloadResult.Failed -> FinishEffect(pauseMs = failed(next.id, result.text))
            DownloadResult.Dropped -> {
                skip.add(next.id)
                FinishEffect()
            }
        }
    }

    /** Трек со второй неудачи откладывается; серия сбоев или 429 — растущая пауза. */
    private fun failed(id: String, text: String): Long? {
        val count = (failures[id] ?: 0) + 1
        failures[id] = count
        if (count >= 2) {
            skip.add(id)
            refresh.remove(id)
        }
        failuresInRow++
        if (failuresInRow < FAILURES_BEFORE_PAUSE && !text.contains("429")) return null
        val pause = BACKOFF_MS.getOrElse(backoffLevel) { BACKOFF_MS.last() }
        backoffLevel++
        failuresInRow = 0
        pausedUntil = now() + pause
        return pause
    }

    /** Пауза после сбоев прошла. */
    fun resume() {
        pausedUntil = 0
        skip.clear()
    }

    /** Сменилась сеть, пауза или пользователь что-то нажал: прежние задержки не держат. */
    fun resetHolds() {
        pausedUntil = 0
        failuresInRow = 0
        backoffLevel = 0
        diskLow = false
    }

    fun settingsChanged() {
        skip.clear()
        failures.clear()
        roomFloor = null
        resetHolds()
    }

    /** Список лайков или место изменились: снова пробуем то, что не помещалось. */
    fun roomChanged() {
        roomFloor = null
    }

    /** Трек попросили снова (нажатие или прослушивание). */
    fun retry(id: String) {
        skip.remove(id)
    }

    /** Звук копии сменился: качать заново. `false` — уже в очереди. */
    fun refreshCopy(id: String): Boolean = refresh.add(id)

    /** «Удалить из скачанного» во время загрузки. */
    fun remove(id: String) {
        running.remove(id)
        refresh.remove(id)
        roomFloor = null
    }

    /** Аккаунт сменился или закрыт. */
    fun cancelAll() {
        running.clear()
    }

    /** «Удалить всё». */
    fun removeAll() {
        running.clear()
        refresh.clear()
        roomFloor = null
    }

    companion object {
        /** Сколько треков качается одновременно. */
        const val PARALLEL = 2
        private const val FAILURES_BEFORE_PAUSE = 3
        private val BACKOFF_MS = longArrayOf(30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000)
    }
}

/** Копии, которые держит только прослушивание: «Скачать» в меню закрепляет такую. */
fun playedOnly(index: OfflineIndex): Set<String> = index.entries.values
    .filter { it.reasons == setOf(Reason.Played) }
    .mapTo(HashSet()) { it.id }

/** Скачанное для показа: новые сверху; без сведений о треке — «Трек номер». */
fun downloadedTracks(index: OfflineIndex): List<Track> = index.entries.values
    .sortedByDescending { it.savedAt }
    .map { it.track ?: Track(it.id, "Трек ${it.id}", emptyList(), null, null, null, true, null) }
