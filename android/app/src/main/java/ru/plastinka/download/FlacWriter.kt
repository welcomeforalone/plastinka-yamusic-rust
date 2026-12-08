package ru.plastinka.download

import java.io.OutputStream

/**
 * FLAC для файла на диске. Яндекс отдаёт без потерь `flac-mp4`: кадры FLAC лежат в
 * mp4 по одному в отсчёте. Они вынимаются и собираются в обычный `.flac`:
 * `fLaC`, STREAMINFO, наши теги и кадры подряд (звук не перекодируется). Настоящий
 * FLAC переписывается с заменой тегов. Всё потоково: читает [RandomRead] кусками.
 * Порт `flac.rs` десктопа.
 */
internal object FlacWriter {
    private val MAGIC = byteArrayOf('f'.code.toByte(), 'L'.code.toByte(), 'a'.code.toByte(), 'C'.code.toByte())

    /** Метаданных больше этого в чужом FLAC не держим в памяти. */
    private const val KEEP_LIMIT = 32 * 1024 * 1024

    /**
     * FLAC из mp4. Сначала проверяются все кадры и считается длительность, потом пишется
     * выход: при ошибке формата в [out] ничего не попадает. `IOException` — сбой записи.
     * Возвращает «теги записаны».
     */
    fun fromMp4(source: RandomRead, tags: Tags, out: OutputStream): Boolean {
        val track = Mp4.readFlacTrack(source)
        val samples = track.samples
        if (samples.count == 0) throw FormatException(FormatTexts.NO_FRAMES)

        val head = ByteArray(3)
        for (i in 0 until samples.count) {
            val offset = samples.offsets[i]
            val size = samples.sizes[i]
            val inside = offset >= 0 && offset <= source.size - size
            if (!inside || size < 3 || !source.readFully(offset, head, 0, 3) || !isFlacFrame(head)) {
                throw FormatException(FormatTexts.BAD_FRAME)
            }
        }

        // Тики времени равны отсчётам, когда масштаб времени совпадает с частотой.
        val rate = track.streamInfo?.sampleRate ?: track.entryRate
        val sum = samples.totalDuration()
        val knownTotal = sum.takeIf { track.timescale == rate.toLong() && samples.durationsKnown && it in 1..FLAC_MAX_TOTAL }
        val info = when (val ready = track.streamInfo) {
            // Блок из mp4 — как его записал кодировщик. Не знает отсчётов — дописываем.
            null -> {
                if (track.channels == 0 || track.bits == 0 || rate == 0) throw FormatException(FormatTexts.NO_PARAMS)
                StreamInfo.fromParams(rate, track.channels, track.bits, knownTotal ?: 0)
            }
            else -> if (ready.total == 0L && knownTotal != null) ready.withTotal(knownTotal) else ready
        }
        val infoBytes = info.toBytes() ?: throw FormatException(FormatTexts.NO_PARAMS)

        val blocks = tagBlocks(tags)
        out.write(MAGIC)
        writeBlock(out, FlacTags.TYPE_STREAMINFO, infoBytes, last = blocks.isEmpty())
        writeTagBlocks(out, blocks)
        for (i in 0 until samples.count) {
            source.copyRange(samples.offsets[i], samples.sizes[i].toLong(), out)
        }
        return blocks.isNotEmpty()
    }

    /**
     * Настоящий FLAC: оставляем STREAMINFO, SEEKTABLE и прочие блоки, кроме
     * VORBIS_COMMENT, PICTURE и PADDING, ставим свои теги, флаг «последний» у
     * последнего блока, кадры копируем как есть.
     */
    fun rewriteNative(source: RandomRead, tags: Tags, out: OutputStream): Boolean {
        val magic = ByteArray(4)
        if (!source.readFully(0, magic, 0, 4) || !magic.contentEquals(MAGIC)) {
            throw FormatException(FormatTexts.container("нет метки fLaC"))
        }
        val kept = ArrayList<Pair<Int, ByteArray>>()
        var keptBytes = 0L
        var at = 4L
        var first = true
        while (true) {
            val header = ByteArray(4)
            if (!source.readFully(at, header, 0, 4)) throw FormatException(FormatTexts.container("блоки метаданных обрываются"))
            val type = header[0].toInt() and 0x7F
            val last = header[0].toInt() and 0x80 != 0
            val length = ((header[1].toInt() and 0xFF) shl 16) or ((header[2].toInt() and 0xFF) shl 8) or (header[3].toInt() and 0xFF)
            if (type == 127) throw FormatException(FormatTexts.container("неверный тип блока"))
            if (first && (type != FlacTags.TYPE_STREAMINFO || length != StreamInfo.LENGTH)) {
                throw FormatException(FormatTexts.NO_PARAMS)
            }
            first = false
            val body = at + 4
            if (length > source.size - body) throw FormatException(FormatTexts.container("блок метаданных обрывается"))
            if (type != FlacTags.TYPE_VORBIS && type != FlacTags.TYPE_PICTURE && type != FlacTags.TYPE_PADDING) {
                keptBytes += length
                if (keptBytes > KEEP_LIMIT) throw FormatException(FormatTexts.container("метаданные слишком большие"))
                kept.add(type to source.readExactly(body, length))
            }
            at = body + length
            if (last) break
        }
        // Первый кадр обязан начинаться с синхрокода.
        val head = ByteArray(3)
        if (at >= source.size) throw FormatException(FormatTexts.NO_FRAMES)
        if (!source.readFully(at, head, 0, 3) || !isFlacFrame(head)) throw FormatException(FormatTexts.BAD_FRAME)

        val blocks = tagBlocks(tags)
        out.write(MAGIC)
        for ((index, item) in kept.withIndex()) {
            writeBlock(out, item.first, item.second, last = blocks.isEmpty() && index == kept.lastIndex)
        }
        writeTagBlocks(out, blocks)
        source.copyRange(at, source.size - at, out)
        return blocks.isNotEmpty()
    }

    /** Наши блоки в порядке записи: VORBIS_COMMENT, PICTURE. Что не помещается — пропускается. */
    private fun tagBlocks(tags: Tags): List<Pair<Int, ByteArray>> {
        val list = ArrayList<Pair<Int, ByteArray>>()
        FlacTags.vorbisBlock(tags)?.let { list.add(FlacTags.TYPE_VORBIS to it) }
        tags.cover?.let { cover -> FlacTags.pictureBlock(cover)?.let { list.add(FlacTags.TYPE_PICTURE to it) } }
        return list
    }

    private fun writeTagBlocks(out: OutputStream, blocks: List<Pair<Int, ByteArray>>) {
        for ((index, block) in blocks.withIndex()) {
            writeBlock(out, block.first, block.second, last = index == blocks.lastIndex)
        }
    }

    private fun writeBlock(out: OutputStream, type: Int, body: ByteArray, last: Boolean) {
        out.write(FlacTags.header(type, body.size, last))
        out.write(body)
    }
}
