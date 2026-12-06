package ru.plastinka.sync

import android.app.Application
import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager

/**
 * Блокировки на время связи «Слушать вместе»: Wi-Fi не засыпает при погашенном экране,
 * CPU не спит на паузе в фоне. Ошибки системы не фатальны: блокировка не повод падать.
 * Вызывается только под мьютексом [SyncRuntime].
 */
class SyncLocks(app: Application) {
    private val wifiLock: WifiManager.WifiLock? = try {
        (app.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager)
            ?.createWifiLock(wifiMode(), TAG)
            ?.apply { setReferenceCounted(false) }
    } catch (_: RuntimeException) {
        null
    }

    private val wakeLock: PowerManager.WakeLock? = try {
        (app.getSystemService(Context.POWER_SERVICE) as? PowerManager)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, TAG)
            ?.apply { setReferenceCounted(false) }
    } catch (_: RuntimeException) {
        null
    }

    // Wake lock взят и ещё не отпущен условием (после истечения 10 минут заново не берём).
    private var wakeTaken = false

    fun update(wifi: Boolean, wake: Boolean) {
        guarded {
            wifiLock?.let { if (wifi && !it.isHeld) it.acquire() else if (!wifi && it.isHeld) it.release() }
        }
        guarded {
            wakeLock?.let {
                if (wake && !wakeTaken) {
                    wakeTaken = true
                    it.acquire(WAKE_MAX_MS)
                } else if (!wake) {
                    wakeTaken = false
                    if (it.isHeld) it.release()
                }
            }
        }
    }

    private inline fun guarded(block: () -> Unit) {
        try {
            block()
        } catch (_: SecurityException) {
        } catch (_: RuntimeException) {
        }
    }

    private fun wifiMode(): Int =
        if (Build.VERSION.SDK_INT >= 29) {
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        } else {
            @Suppress("DEPRECATION")
            WifiManager.WIFI_MODE_FULL_HIGH_PERF
        }

    private companion object {
        const val TAG = "plastinka:sync"
        const val WAKE_MAX_MS = 10 * 60_000L
    }
}
