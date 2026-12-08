package ru.plastinka.download

/** Размер обложки, который подставляется в шаблон адреса вместо `%%`. */
const val COVER_SIZE = "1000x1000"

/** Обложка больше этого в тег не идёт (как `MAX_COVER` на десктопе). */
const val MAX_COVER_BYTES = 12 * 1024 * 1024

/** Обложка: байты и тип картинки. */
class Cover(val data: ByteArray, val mime: String) {
    companion object {
        const val JPEG = "image/jpeg"
        const val PNG = "image/png"

        /** Картинка JPEG или PNG; остальное в тег не кладём. */
        fun fromBytes(data: ByteArray): Cover? {
            val jpeg = data.size >= 3 &&
                data[0] == 0xFF.toByte() && data[1] == 0xD8.toByte() && data[2] == 0xFF.toByte()
            val png = data.size >= 4 &&
                data[0] == 0x89.toByte() && data[1] == 'P'.code.toByte() &&
                data[2] == 'N'.code.toByte() && data[3] == 'G'.code.toByte()
            return when {
                data.size > MAX_COVER_BYTES -> null
                jpeg -> Cover(data, JPEG)
                png -> Cover(data, PNG)
                else -> null
            }
        }
    }
}

/** Что записать в теги (как `Tags` на десктопе). Пустые строки и `null` не пишутся. */
class Tags(
    val title: String = "",
    val artist: String = "",
    val album: String? = null,
    val year: Int? = null,
    val number: Int? = null,
    val cover: Cover? = null,
)
