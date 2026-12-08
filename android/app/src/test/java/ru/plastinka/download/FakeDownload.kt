package ru.plastinka.download

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/** Папка в памяти: ничего на диск не пишется. */
internal class FakeFolder(
    var canRename: Boolean = true,
    /** Каким станет имя после переименования (по умолчанию как просили). */
    var renameAs: (String) -> String = { it },
) : DownloadFolder {
    inner class File(override var name: String, var data: ByteArray = ByteArray(0)) : FolderFile {
        override val canRename: Boolean get() = this@FakeFolder.canRename

        override fun openWrite(mode: WriteMode): OutputStream {
            if (mode == WriteMode.Truncate) data = ByteArray(0)
            val file = this
            return object : OutputStream() {
                override fun write(b: Int) = write(byteArrayOf(b.toByte()), 0, 1)

                override fun write(b: ByteArray, off: Int, len: Int) {
                    onWrite(file, len)
                    writeFailure?.let { throw it }
                    file.data += b.copyOfRange(off, off + len)
                }
            }
        }

        override fun openRead(): FileReader {
            val snapshot = ByteArrayRead(data)
            return object : FileReader {
                override val size: Long get() = snapshot.size
                override fun read(position: Long, into: ByteArray, offset: Int, length: Int) =
                    snapshot.read(position, into, offset, length)

                override fun close() = Unit
            }
        }

        override fun rename(newName: String): FolderFile {
            renameFailure?.let { throw it }
            name = unique(renameAs(newName))
            return this
        }

        override fun delete(): Boolean {
            if (name in failDelete || this !in files) return false
            files.remove(this)
            return true
        }
    }

    val files = ArrayList<File>()
    var checkFailure: FolderException? = null
    var renameFailure: Exception? = null
    var writeFailure: IOException? = null
    var failDelete: Set<String> = emptySet()
    var onWrite: (File, Int) -> Unit = { _, _ -> }

    val names: List<String> get() = files.map { it.name }

    fun add(name: String, data: ByteArray = ByteArray(1)): File = File(name, data).also { files.add(it) }

    /** Как провайдер: занятое имя получает « (1)» перед расширением. */
    private fun unique(name: String): String {
        if (files.none { it.name == name }) return name
        val dot = name.lastIndexOf('.')
        val base = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        var n = 1
        while (files.any { it.name == "$base ($n)$ext" }) n++
        return "$base ($n)$ext"
    }

    override fun check() {
        checkFailure?.let { throw it }
    }

    override fun list(): List<FolderFile> = files.toList()

    override fun create(name: String): FolderFile = File(unique(name)).also { files.add(it) }
}

/** Тело ответа, которое обрывается после [failAfter] байт. */
internal fun body(data: ByteArray, failAfter: Int? = null, onRead: () -> Unit = {}): InputStream {
    val inner = ByteArrayInputStream(data)
    var served = 0
    return object : InputStream() {
        override fun read(): Int {
            val one = ByteArray(1)
            return if (read(one, 0, 1) < 0) -1 else one[0].toInt() and 0xFF
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            onRead()
            if (failAfter != null && served >= failAfter) throw IOException("обрыв")
            val limit = if (failAfter != null) minOf(len, failAfter - served) else len
            val n = inner.read(b, off, limit)
            if (n > 0) served += n
            return n
        }
    }
}

internal fun reply(
    data: ByteArray,
    status: Int = 200,
    contentRange: String? = null,
    type: String? = "audio/mpeg",
    failAfter: Int? = null,
    announce: Long = data.size.toLong(),
    onRead: () -> Unit = {},
) = HttpReply(status, contentRange, type, announce, body(data, failAfter, onRead))

internal class FakeNet(
    var link: (Int) -> LinkResult = { LinkResult.Url("https://storage/x", "mp3") },
    var meta: MetaResult = MetaResult.Ok(TrackMeta(1996, 13)),
    var cover: Cover? = null,
    var open: suspend (call: Int, from: Long) -> HttpReply,
) : DownloadNet {
    var linkCalls = 0
    val opens = ArrayList<Long>()

    override suspend fun soundLink(source: SoundSource): LinkResult = link(linkCalls++)

    override suspend fun open(url: String, from: Long): HttpReply {
        opens.add(from)
        return open(opens.size - 1, from)
    }

    override suspend fun trackMeta(trackId: String): MetaResult = meta

    override suspend fun cover(template: String): Cover? = cover
}

internal fun job(stem: String = "Артист — Песня", cover: String? = null) = DownloadJob(
    id = "42",
    source = SoundSource.Track("42"),
    label = "Артист — Песня",
    stem = stem,
    tags = Tags(title = "Песня", artist = "Артист", album = "Альбом"),
    cover = cover,
)

internal fun env(folder: DownloadFolder, net: DownloadNet, maxBytes: Long = MAX_DOWNLOAD_BYTES) =
    DownloadEnv(folder, net, backoffMs = listOf(0L, 0L, 0L), maxBytes = maxBytes)

internal fun concatBytes(vararg parts: ByteArray): ByteArray {
    val out = ByteArrayOutputStream()
    parts.forEach { out.write(it) }
    return out.toByteArray()
}
