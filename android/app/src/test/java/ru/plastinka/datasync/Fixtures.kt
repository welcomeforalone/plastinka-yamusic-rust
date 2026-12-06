package ru.plastinka.datasync

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import ru.plastinka.data.ListenStats
import ru.plastinka.data.Streak
import java.time.LocalDate

const val ID = "47f67e53787b47a7a1b8c5a51257f724"
const val OTHER_ID = "0f3c00000000000000000000000000e1"
const val THIRD_ID = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

fun d(y: Int, m: Int, day: Int): LocalDate = LocalDate.of(y, m, day)

fun statsOf(vararg days: Pair<LocalDate, Long>): ListenStats =
    days.fold(ListenStats()) { acc, (day, secs) -> acc.add(day, secs) }

fun device(id: String, name: String, vararg days: Pair<LocalDate, Long>): DeviceStats =
    DeviceStats(DeviceInfo(id, name, "linux"), 1_764_870_316, statsOf(*days))

/** Устройство из эталона лида: 13 дней серии, рекорд 20. */
fun sample(): DeviceStats = DeviceStats(
    DeviceInfo(ID, "Рабочий ПК", "windows"),
    1_764_870_316,
    statsOf(d(2026, 12, 3) to 28_758, d(2026, 12, 4) to 7_950).copy(streak = Streak(13, 20, d(2026, 12, 4))),
)

/** Записи устройства так, как они лежат в базе. */
fun recordsOf(device: DeviceStats): List<Record> = listOf(deviceRecord(device)) + daysRecords(device.info, device.stats)

/** Снимок в форме ответа DataSync: `{"revision":N,"records":{"items":[…]}}`. */
fun snapshotJson(records: List<Record>, revision: Int = 7): String = buildJsonObject {
    put("revision", revision)
    put("records", buildJsonObject { put("items", recordsArray(records)) })
}.toString()

fun recordsArray(records: List<Record>): JsonArray = buildJsonArray {
    for (record in records) {
        add(buildJsonObject {
            put("collection_id", record.collection)
            put("record_id", record.id)
            put("revision", 3)
            put("fields", buildJsonArray {
                for ((name, value) in record.fields) {
                    add(buildJsonObject {
                        put("field_id", name)
                        put("value", buildJsonObject {
                            when (value) {
                                is FieldValue.Text -> {
                                    put("type", "string")
                                    put("string", value.value)
                                }
                                is FieldValue.Num -> {
                                    put("type", "integer")
                                    put("integer", value.value)
                                }
                            }
                        })
                    })
                }
            })
        })
    }
}

/** Заменяет или добавляет поле записи. */
fun Record.with(field: String, value: FieldValue): Record {
    val has = fields.any { it.first == field }
    val next = if (has) fields.map { if (it.first == field) field to value else it } else fields + (field to value)
    return copy(fields = next)
}
