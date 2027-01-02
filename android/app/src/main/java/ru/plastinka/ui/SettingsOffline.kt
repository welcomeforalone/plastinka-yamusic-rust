package ru.plastinka.ui

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.data.AudioQuality
import ru.plastinka.data.Prefs
import ru.plastinka.offline.LIKES_LIMITS
import ru.plastinka.offline.OfflineHolder
import ru.plastinka.offline.OfflineStatus
import ru.plastinka.offline.PLAYED_LIMITS
import ru.plastinka.offline.SPACE_LIMITS_GB
import java.util.Locale

/** «350 МБ», «1,2 ГБ». */
internal fun sizeText(bytes: Long): String {
    val mb = bytes / (1024.0 * 1024.0)
    return if (mb < 1024) "${mb.toLong()} МБ" else String.format(Locale.forLanguageTag("ru"), "%.1f ГБ", mb / 1024)
}

/** Что сейчас с загрузкой. */
internal fun offlineProgressText(status: OfflineStatus): String {
    val block = status.block
    return when {
        block != null && status.pending > 0 -> "${block.text}. В очереди: ${status.pending}"
        block != null -> block.text
        status.pending > 0 -> "Скачиваем. Осталось треков: ${status.pending}"
        status.full -> "Предел места заполнен: остальное не помещается"
        else -> "Всё скачано"
    }
}

/** «Настройки → Офлайн»: что держать на устройстве, сколько и по какой сети скачивать. */
@Composable
fun OfflineScreen(onBack: () -> Unit) {
    val status by OfflineHolder.status.collectAsStateWithLifecycle()
    var confirm by remember { mutableStateOf(false) }
    SettingsPageScaffold("Офлайн", onBack) {
        SettingCards {
            ToggleCard(
                "Скачивать «Мне нравится»",
                "Новые лайки скачиваются первыми",
                Prefs.offlineLikes,
                {
                    Prefs.changeOfflineLikes(it)
                    OfflineHolder.onSettingsChanged()
                },
                details = if (Prefs.offlineLikes) {
                    {
                        Choice(
                            "Сколько лайков",
                            LIKES_LIMITS.map { if (it == 0) "Все" else it.toString() },
                            LIKES_LIMITS.indexOf(Prefs.offlineLikesLimit),
                        ) { index ->
                            LIKES_LIMITS.getOrNull(index)?.let(Prefs::changeOfflineLikesLimit)
                            OfflineHolder.onSettingsChanged()
                        }
                    }
                } else {
                    null
                },
            )
            ToggleCard(
                "Сохранять прослушанное",
                "Доигранные до конца треки остаются на устройстве",
                Prefs.offlinePlayed,
                {
                    Prefs.changeOfflinePlayed(it)
                    OfflineHolder.onSettingsChanged()
                },
                details = if (Prefs.offlinePlayed) {
                    {
                        Choice(
                            "Сколько прослушанных",
                            PLAYED_LIMITS.map { it.toString() },
                            PLAYED_LIMITS.indexOf(Prefs.offlinePlayedLimit),
                        ) { index ->
                            PLAYED_LIMITS.getOrNull(index)?.let(Prefs::changeOfflinePlayedLimit)
                            OfflineHolder.onSettingsChanged()
                        }
                    }
                } else {
                    null
                },
            )
            SettingCard {
                Choice(
                    "Место для скачанного, ГБ",
                    SPACE_LIMITS_GB.map { it.toString() },
                    SPACE_LIMITS_GB.indexOf(Prefs.offlineSpaceGb),
                ) { index ->
                    SPACE_LIMITS_GB.getOrNull(index)?.let(Prefs::changeOfflineSpace)
                    OfflineHolder.onSettingsChanged()
                }
                Spacer(Modifier.height(10.dp))
                PlText(
                    "Занято ${sizeText(status.used)} из ${Prefs.offlineSpaceGb} ГБ, треков ${status.count}. " +
                        "При нехватке уходят давно не игравшее и старые лайки",
                    PlType.secondary,
                    Pl.text2,
                )
            }
        }
        SectionTitle("Качество копий")
        SettingCards {
            CardSurface {
                ChoiceRow("Как в плеере", "Сейчас: ${Prefs.quality.title}", Prefs.offlineQuality == null) {
                    Prefs.changeOfflineQuality(null)
                }
                for (quality in AudioQuality.entries) {
                    ChoiceRow(quality.title, quality.hint, Prefs.offlineQuality == quality) {
                        Prefs.changeOfflineQuality(quality)
                    }
                }
            }
        }
        SectionTitle("Загрузка")
        SettingCards {
            ToggleCard(
                "Скачивать только по Wi-Fi",
                "По мобильной и лимитной сети загрузка ждёт",
                Prefs.offlineWifiOnly,
                {
                    Prefs.changeOfflineWifiOnly(it)
                    OfflineHolder.onSettingsChanged()
                },
            )
            SettingCard {
                SettingHead("Ход загрузки", offlineProgressText(status))
                Spacer(Modifier.height(12.dp))
                PlButton(
                    if (Prefs.offlinePaused) "Продолжить" else "Приостановить",
                    kind = ButtonKind.OnCard,
                    height = 40.dp,
                    onClick = { OfflineHolder.setPaused(!Prefs.offlinePaused) },
                )
            }
            SettingCard {
                SettingHead("Скачанное", "Лежит внутри приложения и удаляется вместе с ним или при выходе из аккаунта")
                Spacer(Modifier.height(12.dp))
                PlButton(
                    "Удалить всё",
                    kind = ButtonKind.OnCard,
                    height = 40.dp,
                    enabled = status.count > 0 || status.pending > 0,
                    onClick = { confirm = true },
                )
            }
        }
    }
    if (confirm) {
        PlDialog(
            title = "Удалить всё скачанное?",
            onDismiss = { confirm = false },
            confirm = "Удалить",
            onConfirm = {
                confirm = false
                OfflineHolder.removeAll()
            },
            text = "Копии для офлайна будут удалены, а автоматическое скачивание выключено. " +
                "Сохранённые файлами треки останутся.",
        )
    }
}

/** Подпись и ряд вариантов. */
@Composable
private fun Choice(title: String, items: List<String>, selected: Int, onSelect: (Int) -> Unit) {
    PlText(title, PlType.bodyMedium, modifier = Modifier.padding(bottom = 8.dp))
    Segmented(items, selected.coerceAtLeast(0), onSelect, plate = true, fill = true)
}
