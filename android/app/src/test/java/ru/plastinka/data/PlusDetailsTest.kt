package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Сведения о Плюсе: примеры ответов те же, что в тестах десктопа (`src/api/account.rs`). */
class PlusDetailsTest {
    private fun result(json: String): JsonObject = Json.parseToJsonElement(json).jsonObject

    private fun info(json: String) = parseAccountInfo(result(json))

    private val plus = """{"account":{"uid":42,"login":"user","displayName":"Имя","serviceAvailable":true},
        "plus":{"hasPlus":true},
        "subscription":{"autoRenewable":[{"expires":"2027-05-12T00:00:00+03:00","vendor":"Yandex","finished":false}],
            "familyAutoRenewable":[],"canStartTrial":false}}"""

    private val family = """{"account":{"uid":43,"login":"member","nonOwnerFamilyMember":true},
        "plus":{"hasPlus":true},
        "subscription":{"autoRenewable":[],
            "familyAutoRenewable":[{"expires":"2027-01-31T00:00:00+03:00","finished":true}]}}"""

    @Test
    fun plusGivesDateAndRenewal() {
        val got = info(plus)
        assertTrue(got.hasPlus)
        assertEquals(PlusDetails(PlusDay(2027, 5, 12), true, false), got.plus)
        assertEquals("Плюс активен, до 12.05.2027", plusLine(got.plus))
    }

    @Test
    fun familyMemberIsMarked() {
        val got = info(family)
        assertTrue(got.hasPlus)
        assertEquals(PlusDetails(PlusDay(2027, 1, 31), false, true), got.plus)
        assertEquals("Плюс активен, семейная, до 31.01.2027", plusLine(got.plus))
    }

    @Test
    fun familyByFamilyEntriesAloneIsFamily() {
        val body = """{"account":{"uid":1},"plus":{"hasPlus":true},
            "subscription":{"familyAutoRenewable":[{"expires":"2027-01-31","finished":false}]}}"""
        assertTrue(info(body).plus.family)
    }

    @Test
    fun latestDateWins() {
        val body = """{"account":{"uid":1},"plus":{"hasPlus":true},
            "subscription":{"autoRenewable":[{"expires":"2027-01-01T00:00:00+03:00","finished":true}],
            "nonAutoRenewable":{"start":"2026-01-01","end":"2027-03-05T10:00:00Z"}}}"""
        val details = info(body).plus
        assertEquals(PlusDay(2027, 3, 5), details.until)
        assertEquals(false, details.autoRenewal)
    }

    @Test
    fun oddSubscriptionBlockKeepsPlusAndGivesEmptyDetails() {
        for (sub in listOf(
            "null", "[]", """{"autoRenewable":"x","end":5}""",
            """{"autoRenewable":[{"expires":"скоро","finished":"no"}]}""",
        )) {
            val got = info("""{"account":{"uid":1},"plus":{"hasPlus":true},"subscription":$sub}""")
            assertTrue(sub, got.hasPlus)
            assertEquals(sub, PlusDetails(), got.plus)
        }
    }

    @Test
    fun noSubscriptionBlock() {
        val got = info("""{"account":{"uid":1,"nonOwnerFamilyMember":true},"plus":{"hasPlus":true}}""")
        assertEquals(PlusDetails(family = true), got.plus)
        assertEquals("Плюс активен, семейная", plusLine(got.plus))
        assertEquals("Плюс активен", plusLine(PlusDetails()))
    }

    @Test
    fun familyFlagMustBeRealBoolean() {
        val got = info("""{"account":{"uid":1,"nonOwnerFamilyMember":"true"},"plus":{"hasPlus":true}}""")
        assertFalse(got.plus.family)
    }

    @Test
    fun datesAreValidated() {
        assertEquals(PlusDay(2027, 5, 12), parsePlusDay("2027-05-12"))
        assertEquals(PlusDay(2027, 5, 12), parsePlusDay("2027-05-12T00:00:00+03:00"))
        // Число дней в месяце не проверяется, как на десктопе.
        assertEquals(PlusDay(2027, 2, 31), parsePlusDay("2027-02-31"))
        for (bad in listOf("999-01-01", "10000-01-01", "2027-13-01", "2027-00-01", "2027-01-32", "2027-01", "2027-01-01-01", "скоро", "", "2027-1x-01")) {
            assertNull(bad, parsePlusDay(bad))
        }
    }

    @Test
    fun hasPlusUnchangedForOldAnswers() {
        assertFalse(info("""{"account":{"uid":1},"plus":{"hasPlus":false}}""").hasPlus)
        assertFalse(info("""{"account":{"uid":1}}""").hasPlus)
        assertTrue(info("""{"account":{"uid":1},"plus":{"hasPlus":"true"}}""").hasPlus)
        assertTrue(info("""{"account":{"uid":1},"subscription":{"hasPlus":true}}""").hasPlus)
        assertEquals("Имя", info(plus).displayName)
        assertEquals("member", info(family).displayName)
    }

    @Test
    fun noUidMeansBadToken() {
        assertThrows(YandexApi.UnauthorizedException::class.java) {
            info("""{"account":{"now":"2026-11-04"}}""")
        }
    }
}
