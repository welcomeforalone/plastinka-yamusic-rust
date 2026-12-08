package ru.plastinka.download

import java.io.OutputStream

/**
 * Чтение с произвольного места. Ядро скачивания читает исходник кусками и не берёт
 * файл в память целиком. На Android реализация будет на `FileChannel`.
 */
interface RandomRead {
    val size: Long

    /**
     * Читает до [length] байт с позиции [position] в [into] со смещения [offset].
     * Возвращает число прочитанных байт; меньше [length] — только у конца файла,
     * 0 — конец файла или неверные аргументы. Ввод-вывод может бросить `IOException`.
     */
    fun read(position: Long, into: ByteArray, offset: Int, length: Int): Int
}

/** Реализация на массиве: для тестов и маленьких кусков. */
class ByteArrayRead(private val data: ByteArray) : RandomRead {
    override val size: Long get() = data.size.toLong()

    override fun read(position: Long, into: ByteArray, offset: Int, length: Int): Int {
        if (position < 0 || position >= data.size || length <= 0 || offset < 0 || offset > into.size - length) {
            return 0
        }
        val count = minOf(length.toLong(), data.size - position).toInt()
        System.arraycopy(data, position.toInt(), into, offset, count)
        return count
    }
}

/** Читает ровно [length] байт; `false`, если файл кончился раньше. */
fun RandomRead.readFully(position: Long, into: ByteArray, offset: Int, length: Int): Boolean {
    if (position < 0 || length < 0 || offset < 0 || offset > into.size - length) return false
    var done = 0
    while (done < length) {
        val got = read(position + done, into, offset + done, length - done)
        if (got <= 0) return false
        done += got
    }
    return true
}

/** Блок из [length] байт; файл кончился раньше — [FormatException]. */
fun RandomRead.readExactly(position: Long, length: Int): ByteArray {
    if (length < 0 || position < 0 || position > size - length) throw FormatException(FormatTexts.TRUNCATED)
    val bytes = ByteArray(length)
    if (!readFully(position, bytes, 0, length)) throw FormatException(FormatTexts.TRUNCATED)
    return bytes
}

private const val COPY_BUFFER = 64 * 1024

/** Копирует [length] байт с позиции [position] в [out] кусками. */
fun RandomRead.copyRange(position: Long, length: Long, out: OutputStream) {
    if (length < 0 || position < 0 || position > size - length) throw FormatException(FormatTexts.TRUNCATED)
    val buffer = ByteArray(COPY_BUFFER)
    var left = length
    var at = position
    while (left > 0) {
        val chunk = minOf(left, buffer.size.toLong()).toInt()
        if (!readFully(at, buffer, 0, chunk)) throw FormatException(FormatTexts.TRUNCATED)
        out.write(buffer, 0, chunk)
        at += chunk
        left -= chunk
    }
}
