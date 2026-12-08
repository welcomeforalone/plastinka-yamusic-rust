package ru.plastinka.download

/** Что лежит в скачанных байтах (по началу файла). */
enum class Container { Mp3, Adts, Mp4, Flac }

/** Вид сохранённого файла. */
enum class AudioFormat(val extension: String) {
    Mp3("mp3"),

    /** AAC в mp4, как пришёл. */
    M4a("m4a"),

    /** Настоящий FLAC. */
    Flac("flac"),

    /** AAC без контейнера (ADTS). */
    Aac("aac"),
}

/** Как получить файл из скачанных байтов. */
enum class Plan(val format: AudioFormat) {
    /** FLAC как есть: меняем только теги. */
    NativeFlac(AudioFormat.Flac),

    /** Кадры FLAC вынимаются из mp4 и собираются в `.flac`. */
    FlacFromMp4(AudioFormat.Flac),

    /** AAC в mp4: байты как есть, теги вставляются в `moov`. */
    Mp4Audio(AudioFormat.M4a),
    Mp3(AudioFormat.Mp3),
    Adts(AudioFormat.Aac),
}

/** Минимум байт в начале файла, которого хватает [sniff]. */
const val SNIFF_BYTES = 12

private val MAGIC_FLAC = byteArrayOf('f'.code.toByte(), 'L'.code.toByte(), 'a'.code.toByte(), 'C'.code.toByte())

private fun startsWith(data: ByteArray, prefix: ByteArray): Boolean =
    data.size >= prefix.size && prefix.indices.all { data[it] == prefix[it] }

/** Вид контейнера по началу файла; `null` — не звук (например, HTML вместо файла). */
fun sniff(data: ByteArray): Container? {
    if (startsWith(data, MAGIC_FLAC)) return Container.Flac
    if (data.size >= 8 && String(data, 4, 4, Charsets.ISO_8859_1) == "ftyp") return Container.Mp4
    if (startsWith(data, "ID3".toByteArray(Charsets.ISO_8859_1))) return Container.Mp3
    if (data.size >= 2 && data[0] == 0xFF.toByte()) {
        val second = data[1].toInt() and 0xFF
        // Синхрослово MPEG: 11 единиц. Слой 00 — это ADTS (AAC), иначе MP3.
        if (second and 0xE0 == 0xE0) {
            return if (second and 0x06 == 0) Container.Adts else Container.Mp3
        }
    }
    return null
}

/** Кодек из ответа API: `flac` и `flac-mp4` — без потерь. Остальные: `aac-mp4`, `aac`, `he-aac`, `mp3`. */
fun isFlacCodec(codec: String?): Boolean {
    val name = codec?.trim()?.lowercase()
    return name == "flac" || name == "flac-mp4"
}

/**
 * Выбор вида файла по содержимому и кодеку. `null` — ошибка
 * ([FormatTexts.NOT_AUDIO]). FLAC в mp4 без дорожки FLAC под видом `.flac` не
 * сохраняем: это выясняется при разборе mp4 ([FormatTexts.NO_TRACK]).
 */
fun planFor(container: Container?, codec: String?): Plan? = when (container) {
    Container.Flac -> Plan.NativeFlac
    Container.Mp4 -> if (isFlacCodec(codec)) Plan.FlacFromMp4 else Plan.Mp4Audio
    Container.Mp3 -> Plan.Mp3
    Container.Adts -> Plan.Adts
    null -> null
}

/** Читает начало [source] и выбирает план; `null` — не звук или неизвестный формат. */
fun probePlan(source: RandomRead, codec: String?): Plan? {
    val head = ByteArray(SNIFF_BYTES)
    var got = 0
    while (got < head.size) {
        val count = source.read(got.toLong(), head, got, head.size - got)
        if (count <= 0) break
        got += count
    }
    return planFor(sniff(head.copyOf(got)), codec)
}
