package ru.plastinka.download

import java.io.ByteArrayOutputStream

/** Больше боксов на одном уровне не читаем: защита от зацикливания и бесконечных списков. */
internal const val MAX_BOXES = 2_000_000

/** `moov` больше этого не загружаем в память (таблицы отсчётов длинного трека — единицы мегабайт). */
internal const val MOOV_LIMIT = 128 * 1024 * 1024

/** `moof` и `mfra` больше этого не загружаем. */
internal const val FRAGMENT_LIMIT = 16 * 1024 * 1024

/** Глубина вложенности, глубже которой не заходим. */
internal const val MAX_DEPTH = 12

private fun bad(): Nothing = throw FormatException(FormatTexts.container("повреждённый бокс mp4"))

/** Байты, прочитанные в память, с проверкой границ: чужие данные не дают `IndexOutOfBounds`. */
internal class Bin(val data: ByteArray) {
    val size: Int get() = data.size

    fun has(at: Int, length: Long): Boolean = at >= 0 && length >= 0 && at.toLong() + length <= data.size

    fun has(at: Int, length: Int): Boolean = has(at, length.toLong())

    private fun need(at: Int, length: Int) {
        if (!has(at, length)) throw FormatException(FormatTexts.container("данные обрываются"))
    }

    fun u8(at: Int): Int {
        need(at, 1)
        return data[at].toInt() and 0xFF
    }

    fun u16(at: Int): Int {
        need(at, 2)
        return (u8(at) shl 8) or u8(at + 1)
    }

    fun u24(at: Int): Int {
        need(at, 3)
        return (u8(at) shl 16) or (u8(at + 1) shl 8) or u8(at + 2)
    }

    fun u32(at: Int): Long {
        need(at, 4)
        return (u8(at).toLong() shl 24) or (u8(at + 1).toLong() shl 16) or
            (u8(at + 2).toLong() shl 8) or u8(at + 3).toLong()
    }

    /** 32-битное значение, которое должно уместиться в `Int` (число элементов, размер). */
    fun u32i(at: Int): Int {
        val value = u32(at)
        if (value > Int.MAX_VALUE) bad()
        return value.toInt()
    }

    fun i32(at: Int): Int = u32(at).toInt()

    /** 64-битное значение без знака, не больше `Long.MAX_VALUE`. */
    fun u64(at: Int): Long {
        need(at, 8)
        val value = (u32(at) shl 32) or u32(at + 4)
        if (value < 0) bad()
        return value
    }

    fun fourcc(at: Int): String {
        need(at, 4)
        return String(data, at, 4, Charsets.ISO_8859_1)
    }

    fun bytes(at: Int, length: Int): ByteArray {
        need(at, length)
        return data.copyOfRange(at, at + length)
    }

    /**
     * Боксы на уровне `[from, to)`. Размер 0 — «до конца уровня», 1 — 64-битный размер.
     * Размер меньше заголовка или за границей уровня — [FormatException]. Меньше 8 байт
     * в хвосте уровня — конец списка.
     */
    fun boxes(from: Int, to: Int): List<MemBox> {
        if (from < 0 || to > data.size) bad()
        val out = ArrayList<MemBox>()
        var pos = from
        while (to - pos >= 8) {
            if (out.size >= MAX_BOXES) bad()
            val size32 = u32(pos)
            val type = fourcc(pos + 4)
            var header = 8
            val size: Long = when (size32) {
                0L -> (to - pos).toLong()
                1L -> {
                    header = 16
                    if (to - pos < 16) bad()
                    u64(pos + 8)
                }
                else -> size32
            }
            if (size < header || size > to - pos) bad()
            out.add(MemBox(type, pos, header, pos + size.toInt()))
            pos += size.toInt()
        }
        return out
    }

    fun children(parent: MemBox, skip: Int = 0): List<MemBox> = boxes(parent.payload + skip, parent.end)
}

/** Бокс в загруженном куске: тип, начало, длина заголовка и конец (не включая). */
internal class MemBox(val type: String, val start: Int, val header: Int, val end: Int) {
    val payload: Int get() = start + header
}

internal fun List<MemBox>.boxOf(type: String): MemBox? = firstOrNull { it.type == type }

/** Бокс верхнего уровня файла. */
internal class TopBox(val type: String, val start: Long, val header: Int, val end: Long) {
    val size: Long get() = end - start
}

/**
 * Боксы верхнего уровня [src]. Размер за границей файла или меньше заголовка —
 * [FormatException]. Хвост короче 8 байт игнорируется.
 */
internal fun scanTop(src: RandomRead): List<TopBox> {
    val out = ArrayList<TopBox>()
    val buffer = ByteArray(16)
    var pos = 0L
    val fileSize = src.size
    while (fileSize - pos >= 8) {
        if (out.size >= MAX_BOXES) bad()
        if (!src.readFully(pos, buffer, 0, 8)) throw FormatException(FormatTexts.TRUNCATED)
        val head = Bin(buffer)
        val size32 = head.u32(0)
        val type = head.fourcc(4)
        var header = 8
        val size: Long = when (size32) {
            0L -> fileSize - pos
            1L -> {
                header = 16
                if (fileSize - pos < 16 || !src.readFully(pos + 8, buffer, 8, 8)) bad()
                head.u64(8)
            }
            else -> size32
        }
        if (size < header || size > fileSize - pos) bad()
        out.add(TopBox(type, pos, header, pos + size))
        pos += size
    }
    return out
}

/** Весь бокс верхнего уровня в память; больше [limit] — ошибка. */
internal fun loadBox(src: RandomRead, box: TopBox, limit: Int): Bin {
    if (box.size > limit) throw FormatException(FormatTexts.container("бокс слишком большой"))
    return Bin(src.readExactly(box.start, box.size.toInt()))
}

/** Сборка байтов: числа big-endian и боксы. */
internal class Out {
    private val buffer = ByteArrayOutputStream()
    val size: Int get() = buffer.size()

    fun u8(value: Int): Out = apply { buffer.write(value and 0xFF) }
    fun u16(value: Int): Out = apply { u8(value shr 8).u8(value) }
    fun u24(value: Int): Out = apply { u8(value shr 16).u8(value shr 8).u8(value) }
    fun u32(value: Long): Out = apply { u8((value shr 24).toInt()).u8((value shr 16).toInt()).u8((value shr 8).toInt()).u8(value.toInt()) }
    fun u32(value: Int): Out = u32(value.toLong() and 0xFFFFFFFFL)
    fun u64(value: Long): Out = apply { u32(value ushr 32).u32(value and 0xFFFFFFFFL) }
    fun u32le(value: Int): Out = apply { u8(value).u8(value shr 8).u8(value shr 16).u8(value shr 24) }
    fun bytes(value: ByteArray): Out = apply { buffer.write(value) }
    fun bytes(value: ByteArray, from: Int, to: Int): Out = apply { buffer.write(value, from, to - from) }
    fun ascii(text: String): Out = bytes(text.toByteArray(Charsets.ISO_8859_1))
    fun toByteArray(): ByteArray = buffer.toByteArray()
}

/** Обычный бокс: размер, тип и содержимое. */
internal fun box(type: String, payload: ByteArray): ByteArray =
    Out().u32(payload.size + 8).ascii(type).bytes(payload).toByteArray()
