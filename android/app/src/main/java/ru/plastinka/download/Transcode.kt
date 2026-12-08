package ru.plastinka.download

import java.io.OutputStream

/** Итог [transcode]. */
sealed interface TranscodeResult {
    /** Файл записан: вид (расширение) и признак «теги записаны». */
    data class Done(val format: AudioFormat, val tagged: Boolean) : TranscodeResult

    /** Звук не годится; [message] — текст для пользователя. В [OutputStream] мог попасть обрывок: файл удалить. */
    data class Failed(val message: String) : TranscodeResult
}

/**
 * Единственная точка входа ядра. Читает скачанные байты [source] (обычно `.part`), по содержимому
 * и [codec] из ответа API (`flac`, `flac-mp4`, `aac-mp4`, `aac`, `he-aac`, `mp3`; `null` — прямая
 * ссылка без кодека) выбирает вид файла и пишет в [out] готовый файл с тегами:
 * - FLAC как есть: теги заменены;
 * - mp4 + codec FLAC: FLAC из mp4;
 * - mp4: `.m4a`, теги в `moov` (не вышло — без тегов);
 * - MP3: `.mp3`, ID3v2.3; ADTS: `.aac`, ID3v2.3.
 *
 * Не звук или битый контейнер — [TranscodeResult.Failed]. Сбой записи или чтения — `IOException`
 * наружу. Весь файл в память не берётся.
 */
fun transcode(source: RandomRead, codec: String?, tags: Tags, out: OutputStream): TranscodeResult =
    try {
        transcodeUnchecked(source, codec, tags, out)
    } catch (e: FormatException) {
        TranscodeResult.Failed(e.message ?: FormatTexts.INTERNAL)
    } catch (_: RuntimeException) {
        // Страховка: чужие байты не должны ронять скачивание, даже если проверку границ где-то упустили.
        TranscodeResult.Failed(FormatTexts.INTERNAL)
    }

internal fun transcodeUnchecked(source: RandomRead, codec: String?, tags: Tags, out: OutputStream): TranscodeResult {
    val plan = probePlan(source, codec) ?: return TranscodeResult.Failed(FormatTexts.NOT_AUDIO)
    val tagged = when (plan) {
        Plan.NativeFlac -> FlacWriter.rewriteNative(source, tags, out)
        Plan.FlacFromMp4 -> FlacWriter.fromMp4(source, tags, out)
        Plan.Mp4Audio -> Mp4Tags.write(source, tags, out)
        Plan.Mp3, Plan.Adts -> {
            val skip = Id3Writer.existingLength(source)
            val tag = Id3Writer.build(tags)
            out.write(tag)
            source.copyRange(skip, source.size - skip, out)
            tag.isNotEmpty()
        }
    }
    return TranscodeResult.Done(plan.format, tagged)
}
