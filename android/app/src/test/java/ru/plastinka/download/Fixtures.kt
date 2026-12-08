package ru.plastinka.download

/** Синтетические байты для тестов: mp4 с FLAC, FLAC, MP3 и ID3. Настоящего звука нет. */

internal fun atom(name: String, vararg parts: ByteArray): ByteArray = box(name, parts.fold(Out()) { acc, p -> acc.bytes(p) }.toByteArray())

/** Полный бокс: версия, флаги и содержимое. */
internal fun full(name: String, vararg parts: ByteArray, flags: Int = 0, version: Int = 0): ByteArray =
    atom(name, Out().u8(version).u24(flags).toByteArray(), *parts)

internal fun u32s(vararg values: Long): ByteArray = values.fold(Out()) { acc, v -> acc.u32(v) }.toByteArray()

internal fun u32s(vararg values: Int): ByteArray = values.fold(Out()) { acc, v -> acc.u32(v) }.toByteArray()

internal fun fakeFrame(number: Int, extra: Int = number): ByteArray {
    val frame = ByteArray(5 + 20 + extra) { number.toByte() }
    frame[0] = 0xFF.toByte()
    frame[1] = 0xF8.toByte()
    frame[2] = 0xC9.toByte()
    frame[3] = 0x18
    return frame
}

internal fun sampleInfo(total: Long = 441_000, rate: Int = 44_100): StreamInfo =
    StreamInfo(4096, 4096, 1000, 12_345, rate, 2, 16, total, ByteArray(16) { 7 })

internal fun concat(parts: List<ByteArray>): ByteArray = parts.fold(Out()) { acc, p -> acc.bytes(p) }.toByteArray()

internal fun indexOf(data: ByteArray, needle: ByteArray, from: Int = 0): Int {
    outer@ for (i in from..data.size - needle.size) {
        for (j in needle.indices) if (data[i + j] != needle[j]) continue@outer
        return i
    }
    return -1
}

/** Как собрать раскладку фрагментов. */
internal class FragMode(
    /** `tfhd` с base-data-offset (абсолютное смещение `moof`). */
    val explicitBase: Boolean = false,
    /** Флаг default-base-is-moof. */
    val defaultBaseIsMoof: Boolean = false,
    /** Длительность по умолчанию в `tfhd` (иначе в каждом отсчёте `trun`). */
    val defaultDurationInTfhd: Boolean = false,
    /** Размер по умолчанию в `tfhd`: кадры должны быть одного размера. */
    val defaultSizeInTfhd: Boolean = false,
    /** Длительность и размер по умолчанию в `trex` (кадры одного размера), в `tfhd` и `trun` их нет. */
    val trexDefaults: Boolean = false,
    /** Таблица произвольного доступа в конце файла. */
    val mfra: Boolean = false,
    /** Сколько кадров на фрагмент. */
    val perFragment: Int = 2,
)

internal object Mp4Fixture {
    const val TICKS = 4096

    private fun dfLa(info: ByteArray): ByteArray =
        atom("dfLa", Out().u32(0).u8(0x80).u24(34).bytes(info).toByteArray())

    /** Звуковой образец `fLaC` или другой: резерв, индекс, версия 0, каналы, бит, частота 16.16. */
    fun entry(type: String, rate: Int, dfLaBox: ByteArray?): ByteArray {
        val body = Out().bytes(ByteArray(6)).u16(1).bytes(ByteArray(8)).u16(2).u16(16).bytes(ByteArray(4)).u32(rate.toLong() shl 16)
        if (dfLaBox != null) body.bytes(dfLaBox)
        return atom(type, body.toByteArray())
    }

