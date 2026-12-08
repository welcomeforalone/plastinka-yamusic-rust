package ru.plastinka.download

/**
 * Тег ID3v2.3 для MP3 и AAC (ADTS). Размер тега — syncsafe (по 7 бит в байте), размеры
 * кадров — обычные 32 бита. Текст в UTF-16 с BOM (кодировка 1). Обложка — кадр APIC.
 */
internal object Id3Writer {
    /** Размер тега хранится в 28 битах. */
    private const val MAX_TAG = 0x0FFFFFFF
    private const val HEADER = 10

    /** Текстовый кадр: кодировка 1, BOM `FF FE`, UTF-16LE. */
    private fun textFrame(id: String, text: String): ByteArray {
        val body = Out().u8(1).u8(0xFF).u8(0xFE).bytes(text.toByteArray(Charsets.UTF_16LE)).toByteArray()
        return frame(id, body)
    }

    /** APIC: кодировка 0 (описание пустое, один нулевой байт), MIME, тип 3, данные. */
    private fun pictureFrame(cover: Cover): ByteArray {
        val body = Out().u8(0).ascii(cover.mime).u8(0).u8(3).u8(0).bytes(cover.data).toByteArray()
        return frame("APIC", body)
    }

    private fun frame(id: String, body: ByteArray): ByteArray =
        Out().ascii(id).u32(body.size).u16(0).bytes(body).toByteArray()

    private fun syncsafe(value: Int): ByteArray =
        byteArrayOf((value shr 21 and 0x7F).toByte(), (value shr 14 and 0x7F).toByte(), (value shr 7 and 0x7F).toByte(), (value and 0x7F).toByte())

    /** Весь тег (заголовок и кадры). Пустой массив — писать нечего. */
    fun build(tags: Tags): ByteArray {
        val frames = ArrayList<ByteArray>()
        if (tags.title.isNotBlank()) frames.add(textFrame("TIT2", tags.title))
        if (tags.artist.isNotBlank()) frames.add(textFrame("TPE1", tags.artist))
        tags.album?.takeIf { it.isNotBlank() }?.let { frames.add(textFrame("TALB", it)) }
        tags.year?.let { frames.add(textFrame("TYER", it.toString())) }
        tags.number?.let { frames.add(textFrame("TRCK", it.toString())) }
        val textSize = frames.sumOf { it.size }
        // Обложка не помещается в 28 бит размера — тег без неё.
        tags.cover?.let { cover ->
            val picture = pictureFrame(cover)
            if (textSize.toLong() + picture.size <= MAX_TAG) frames.add(picture)
        }
        if (frames.isEmpty()) return ByteArray(0)
        val size = frames.sumOf { it.size }
        val out = Out().ascii("ID3").u8(3).u8(0).u8(0).bytes(syncsafe(size))
        for (item in frames) out.bytes(item)
        return out.toByteArray()
    }

    /**
     * Сколько байт занимает ID3v2 в начале [source] (с учётом флага footer): их нужно
     * пропустить. 0 — тега нет. Тег с неверным размером или за границей файла —
     * [FormatException].
     */
    fun existingLength(source: RandomRead): Long {
        val head = ByteArray(HEADER)
        if (source.size < HEADER || !source.readFully(0, head, 0, HEADER)) return 0
        if (head[0] != 'I'.code.toByte() || head[1] != 'D'.code.toByte() || head[2] != '3'.code.toByte()) return 0
        var size = 0L
        for (i in 6..9) {
            val part = head[i].toInt() and 0xFF
            if (part >= 0x80) throw FormatException(FormatTexts.BAD_ID3)
            size = (size shl 7) or part.toLong()
        }
        val footer = if (head[5].toInt() and 0x10 != 0) HEADER else 0
        val total = HEADER + size + footer
        if (total > source.size) throw FormatException(FormatTexts.BAD_ID3)
        return total
    }
}
