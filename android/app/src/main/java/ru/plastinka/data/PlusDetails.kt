package ru.plastinka.data

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import ru.plastinka.data.YandexApi.UnauthorizedException
import java.util.Locale

/**
 * Сведения о подписке Плюс только для показа (как `plus_details` на десктопе,
 * `src/api/account.rs`). На допуск к плееру не влияют: его решает `hasPlus`.
 */

/** Дата без часового пояса, как в ответе («2027-05-12T…» → 12.05.2027). */
data class PlusDay(val year: Int, val month: Int, val day: Int) : Comparable<PlusDay> {
    override fun compareTo(other: PlusDay): Int =
        compareValuesBy(this, other, { it.year }, { it.month }, { it.day })

    override fun toString(): String = String.format(Locale.ROOT, "%02d.%02d.%04d", day, month, year)
}

/** `until` — самая поздняя известная дата; `autoRenewal` — `null`, если сервис не сообщил. */
data class PlusDetails(
    val until: PlusDay? = null,
    val autoRenewal: Boolean? = null,
    val family: Boolean = false,
)

private val DAY_PATTERN = Regex("""\d+-\d+-\d+""")

/** День из ISO 8601 («2027-05-12T00:00:00+03:00» или «2027-05-12»); число дней в месяце не проверяется, как на десктопе. */
fun parsePlusDay(text: String): PlusDay? {
    val part = text.substringBefore('T')
    if (!DAY_PATTERN.matches(part)) return null
    val pieces = part.split('-')
    if (pieces.size != 3) return null
    val year = pieces[0].toIntOrNull() ?: return null
    val month = pieces[1].toIntOrNull() ?: return null
    val day = pieces[2].toIntOrNull() ?: return null
    if (year !in 1000..9999 || month !in 1..12 || day !in 1..31) return null
    return PlusDay(year, month, day)
}

private fun JsonElement?.entries(key: String): List<JsonObject> =
    ((this as? JsonObject)?.get(key) as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }

private fun JsonElement?.str(key: String): String? =
    ((this as? JsonObject)?.get(key) as? JsonPrimitive)?.takeIf { it.isString }?.content

/** Настоящий boolean; строка `"true"` не годится. */
private fun JsonElement?.bool(key: String): Boolean? =
    ((this as? JsonObject)?.get(key) as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.booleanOrNull

/** Мягкий разбор блока `subscription`: непонятное пропускается. */
fun parsePlusDetails(subscription: JsonElement?, familyMember: Boolean): PlusDetails {
    if (subscription !is JsonObject) return PlusDetails(family = familyMember)
    val own = subscription.entries("autoRenewable")
    val family = subscription.entries("familyAutoRenewable")
    val nonAuto = subscription["nonAutoRenewable"] as? JsonObject
    val until = (own + family).mapNotNull { it.str("expires") }
        .plus(listOfNotNull(nonAuto?.str("end"), subscription.str("end")))
        .mapNotNull(::parsePlusDay)
        .maxOrNull()
    val finished = (own + family).map { it.bool("finished") }
    val autoRenewal = when {
        false in finished -> true
        finished.all { it == true } && (finished.isNotEmpty() || nonAuto != null) -> false
        else -> null
    }
    return PlusDetails(until, autoRenewal, family.isNotEmpty() || familyMember)
}

/** Строка под именем: «Плюс активен, семейная, до 31.01.2027». Автопродление не показываем. */
fun plusLine(details: PlusDetails): String = buildString {
    append("Плюс активен")
    if (details.family) append(", семейная")
    details.until?.let { append(", до ").append(it) }
}

/**
 * Разбор `result` ответа `account/status`. Допуск (`hasPlus`) считается как раньше;
 * сведения о сроке разбираются отдельно и сбоем не вредят.
 */
fun parseAccountInfo(result: JsonObject): AccountInfo {
    val account = result["account"] as? JsonObject
        ?: throw IllegalStateException("нет account у статуса")
    val uid = (account["uid"] as? JsonPrimitive)?.content?.toLongOrNull()
        ?: throw UnauthorizedException()
    val hasPlusFlag = { node: JsonElement? ->
        (node as? JsonObject)?.get("hasPlus")?.let { it as? JsonPrimitive }?.content == "true"
    }
    val plus = try {
        parsePlusDetails(result["subscription"], account.bool("nonOwnerFamilyMember") == true)
    } catch (_: Exception) {
        PlusDetails()
    }
    return AccountInfo(
        uid = uid,
        displayName = (account["displayName"] as? JsonPrimitive)?.content
            ?: (account["login"] as? JsonPrimitive)?.content ?: "",
        hasPlus = hasPlusFlag(result["plus"]) || hasPlusFlag(result["subscription"]),
        plus = plus,
    )
}
