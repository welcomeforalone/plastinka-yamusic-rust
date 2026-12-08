package ru.plastinka.download

/** Наибольшее число отсчётов: поле «всего отсчётов» занимает 36 бит. */
const val FLAC_MAX_TOTAL = (1L shl 36) - 1

/**
 * Поля блока STREAMINFO FLAC. Нули в размерах кадров и MD5 значат «неизвестно».
 * Порт `StreamInfo` из `flac.rs` десктопа.
 */
class StreamInfo(
    val minBlock: Int,
    val maxBlock: Int,
    /** 24 бита. */
    val minFrame: Int,
    val maxFrame: Int,
    /** 20 бит. */
    val sampleRate: Int,
    /** От 1 до 8. */
    val channels: Int,
    /** От 4 до 32. */
    val bits: Int,
    /** 36 бит; 0 — неизвестно. */
    val total: Long,
    val md5: ByteArray,
) {
    fun withTotal(total: Long) = StreamInfo(minBlock, maxBlock, minFrame, maxFrame, sampleRate, channels, bits, total, md5)

    /** 34 байта блока. `null` — поля не помещаются в свои биты. */
    fun toBytes(): ByteArray? {
        val fits = minBlock in 0..0xFFFF && maxBlock in 0..0xFFFF &&
            sampleRate in 0 until (1 shl 20) && channels in 1..8 && bits in 4..32 &&
            total in 0..FLAC_MAX_TOTAL && minFrame in 0 until (1 shl 24) && maxFrame in 0 until (1 shl 24) &&
            md5.size == 16
        if (!fits) return null
        // 20 бит частоты, 3 бита «каналов − 1», 5 бит «бит − 1», 36 бит отсчётов.
        val packed = (sampleRate.toLong() shl 44) or ((channels - 1).toLong() shl 41) or
            ((bits - 1).toLong() shl 36) or total
        return Out().u16(minBlock).u16(maxBlock).u24(minFrame).u24(maxFrame)
            .u64(packed).bytes(md5).toByteArray()
    }

    override fun equals(other: Any?): Boolean = other is StreamInfo &&
        minBlock == other.minBlock && maxBlock == other.maxBlock && minFrame == other.minFrame &&
        maxFrame == other.maxFrame && sampleRate == other.sampleRate && channels == other.channels &&
        bits == other.bits && total == other.total && md5.contentEquals(other.md5)

    override fun hashCode(): Int = (((minBlock * 31 + maxBlock) * 31 + sampleRate) * 31 + channels) * 31 + total.hashCode()

    companion object {
        const val LENGTH = 34

        /** Разбор блока: обратное к [toBytes]. */
        fun fromBytes(bytes: ByteArray): StreamInfo? {
            if (bytes.size != LENGTH) return null
            val bin = Bin(bytes)
            val packed = (bin.u32(10) shl 32) or bin.u32(14)
            return StreamInfo(
                minBlock = bin.u16(0),
                maxBlock = bin.u16(2),
                minFrame = bin.u24(4),
                maxFrame = bin.u24(7),
                sampleRate = (packed ushr 44).toInt(),
                channels = ((packed ushr 41) and 0x7).toInt() + 1,
                bits = ((packed ushr 36) and 0x1F).toInt() + 1,
                total = packed and FLAC_MAX_TOTAL,
                md5 = bin.bytes(18, 16),
            )
        }

        /**
         * Блок по параметрам кодека, когда готового нет. Размеры блоков и кадров
         * неизвестны: берутся допустимые границы, а не выдуманные значения.
         */
        fun fromParams(sampleRate: Int, channels: Int, bits: Int, total: Long) =
            StreamInfo(16, 0xFFFF, 0, 0, sampleRate, channels, bits, total, ByteArray(16))
    }
}

/** Кадр FLAC начинается с 14-битного кода синхронизации `0b11111111111110`. */
internal fun isFlacFrame(head: ByteArray, length: Int = head.size): Boolean =
    length >= 3 && head.size >= 3 && head[0] == 0xFF.toByte() && (head[1].toInt() and 0xFE) == 0xF8