    private fun trak(stbl: ByteArray, id: Int, rate: Int, durationTicks: Long): ByteArray {
        val minf = atom("minf", full("smhd", ByteArray(4)), atom("dinf"), stbl)
        val hdlr = full("hdlr", Out().u32(0).ascii("soun").bytes(ByteArray(12)).u8(0).toByteArray())
        val mdhd = full("mdhd", u32s(0, 0, rate.toLong(), durationTicks, 0x55C40000L))
        val mdia = atom("mdia", mdhd, hdlr, minf)
        val tkhd = full("tkhd", u32s(0, 0, id.toLong(), 0, durationTicks), ByteArray(8 + 2 + 2 + 2 + 2 + 36 + 8))
        return atom("trak", tkhd, mdia)
    }

    private fun mvhd(): ByteArray =
        full("mvhd", u32s(0, 0, 1000, 1000), u32s(0x00010000), byteArrayOf(1, 0), ByteArray(10 + 36 + 24), u32s(2))

    private fun ftyp(): ByteArray = atom("ftyp", "isom".toByteArray(), u32s(0x200), "isomiso2mp41".toByteArray())

    /**
     * Обычный mp4 с одной дорожкой. [info] — STREAMINFO для `dfLa` (`null` — бокса нет).
     * [moovFirst] — `moov` перед `mdat`; [wide] — `co64`; [perChunk] — отсчётов в куске.
     * [firstByte] портит первый байт данных. [entryType] — тип образца.
     */
    fun plain(
        frames: List<ByteArray>,
        info: StreamInfo? = sampleInfo(),
        moovFirst: Boolean = true,
        wide: Boolean = false,
        perChunk: Int = frames.size.coerceAtLeast(1),
        firstByte: Int? = null,
        entryType: String = "fLaC",
        timescale: Int = 44_100,
        withStts: Boolean = true,
    ): ByteArray {
        val count = frames.size
        val chunks = frames.chunked(perChunk)
        fun moov(base: Long): ByteArray {
            val dfLaBox = info?.toBytes()?.let { dfLa(it) }
            val stsd = full("stsd", u32s(1), entry(entryType, 44_100, dfLaBox))
            val stts = full("stts", if (withStts && count > 0) u32s(1, count, TICKS) else u32s(0))
            // Записи stsc: первый размер куска и, если последний кусок короче, ещё одна запись.
            val runs = ArrayList<ByteArray>()
            if (count > 0) runs.add(u32s(1, chunks.first().size, 1))
            if (count > 0 && chunks.last().size != chunks.first().size) runs.add(u32s(chunks.size, chunks.last().size, 1))
            val stsc = full("stsc", u32s(runs.size), concat(runs))
            val stsz = full("stsz", u32s(0, count), concat(frames.map { u32s(it.size) }))
            var at = base
            val offsets = chunks.map { chunk ->
                val here = at
                at += chunk.sumOf { it.size }
                here
            }
            val table = if (wide) {
                full("co64", u32s(offsets.size), offsets.fold(Out()) { acc, v -> acc.u64(v) }.toByteArray())
            } else {
                full("stco", u32s(offsets.size), concat(offsets.map { u32s(it) }))
            }
            val stbl = atom("stbl", stsd, stts, stsc, stsz, table)
            return atom("moov", mvhd(), trak(stbl, 1, timescale, count.toLong() * TICKS))
        }
        val ftyp = ftyp()
        val payload = concat(frames)
        val mdatHeader = 8
        val moovSize = moov(0).size
        val dataStart = ftyp.size + (if (moovFirst) moovSize else 0) + mdatHeader
        val mdat = atom("mdat", payload)
        val real = moov(dataStart.toLong())
        val out = if (moovFirst) concat(listOf(ftyp, real, mdat)) else concat(listOf(ftyp, mdat, real))
        if (firstByte != null && payload.isNotEmpty()) out[dataStart] = firstByte.toByte()
        return out
    }

