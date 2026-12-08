package ru.plastinka.download.platform

import android.content.ContentResolver
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import ru.plastinka.download.DownloadFolder
import ru.plastinka.download.FILE_MIME
import ru.plastinka.download.FileReader
import ru.plastinka.download.FolderException
import ru.plastinka.download.FolderFile
import ru.plastinka.download.FolderProblem
import ru.plastinka.download.WriteMode
import java.io.BufferedOutputStream
import java.io.FileInputStream
import java.io.FileNotFoundException
import java.io.IOException
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel

/**
 * Папка, выбранная через системный выбор папки (SAF). Каждый вызов `DocumentsContract` в
 * `try/catch`: для приложения с `targetSdk >= 26` помощники пробрасывают исключения провайдера
 * (`docs/api/android-download.md`, раздел 4). Тексты ошибок без адресов и без текста исключений.
 */
class SafFolder(private val resolver: ContentResolver, private val tree: Uri) : DownloadFolder {
    private val treeDocId: String get() = DocumentsContract.getTreeDocumentId(tree)

    private val parent: Uri get() = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId)

    override fun check() {
        val granted = resolver.persistedUriPermissions.any { it.uri == tree && it.isWritePermission && it.isReadPermission }
        if (!granted) throw gone()
        list()
    }

    override fun list(): List<FolderFile> {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, treeDocId)
        val projection = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_FLAGS)
        val out = ArrayList<FolderFile>()
        try {
            val cursor = resolver.query(children, projection, null, null, null) ?: throw gone()
            cursor.use {
                while (it.moveToNext()) {
                    val id = it.getString(0) ?: continue
                    val name = it.getString(1) ?: continue
                    if (it.getString(2) == Document.MIME_TYPE_DIR) continue
                    val flags = it.getInt(3)
                    out.add(SafFile(DocumentsContract.buildDocumentUriUsingTree(tree, id), name, flags))
                }
            }
        } catch (e: FolderException) {
            throw e
        } catch (e: Exception) {
            throw map(e)
        }
        return out
    }

    override fun create(name: String): FolderFile {
        val uri = try {
            DocumentsContract.createDocument(resolver, parent, FILE_MIME, name)
        } catch (e: Exception) {
            throw map(e)
        } ?: throw FolderException(FolderProblem.Other, "не удалось создать файл в папке")
        // Имя и флаги уже созданного документа: провайдер мог изменить имя.
        return describe(uri) ?: throw FolderException(FolderProblem.Other, "не удалось создать файл в папке")
    }

    private fun describe(uri: Uri): SafFile? = try {
        resolver.query(uri, arrayOf(Document.COLUMN_DISPLAY_NAME, Document.COLUMN_FLAGS), null, null, null)?.use {
            if (it.moveToFirst()) SafFile(uri, it.getString(0) ?: return null, it.getInt(1)) else null
        }
    } catch (e: Exception) {
        null
    }

    private fun gone() = FolderException(FolderProblem.Inaccessible, "папка недоступна, выберите её снова")

    private fun map(e: Exception): FolderException = when {
        e is FolderException -> e
        e is SecurityException || e is FileNotFoundException -> gone()
        e is IOException && (e.message.orEmpty().contains("ENOSPC") || e.message.orEmpty().contains("No space left", ignoreCase = true)) ->
            FolderException(FolderProblem.NoSpace, "не хватает места на устройстве")
        else -> FolderException(FolderProblem.Other, "не удалось записать файл: ${e.javaClass.simpleName}")
    }

    private inner class SafFile(val uri: Uri, override val name: String, private val flags: Int) : FolderFile {
        override val canRename: Boolean get() = flags and Document.FLAG_SUPPORTS_RENAME != 0

        override fun openWrite(mode: WriteMode): OutputStream {
            val stream = try {
                resolver.openOutputStream(uri, if (mode == WriteMode.Truncate) "wt" else "wa")
            } catch (e: Exception) {
                throw map(e)
            } ?: throw FolderException(FolderProblem.Other, "не удалось открыть файл для записи")
            return BufferedOutputStream(stream, 64 * 1024)
        }

        override fun openRead(): FileReader {
            val pfd = try {
                resolver.openFileDescriptor(uri, "r")
            } catch (e: Exception) {
                throw map(e)
            } ?: throw FolderException(FolderProblem.Other, "не удалось открыть файл для чтения")
            return try {
                ChannelReader(pfd)
            } catch (e: Exception) {
                pfd.close()
                throw map(e)
            }
        }

        override fun rename(newName: String): FolderFile {
            val renamed = try {
                DocumentsContract.renameDocument(resolver, uri, newName)
            } catch (e: Exception) {
                throw map(e)
            } ?: throw FolderException(FolderProblem.Other, "не удалось переименовать файл")
            return describe(renamed) ?: SafFile(renamed, newName, flags)
        }

        override fun delete(): Boolean = try {
            DocumentsContract.deleteDocument(resolver, uri)
        } catch (e: Exception) {
            false
        }
    }

    /** Чтение с произвольного места через `FileChannel` дескриптора (нужен провайдер с перематываемым файлом). */
    private class ChannelReader(private val pfd: ParcelFileDescriptor) : FileReader {
        private val input = FileInputStream(pfd.fileDescriptor)
        private val channel: FileChannel = input.channel
        override val size: Long = channel.size()

        override fun read(position: Long, into: ByteArray, offset: Int, length: Int): Int {
            if (position < 0 || position >= size || length <= 0 || offset < 0 || offset > into.size - length) return 0
            val n = channel.read(ByteBuffer.wrap(into, offset, length), position)
            return if (n < 0) 0 else n
        }

        override fun close() {
            try {
                input.close()
            } finally {
                pfd.close()
            }
        }
    }
}
