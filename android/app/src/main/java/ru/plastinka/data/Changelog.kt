package ru.plastinka.data

import android.content.Context
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

/**
 * «Что нового»: список изменений по версиям. Файл `changelog.json` общий с ПК и заметками релиза
 * (`assets/changelog` в корне репозитория, в APK попадает как asset). Телефон показывает общие
 * пункты (`all`) и пункты Android (`android`).
 */
object Changelog {
    /** Одна версия: номер, дата «10 декабря 2026» и пункты. */
    data class Release(val version: String, val date: String, val items: List<String>)

    private const val FILE = "changelog.json"

    @Volatile
    private var cached: List<Release>? = null

    /** Версии от новой к старой. Файла нет или он битый — пустой список. */
    fun releases(context: Context): List<Release> = cached ?: run {
        val text = try {
            context.assets.open(FILE).use { it.readBytes().toString(Charsets.UTF_8) }
        } catch (_: Exception) {
            null
        }
        (text?.let(::parse) ?: emptyList()).also { cached = it }
    }

    /** Пункты версии [version]; `null`, если записи нет. */
    fun find(context: Context, version: String): Release? = releases(context).firstOrNull { it.version == version }

    fun parse(text: String): List<Release>? {
        val root = try {
            Json.parseToJsonElement(text) as? JsonObject
        } catch (_: Exception) {
            null
        } ?: return null
        val list = root["releases"] as? JsonArray ?: return null
        return list.mapNotNull { element ->
            val obj = element as? JsonObject ?: return@mapNotNull null
            val version = (obj["version"] as? JsonPrimitive)?.contentOrNull ?: return@mapNotNull null
            val date = (obj["date"] as? JsonPrimitive)?.contentOrNull.orEmpty()
            val items = strings(obj["all"]) + strings(obj["android"])
            if (items.isEmpty()) null else Release(version, humanDate(date) ?: date, items)
        }
    }

    private fun strings(element: Any?): List<String> =
        (element as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull?.takeIf(String::isNotBlank) }
            ?: emptyList()

    private val MONTHS = listOf(
        "января", "февраля", "марта", "апреля", "мая", "июня",
        "июля", "августа", "сентября", "октября", "ноября", "декабря",
    )

    /** «2026-12-10» → «10 декабря 2026». */
    fun humanDate(iso: String): String? {
        val parts = iso.split('-')
        if (parts.size != 3) return null
        val year = parts[0].toIntOrNull() ?: return null
        val month = parts[1].toIntOrNull() ?: return null
        val day = parts[2].toIntOrNull()?.takeIf { it in 1..31 } ?: return null
        val name = MONTHS.getOrNull(month - 1) ?: return null
        return "$day $name $year"
    }
}
