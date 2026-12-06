package ru.plastinka.datasync

import ru.plastinka.data.ListenStats

/**
 * Статистика, которую показывает интерфейс: своя; при включённых плагине и
 * синхронизации и наличии других устройств — сумма устройств ([combine]).
 * Общая для экрана «Статистика» и огонька у аватарки, чтобы число серии совпадало.
 */
fun shownStats(
    own: ListenStats,
    listenTime: Boolean,
    listenSync: Boolean,
    ownId: String,
    others: List<DeviceStats>,
): ListenStats = if (listenTime && listenSync && others.isNotEmpty()) combine(own, ownId, others) else own
