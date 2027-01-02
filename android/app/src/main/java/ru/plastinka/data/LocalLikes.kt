package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import java.io.File
import java.io.RandomAccessFile

/*
 * «Нравится» для треков, которые есть только в списке FckCensor (как `src/plugins/local_likes.rs`).
 * Яндекс таких номеров не знает, поэтому сердца храним у себя, отдельно для каждого аккаунта. Сам
 * трек не сохраняем: его собирает список. Формат файла тот же, что на ПК.
 */

/** Сколько соседей снизу помним: по ним сердце встаёт на своё место в «Мне нравится». */
private const val NEIGHBOURS = 5

/** [below] — треки, которые стояли сразу под этим. */
data class LocalLike(val id: String, val below: List<String>)

/** Сердца по номеру аккаунта, новые в конце. */
data class LocalLikes(val accounts: Map<Long, List<LocalLike>> = emptyMap()) {
    fun ids(uid: Long): List<String> = accounts[uid].orEmpty().map { it.id }

    /** Ставит или снимает сердце. [list] — номера «Мне нравится» до нажатия. */
    fun set(uid: Long, id: String, liked: Boolean, list: List<String>): LocalLikes {
        var likes = accounts[uid].orEmpty().filter { it.id != id }
        if (liked) likes = likes + LocalLike(id, list.filter { it != id }.take(NEIGHBOURS))
        return LocalLikes(accounts + (uid to likes))
    }

    /** Вставляет треки аккаунта в «Мне нравится» на их места; [build] собирает трек по номеру. */
    fun <T> insert(uid: Long, items: List<T>, idOf: (T) -> String, build: (String) -> T?): List<T> {
        val likes = accounts[uid].orEmpty()
        if (likes.isEmpty()) return items
        val out = items.toMutableList()
        val present = out.mapTo(HashSet()) { idOf(it) }
        for (like in likes) {
            if (like.id in present) continue
            val item = build(like.id) ?: continue
            var at = 0
            for (neighbour in like.below) {
                val index = out.indexOfFirst { idOf(it) == neighbour }
                if (index >= 0) {
                    at = index
                    break
                }
            }
            out.add(at, item)
            present.add(like.id)
        }
        return out
    }

    fun encode(): String = buildJsonObject {
        put(
            "accounts",
            buildJsonObject {
                for ((uid, likes) in accounts.toSortedMap()) {
                    put(
                        uid.toString(),
                        buildJsonArray {
                            likes.forEach { like ->
                                add(
                                    buildJsonObject {
                                        put("id", like.id)
                                        put("below", buildJsonArray { like.below.forEach { add(JsonPrimitive(it)) } })
                                    },
                                )
                            }
                        },
                    )
                }
            },
        )
    }.toString()

    companion object {
        /**
         * Разбор строгий: непонятный файл — исключение, а не «сердец нет», иначе следующая запись
         * затёрла бы их.
         */
        fun decode(text: String): LocalLikes {
            val accounts = requireNotNull((Json.parseToJsonElement(text) as? JsonObject)?.get("accounts"))
            return LocalLikes(
                accounts.jsonObject.entries.associate { (uid, likes) ->
                    uid.toLong() to likes.jsonArray.map { element ->
                        val o = element.jsonObject
                        LocalLike(
                            id = string(o["id"]),
                            below = (o["below"] as? JsonArray).orEmpty().map { string(it) },
                        )
                    }
                },
            )
        }

        private fun string(element: kotlinx.serialization.json.JsonElement?): String {
            val primitive = requireNotNull(element as? JsonPrimitive)
            require(primitive.isString)
            return primitive.content
        }
    }
}

/** Файл сердец. Оба метода блокирующие. */
class LocalLikesFile(private val file: File) {
    /** Нет файла — сердец нет. Непонятный или слишком большой — исключение: писать поверх нельзя. */
    fun read(): LocalLikes {
        if (!file.exists()) return LocalLikes()
        check(file.length() <= MAX_FILE) { "файл слишком большой" }
        return LocalLikes.decode(file.readText())
    }

    /** Временный файл и переименование: обрыв не оставляет половину. */
    fun write(likes: LocalLikes) {
        file.parentFile?.mkdirs()
        val tmp = File(file.parentFile, "${file.name}.tmp")
        RandomAccessFile(tmp, "rw").use { out ->
            out.setLength(0)
            out.write(likes.encode().toByteArray())
            out.fd.sync()
        }
        if (!tmp.renameTo(file)) {
            file.delete()
            check(tmp.renameTo(file)) { "не переименовался" }
        }
    }

    companion object {
        const val FILE_NAME = "local-likes.json"
        private const val MAX_FILE = 4L * 1024 * 1024
    }
}
