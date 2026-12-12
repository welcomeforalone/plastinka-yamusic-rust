package ru.plastinka.data

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Сведения об альбоме трека для листа «О треке»: чего сервис не сказал — `null`. */
data class TrackDetails(val year: Int?, val genre: String?, val label: String?) {
    companion object {
        /** Сколько лейблов показываем в одной строке. */
        private const val MAX_LABELS = 3

        /**
         * Разбор `POST /tracks`: первый альбом первого трека (`year`, `genre`, `labels[]`). Лейбл —
         * строка или объект с `name`. Год вне 1000–9999 не берём, год подставляется из `releaseDate`,
         * если своего поля нет.
         */
        fun parse(root: JsonObject?): TrackDetails {
            val track = (root?.get("result") as? JsonArray)?.firstOrNull() as? JsonObject
            val album = (track?.get("albums") as? JsonArray)?.firstOrNull() as? JsonObject
                ?: return TrackDetails(null, null, null)
            val year = album.str("year")?.trim()?.toIntOrNull()
                ?: album.str("releaseDate")?.trim()?.take(4)?.toIntOrNull()
            val labels = (album["labels"] as? JsonArray).orEmpty().mapNotNull { item ->
                val name = if (item is JsonObject) item.str("name") else (item as? JsonPrimitive)?.content
                name?.filter { !it.isISOControl() }?.trim()?.takeIf { it.isNotEmpty() }
            }.distinct().take(MAX_LABELS)
            return TrackDetails(
                year = year?.takeIf { it in 1000..9999 },
                genre = album.str("genre")?.filter { !it.isISOControl() }?.trim()?.takeIf { it.isNotEmpty() },
                label = labels.joinToString(", ").takeIf { it.isNotEmpty() },
            )
        }
    }
}