    /** Фрагментированный mp4: `moov` без отсчётов, затем пары `moof` + `mdat`. */
    fun fragmented(frames: List<ByteArray>, mode: FragMode = FragMode(), info: StreamInfo? = sampleInfo()): ByteArray {
        val dfLaBox = info?.toBytes()?.let { dfLa(it) }
        val stsd = full("stsd", u32s(1), entry("fLaC", 44_100, dfLaBox))
        val empty = atom(
            "stbl", stsd, full("stts", u32s(0)), full("stsc", u32s(0)),
            full("stsz", u32s(0, 0)), full("stco", u32s(0)),
        )
        val trexSize = if (mode.trexDefaults) frames.firstOrNull()?.size ?: 0 else 0
        val trexDur = if (mode.trexDefaults) TICKS else 0
        val trex = full("trex", u32s(1, 1, trexDur, trexSize, 0))
        val moov = atom("moov", mvhd(), trak(empty, 1, 44_100, 0), atom("mvex", trex))
        val out = Out().bytes(ftyp()).bytes(moov)
        val moofOffsets = ArrayList<Long>()
        for (group in frames.chunked(mode.perFragment)) {
            val start = out.size.toLong()
            moofOffsets.add(start)
            val moof = moof(start, group, mode)
            out.bytes(moof).bytes(atom("mdat", concat(group)))
        }
        if (mode.mfra) {
            val tfra = full(
                "tfra",
                u32s(1, 0, moofOffsets.size),
                concat(moofOffsets.map { Out().u32(0).u32(it).u8(1).u8(1).u8(1).toByteArray() }),
            )
            val mfraSize = 8 + tfra.size + 16
            val mfro = full("mfro", u32s(mfraSize))
            out.bytes(atom("mfra", tfra, mfro))
        }
        return out.toByteArray()
    }

    private fun moof(start: Long, group: List<ByteArray>, mode: FragMode): ByteArray {
        var flags = 0
        if (mode.explicitBase) flags = flags or 0x1
        if (mode.defaultDurationInTfhd) flags = flags or 0x8
        if (mode.defaultSizeInTfhd) flags = flags or 0x10
        if (mode.defaultBaseIsMoof) flags = flags or 0x20000
        val tfhdBody = Out().u32(1)
        if (mode.explicitBase) tfhdBody.u64(start)
        if (mode.defaultDurationInTfhd) tfhdBody.u32(TICKS)
        if (mode.defaultSizeInTfhd) tfhdBody.u32(group.first().size)
        val tfhd = full("tfhd", tfhdBody.toByteArray(), flags = flags)
        // trun: смещение данных; размер и длительность по флагам.
        var trunFlags = 0x1
        val perSampleDuration = !mode.defaultDurationInTfhd && !mode.trexDefaults
        val perSampleSize = !mode.defaultSizeInTfhd && !mode.trexDefaults
        if (perSampleDuration) trunFlags = trunFlags or 0x100
        if (perSampleSize) trunFlags = trunFlags or 0x200
        fun trun(dataOffset: Int): ByteArray {
            val body = Out().u32(group.size).u32(dataOffset)
            for (frame in group) {
                if (perSampleDuration) body.u32(TICKS)
                if (perSampleSize) body.u32(frame.size)
            }
            return full("trun", body.toByteArray(), flags = trunFlags)
        }
        val tfdt = full("tfdt", u32s(0))
        val mfhd = full("mfhd", u32s(1))
        val size = atom("moof", mfhd, atom("traf", tfhd, tfdt, trun(0))).size
        // Данные идут сразу за moof и заголовком mdat (8 байт).
        return atom("moof", mfhd, atom("traf", tfhd, tfdt, trun(size + 8)))
    }

    /** Кадры, которые видит разбор: по списку отсчётов. */
    fun samplesOf(file: ByteArray): List<ByteArray> {
        val source = ByteArrayRead(file)
        val list = Mp4.readFlacTrack(source).samples
        return (0 until list.count).map { i -> source.readExactly(list.offsets[i], list.sizes[i]) }
    }
}

// --------------------------------------------------------------- FLAC и MP3

internal class FlacBlock(val type: Int, val last: Boolean, val data: ByteArray)

internal class ParsedFlac(val blocks: List<FlacBlock>, val frames: ByteArray)

