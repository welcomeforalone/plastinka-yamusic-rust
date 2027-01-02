package ru.plastinka.offline

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/**
 * Последняя успешная проверка Плюса (правило 2, исключение для офлайна). Лежит в защищённом
 * хранилище рядом с токеном; токена здесь нет.
 */
data class PassRecord(
    val uid: Long,
    val name: String,
    /** Когда проверка прошла, мс. */
    val checkedAt: Long,
    /** Самое позднее время, которое видело приложение: часы нельзя перевести назад. */
    val seenAt: Long,
)

/** Сколько дней без сети играют копии после проверки. */
const val PASS_DAYS = 30
const val PASS_MS = PASS_DAYS * 24L * 60 * 60 * 1000

/** Допуск на поправку часов по сети. */
const val CLOCK_SLACK_MS = 5 * 60 * 1000L

/**
 * Можно ли играть копии без сети: запись есть, аккаунт тот же, прошло не больше [PASS_DAYS] дней и
 * часы не переведены назад. Любая неясность — отказ.
 */
fun passAllows(record: PassRecord?, expectedUid: Long?, now: Long): Boolean {
    if (record == null || expectedUid == null || record.uid != expectedUid) return false
    if (record.uid <= 0 || record.checkedAt <= 0) return false
    val latest = maxOf(record.checkedAt, record.seenAt)
    return now >= latest - CLOCK_SLACK_MS && now - record.checkedAt <= PASS_MS
}

object PassJson {
    fun encode(r: PassRecord): String = buildJsonObject {
        put("uid", r.uid)
        put("name", r.name)
        put("checked", r.checkedAt)
        put("seen", r.seenAt)
    }.toString()

    /** Битая запись — `null`: без пропуска. */
    fun decode(text: String): PassRecord? = try {
        val o = Json.parseToJsonElement(text).jsonObject
        PassRecord(
            uid = o.getValue("uid").jsonPrimitive.content.toLong(),
            name = o.getValue("name").jsonPrimitive.content,
            checkedAt = o.getValue("checked").jsonPrimitive.content.toLong(),
            seenAt = o.getValue("seen").jsonPrimitive.content.toLong(),
        )
    } catch (_: Exception) {
        null
    }
}
