package ru.plastinka.download

/** Блоки метаданных FLAC с нашими тегами: VORBIS_COMMENT и PICTURE. Тело блока без заголовка. */
internal object FlacTags {
    const val TYPE_STREAMINFO = 0
    const val TYPE_PADDING = 1
    const val TYPE_VORBIS = 4
    const val TYPE_PICTURE = 6

    /** Длина блока занимает 24 бита. */
    const val MAX_BLOCK = 0xFFFFFF

    private const val VENDOR = "Plastinka"

    /** Тело VORBIS_COMMENT: название, исполнители, альбом, год, номер. `null` — не помещается в блок. */
    fun vorbisBlock(tags: Tags): ByteArray? {
        val items = ArrayList<Pair<String, String>>()
        if (tags.title.isNotBlank()) items.add("TITLE" to tags.title)
        if (tags.artist.isNotBlank()) items.add("ARTIST" to tags.artist)
        tags.album?.takeIf { it.isNotBlank() }?.let { items.add("ALBUM" to it) }
        tags.year?.let { items.add("DATE" to it.toString()) }
        tags.number?.let { items.add("TRACKNUMBER" to it.toString()) }
        val out = Out()
        val vendor = VENDOR.toByteArray(Charsets.UTF_8)
        out.u32le(vendor.size).bytes(vendor).u32le(items.size)
        for ((key, value) in items) {
            val text = "$key=$value".toByteArray(Charsets.UTF_8)
            out.u32le(text.size).bytes(text)
        }
        return out.toByteArray().takeIf { it.size <= MAX_BLOCK }
    }

    /** Тело PICTURE: тип 3 (передняя обложка), размеры из самой картинки (не вышло — 0). */
    fun pictureBlock(cover: Cover): ByteArray? {
        val info = ImageInfo.of(cover)
        val mime = cover.mime.toByteArray(Charsets.ISO_8859_1)
        val body = Out().u32(3).u32(mime.size).bytes(mime).u32(0)
            .u32(info.width).u32(info.height).u32(info.depth).u32(0)
            .u32(cover.data.size).bytes(cover.data).toByteArray()
        return body.takeIf { it.size <= MAX_BLOCK }
    }

    /** Заголовок блока: флаг «последний», тип и длина (24 бита). */
    fun header(type: Int, length: Int, last: Boolean): ByteArray =
        Out().u8((if (last) 0x80 else 0) or type).u24(length).toByteArray()
}

/** Ширина, высота и глубина цвета картинки; чего не удалось узнать — 0. */
internal class ImageInfo(val width: Int, val height: Int, val depth: Int) {
    companion object {
        private val NONE = ImageInfo(0, 0, 0)

        fun of(cover: Cover): ImageInfo = try {
            when (cover.mime) {
                Cover.PNG -> png(cover.data)
                Cover.JPEG -> jpeg(cover.data)
                else -> NONE
            }
        } catch (_: FormatException) {
            NONE
        }

        /** PNG: заголовок IHDR идёт сразу после сигнатуры (8 байт, длина 4, тип 4). */
        private fun png(data: ByteArray): ImageInfo {
            val bin = Bin(data)
            if (!bin.has(16, 10) || bin.fourcc(12) != "IHDR") return NONE
            val width = bin.u32(16)
            val height = bin.u32(20)
            val bitDepth = bin.u8(24)
            val colorType = bin.u8(25)
            val channels = when (colorType) {
                0, 3 -> 1
                2 -> 3
                4 -> 2
                6 -> 4
                else -> return NONE
            }
            if (width > Int.MAX_VALUE || height > Int.MAX_VALUE) return NONE
            return ImageInfo(width.toInt(), height.toInt(), bitDepth * channels)
        }

        /** JPEG: ищем маркер SOF (кадр) среди сегментов; внутри сегмента — точность, высота, ширина, число компонент. */
        private fun jpeg(data: ByteArray): ImageInfo {
            val bin = Bin(data)
            var at = 2
            var steps = 0
            while (steps++ < 10_000 && bin.has(at, 4)) {
                if (bin.u8(at) != 0xFF) return NONE
                val marker = bin.u8(at + 1)
                // Заполнение: лишние 0xFF перед маркером.
                if (marker == 0xFF) {
                    at++
                    continue
                }
                at += 2
                // Маркеры без длины: TEM, RSTn, SOI. Дальше идёт сжатая картинка или конец.
                if (marker == 0x01 || marker in 0xD0..0xD8) continue
                if (marker == 0xD9 || marker == 0xDA) return NONE
                val length = bin.u16(at)
                val isFrame = marker in 0xC0..0xCF && marker != 0xC4 && marker != 0xC8 && marker != 0xCC
                if (isFrame) {
                    if (length < 8 || !bin.has(at, 8)) return NONE
                    val precision = bin.u8(at + 2)
                    val height = bin.u16(at + 3)
                    val width = bin.u16(at + 5)
                    val components = bin.u8(at + 7)
                    return ImageInfo(width, height, precision * components)
                }
                if (length < 2) return NONE
                at += length
            }
            return NONE
        }
    }
}