internal fun parseFlac(file: ByteArray): ParsedFlac {
    check(String(file, 0, 4, Charsets.ISO_8859_1) == "fLaC")
    val bin = Bin(file)
    var at = 4
    val blocks = ArrayList<FlacBlock>()
    while (true) {
        val head = bin.u8(at)
        val length = bin.u24(at + 1)
        blocks.add(FlacBlock(head and 0x7F, head and 0x80 != 0, bin.bytes(at + 4, length)))
        at += 4 + length
        if (head and 0x80 != 0) break
    }
    return ParsedFlac(blocks, file.copyOfRange(at, file.size))
}

/** Разбор VORBIS_COMMENT назад: поставщик и пары «ключ=значение». */
internal fun parseVorbis(data: ByteArray): Pair<String, List<String>> {
    fun le(at: Int) = (data[at].toInt() and 0xFF) or ((data[at + 1].toInt() and 0xFF) shl 8) or
        ((data[at + 2].toInt() and 0xFF) shl 16) or ((data[at + 3].toInt() and 0xFF) shl 24)
    var at = 0
    val vendorLen = le(at)
    at += 4
    val vendor = String(data, at, vendorLen, Charsets.UTF_8)
    at += vendorLen
    val n = le(at)
    at += 4
    val items = ArrayList<String>()
    repeat(n) {
        val len = le(at)
        at += 4
        items.add(String(data, at, len, Charsets.UTF_8))
        at += len
    }
    check(at == data.size)
    return vendor to items
}

internal fun nativeFlac(frames: List<ByteArray>, extraBlocks: List<Pair<Int, ByteArray>> = emptyList(), info: StreamInfo = sampleInfo()): ByteArray {
    val blocks = listOf(FlacTags.TYPE_STREAMINFO to checkNotNull(info.toBytes())) + extraBlocks
    val out = Out().ascii("fLaC")
    for ((i, block) in blocks.withIndex()) {
        out.bytes(FlacTags.header(block.first, block.second.size, i == blocks.lastIndex)).bytes(block.second)
    }
    for (frame in frames) out.bytes(frame)
    return out.toByteArray()
}

internal fun mp3Bytes(frames: Int = 20): ByteArray {
    val out = Out()
    repeat(frames) {
        out.bytes(byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0))
        out.bytes(ByteArray(413) { (it % 251).toByte() })
    }
    return out.toByteArray()
}

internal fun adtsBytes(): ByteArray = byteArrayOf(0xFF.toByte(), 0xF1.toByte(), 0x50, 0x80.toByte()) + ByteArray(300) { 9 }

internal fun jpegBytes(): ByteArray = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xE0.toByte()) + ByteArray(64)

/** JPEG с заголовком SOF0: высота 300, ширина 500, 3 компоненты, 8 бит. */
internal fun jpegWithSize(): ByteArray = Out()
    .u8(0xFF).u8(0xD8)
    .u8(0xFF).u8(0xE0).u16(4).u16(0)
    .u8(0xFF).u8(0xC0).u16(17).u8(8).u16(300).u16(500).u8(3).bytes(ByteArray(9))
    .u8(0xFF).u8(0xD9)
    .toByteArray()

/** PNG с заголовком IHDR: 640 × 480, 8 бит, RGBA. */
internal fun pngWithSize(): ByteArray = Out()
    .u8(0x89).ascii("PNG").u8(0x0D).u8(0x0A).u8(0x1A).u8(0x0A)
    .u32(13).ascii("IHDR").u32(640).u32(480).u8(8).u8(6).u8(0).u8(0).u8(0).u32(0)
    .toByteArray()

internal fun sampleTags(cover: Cover? = Cover.fromBytes(jpegBytes())): Tags = Tags(
    title = "Дурак и молния",
    artist = "Король и Шут",
    album = "Камнем по голове",
    year = 1996,
    number = 13,
    cover = cover,
)

internal fun runTranscode(file: ByteArray, codec: String?, tags: Tags = sampleTags()): Pair<TranscodeResult, ByteArray> {
    val out = java.io.ByteArrayOutputStream()
    val result = transcode(ByteArrayRead(file), codec, tags, out)
    return result to out.toByteArray()
}
