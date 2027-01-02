package ru.plastinka.download

/** Чем кончилось скачивание одного трека. */
enum class DownloadDone {
    Saved,

    /** Файл уже был в папке. */
    Existed,

    /** Звука нет: трек недоступен или это свой файл FckCensor. */
    Skipped,
    Failed,

    /** Идущий трек прерван отменой: считается пропущенным. */
    Cancelled,
}

/** «трек», «трека» или «треков» для числа. */
internal fun tracksWord(count: Int): String {
    val mod10 = count % 10
    val mod100 = count % 100
    return when {
        mod10 == 1 && mod100 != 11 -> "трек"
        mod10 in 2..4 && mod100 !in 12..14 -> "трека"
        else -> "треков"
    }
}

/**
 * Очередь скачивания: не больше [PARALLEL] треков одновременно, счётчики для строки
 * «Сохраняется N из M…» и итога «Сохранено файлами: N, пропущено: K». Порт `queue.rs` десктопа.
 * Не потокобезопасна: звать из одного потока (главного).
 */
class DownloadQueue<T> {
    private val waiting = ArrayDeque<T>()
    private var running = 0
    private var total = 0
    private var saved = 0
    private var existed = 0
    private var skipped = 0
    private var failed = 0
    private var cancelled = false

    /** Первая ошибка пачки: попадает в итог. */
    private var firstError: String? = null

    /** Добавляет трек в конец очереди. */
    fun push(item: T) {
        total++
        waiting.addLast(item)
    }

    /** Трек пропущен сразу, до очереди (нет звука). */
    fun skip() {
        total++
        skipped++
    }

    /** Какие треки пора запускать: столько, чтобы шло не больше [PARALLEL]. */
    fun startReady(): List<T> {
        val started = ArrayList<T>()
        while (running < PARALLEL) {
            val item = waiting.removeFirstOrNull() ?: break
            running++
            started.add(item)
        }
        return started
    }

    /** Один трек закончился. [error] — текст ошибки при [DownloadDone.Failed]. */
    fun finish(done: DownloadDone, error: String? = null) {
        running = maxOf(running - 1, 0)
        when (done) {
            DownloadDone.Saved -> saved++
            DownloadDone.Existed -> existed++
            DownloadDone.Skipped, DownloadDone.Cancelled -> skipped++
            DownloadDone.Failed -> {
                failed++
                if (firstError == null) firstError = error
            }
        }
    }

    /** Ничего не идёт и не ждёт. */
    fun isIdle(): Boolean = running == 0 && waiting.isEmpty()

    /** Закончено и всего: для «Сохраняется N из M». */
    fun counts(): Pair<Int, Int> = (saved + existed + skipped + failed) to total

    /** «Сохраняется N из M…» (N — номер трека, который идёт). */
    fun progressText(): String {
        val (done, all) = counts()
        return "Сохраняется ${minOf(done + 1, all)} из $all…"
    }

    /** Итог пачки: «Сохранено файлами: N, пропущено: K» (и ошибки, если были; после отмены — с пометкой). */
    fun summary(): String {
        val text = StringBuilder()
        if (cancelled) text.append("Сохранение отменено. ")
        text.append("Сохранено файлами: $saved, пропущено: ${existed + skipped}")
        if (failed > 0) {
            text.append(", не удалось $failed ${tracksWord(failed)}")
            firstError?.let { text.append(": ").append(it) }
        }
        return text.toString()
    }

    /** Сбрасывает счётчики после показа итога, если очередь пуста. */
    fun resetIfIdle() {
        if (!isIdle()) return
        total = 0
        saved = 0
        existed = 0
        skipped = 0
        failed = 0
        cancelled = false
        firstError = null
    }

    /**
     * Очередь отменена (например, токен перестал действовать): ожидающие треки
     * выброшены, идущие закончатся сами.
     */
    fun clearWaiting() {
        total = maxOf(total - waiting.size, 0)
        waiting.clear()
    }

    /** Отмена пользователем: как [clearWaiting], плюс итог «Сохранение отменено…». */
    fun cancel() {
        clearWaiting()
        cancelled = true
    }

    companion object {
        /** Сколько треков качается одновременно. */
        const val PARALLEL = 2
    }
}
