package ru.plastinka.data

/**
 * Итог прогона по источникам. Ровно одно из [result] и [error] непусто.
 * [clean] — ни один источник в прогоне не дал ошибки: такой итог можно кэшировать.
 */
internal class Resolution(
    val result: LyricsResult?,
    val error: LyricsException?,
    val clean: Boolean,
) {
    /** Итог или ошибка исключением. */
    fun unwrap(): LyricsResult = result ?: throw error ?: LyricsException(LYRICS_BAD_ANSWER)
}

/** Ответ одного источника: результат или ошибка. */
private class Attempt(val result: LyricsResult?, val error: LyricsException?)

private suspend fun attempt(source: suspend () -> LyricsResult): Attempt =
    try {
        Attempt(source(), null)
    } catch (e: LyricsException) {
        // CancellationException сюда не попадает: отмена идёт дальше.
        Attempt(null, e)
    }

/** Текст с метками времени, а не обычный. */
private fun LyricsResult.isSynced(): Boolean =
    this is LyricsResult.Found && !lyrics.synced.isNullOrEmpty()

/**
 * Порядок источников как на десктопе (`lyrics/mod.rs`, `resolve` и `resolve_synced`).
 * Яндекс: с метками — сразу итог; обычный текст — запасной, LRCLib может дать лучше.
 * LRCLib — только при [lrclib]. Genius — только при [genius] и только если итог пока «нет
 * текста» либо ошибка (кроме «войдите заново»). Ошибка Яндекса главнее ошибки LRCLib.
 * [hint] «текста нет» — Яндекс не спрашиваем. Ошибки источников — [LyricsException].
 */
suspend fun resolve(
    hint: LyricsHint?,
    lrclib: Boolean,
    genius: Boolean,
    fromYandex: suspend () -> LyricsResult,
    fromLrclib: suspend () -> LyricsResult,
    fromGenius: suspend () -> LyricsResult,
): LyricsResult = resolveRun(hint, lrclib, genius, fromYandex, fromLrclib, fromGenius).unwrap()

internal suspend fun resolveRun(
    hint: LyricsHint?,
    lrclib: Boolean,
    genius: Boolean,
    fromYandex: suspend () -> LyricsResult,
    fromLrclib: suspend () -> LyricsResult,
    fromGenius: suspend () -> LyricsResult,
): Resolution {
    var failed = false

    // Шаг А. Яндекс.
    var plainFallback: LyricsResult? = null
    var yandexError: LyricsException? = null
    if (hint?.isEmpty != true) {
        val answer = attempt(fromYandex)
        val result = answer.result
        when {
            answer.error != null -> {
                failed = true
                yandexError = answer.error
            }
            result != null && result.isSynced() -> return Resolution(result, null, clean = true)
            result is LyricsResult.Found -> plainFallback = result
            // Missing; «без слов» у Яндекса не бывает — считаем «нет текста».
            else -> {}
        }
    }

    // Шаг Б. LRCLib.
    var result: LyricsResult? = null
    var error: LyricsException? = null
    if (!lrclib) {
        result = plainFallback
        if (result == null) {
            error = yandexError
            if (error == null) result = LyricsResult.Missing
        }
    } else {
        val answer = attempt(fromLrclib)
        val own = answer.result
        if (answer.error != null) failed = true
        if (plainFallback != null) {
            // Запасной текст берём вместо LRCLib, только если там текст с метками.
            result = if (own != null && own.isSynced()) own else plainFallback
        } else if (answer.error != null) {
            error = yandexError ?: answer.error
        } else if (own == LyricsResult.Missing && yandexError != null) {
            // Сбой Яндекса не выдаём за «текста нет».
            error = yandexError
        } else {
            result = own ?: LyricsResult.Missing
        }
    }

    // Шаг В. Genius: «нет текста» или ошибка, но не «войдите заново».
    val wanted = genius && (result == LyricsResult.Missing || (error != null && !error.relogin))
    if (wanted) {
        val answer = attempt(fromGenius)
        val own = answer.result
        when {
            answer.error != null -> {
                failed = true
                // Раньше стоящая ошибка главнее; «нет текста» заменяется ошибкой Genius.
                if (error == null) {
                    error = answer.error
                    result = null
                }
            }
            own is LyricsResult.Found || own == LyricsResult.Instrumental -> {
                result = own
                error = null
            }
            else -> {}
        }
    }
    return Resolution(result, error, clean = !failed)
}

/** Ключ кэша: оба переключателя и номер трека (смена настройки не отдаёт устаревший итог). */
internal fun lyricsCacheKey(lrclib: Boolean, genius: Boolean, trackId: String): String =
    "${if (lrclib) "L" else "-"}${if (genius) "G" else "-"}:$trackId"

/** Кэш итогов в памяти, по порядку обращений. На диск ничего не пишется. */
internal class LyricsCache(private val size: Int) {
    private val map = object : LinkedHashMap<String, LyricsResult>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, LyricsResult>?): Boolean =
            this.size > this@LyricsCache.size
    }

    fun get(key: String): LyricsResult? = synchronized(map) { map[key] }

    /**
     * Итог из кэша либо прогон [run]. В кэш кладётся только итог без единой ошибки;
     * ошибка в кэш не попадает никогда и выбрасывается исключением.
     */
    suspend fun load(key: String, run: suspend () -> Resolution): LyricsResult {
        get(key)?.let { return it }
        val resolution = run()
        val result = resolution.unwrap()
        if (resolution.clean) synchronized(map) { map[key] = result }
        return result
    }
}
