package ru.plastinka.download

/**
 * Имя файла скачанного трека: «Исполнитель — Название.расширение». Порт `name.rs`
 * десктопа, правила те же.
 */
object DownloadName {
    /** Символы, которые нельзя в имени файла в Windows (имена должны открываться везде). */
    private const val FORBIDDEN = "<>:\"/\\|?*"

    /** Предел имени без расширения: в символах (кодовых точках) и в байтах UTF-8. */
    const val MAX_CHARS = 120
    const val MAX_BYTES = 200

    /** Разделитель исполнителя и названия. */
    const val SEPARATOR = " — "

    /** Имя, если после чистки ничего не осталось. */
    const val FALLBACK = "Трек"

    private fun isWhitespace(cp: Int): Boolean =
        Character.isWhitespace(cp) || Character.isSpaceChar(cp)

    private fun isControl(cp: Int): Boolean = Character.getType(cp) == Character.CONTROL.toInt()

    /**
     * Часть имени без запрещённых символов: они и управляющие знаки заменены на «_»,
     * подряд идущие пробелы слиты, края обрезаны.
     */
    private fun cleanPart(text: String): String {
        val out = StringBuilder()
        var pendingSpace = false
        var i = 0
        while (i < text.length) {
            val cp = text.codePointAt(i)
            i += Character.charCount(cp)
            val mapped = if (isControl(cp) || (cp < 128 && FORBIDDEN.indexOf(cp.toChar()) >= 0)) '_'.code else cp
            if (isWhitespace(mapped)) {
                pendingSpace = out.isNotEmpty()
            } else {
                if (pendingSpace) out.append(' ')
                pendingSpace = false
                out.appendCodePoint(mapped)
            }
        }
        return out.toString()
    }

    private fun utf8Len(cp: Int): Int = when {
        cp < 0x80 -> 1
        cp < 0x800 -> 2
        cp < 0x10000 -> 3
        else -> 4
    }

    /** Обрезает по символам и байтам, не разрывая символ, и убирает пробелы и точки в конце. */
    private fun limit(text: String): String {
        val out = StringBuilder()
        var chars = 0
        var bytes = 0
        var i = 0
        while (i < text.length && chars < MAX_CHARS) {
            val cp = text.codePointAt(i)
            i += Character.charCount(cp)
            bytes += utf8Len(cp)
            if (bytes > MAX_BYTES) break
            out.appendCodePoint(cp)
            chars++
        }
        return out.toString().trimEnd(' ', '.')
    }

    /** Имя без расширения: «Исполнитель — Название». Пустое — «Трек». */
    fun fileStem(artists: String, title: String): String {
        val joined = cleanPart(artists) + SEPARATOR + cleanPart(title)
        val stem = limit(joined.trimStart(' ', '.'))
        // Всегда есть « — », так что зарезервированное имя Windows («CON») не выйдет.
        return stem.ifEmpty { FALLBACK }
    }

    /** Полное имя: [stem] и расширение без точки. */
    fun fileName(stem: String, extension: String): String = "$stem.$extension"
}
