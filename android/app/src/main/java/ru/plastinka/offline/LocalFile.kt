package ru.plastinka.offline

import ru.plastinka.download.FileReader
import ru.plastinka.download.FolderFile
import ru.plastinka.download.WriteMode
import java.io.File
import java.io.FileOutputStream
import java.io.OutputStream
import java.io.RandomAccessFile

/** Обычный файл приложения под видом файла общего загрузчика: приёмник временной загрузки. */
internal class LocalFile(private val file: File) : FolderFile {
    override val name: String get() = file.name
    override val canRename: Boolean = true

    override fun openWrite(mode: WriteMode): OutputStream = FileOutputStream(file, mode == WriteMode.Append)

    override fun openRead(): FileReader {
        val input = RandomAccessFile(file, "r")
        return object : FileReader {
            override val size: Long get() = input.length()

            override fun read(position: Long, into: ByteArray, offset: Int, length: Int): Int {
                input.seek(position)
                return input.read(into, offset, length)
            }

            override fun close() = input.close()
        }
    }

    override fun rename(newName: String): FolderFile {
        val target = File(file.parentFile, newName)
        if (!file.renameTo(target)) throw java.io.IOException("файл не переименован")
        return LocalFile(target)
    }

    override fun delete(): Boolean = file.delete()
}
