package ru.plastinka.offline

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import ru.plastinka.Diagnostics

/**
 * Активная сеть: есть ли она и можно ли по ней качать при «Только по Wi-Fi» (не мобильная и не
 * лимитная). Пока система не ответила или наблюдение не началось, считаем, что сеть есть.
 */
object NetworkMonitor {
    data class Net(val online: Boolean = true, val unmetered: Boolean = true)

    private val _state = MutableStateFlow(Net())
    val state: StateFlow<Net> = _state

    /** То же для экранов (состояние Compose). */
    var online by mutableStateOf(true)
        private set

    fun init(context: Context) {
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return
        try {
            val active = manager.activeNetwork
            set(netOf(active?.let(manager::getNetworkCapabilities)))
            manager.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) =
                    set(netOf(capabilities))

                override fun onLost(network: Network) = set(netOf(null))
            })
        } catch (e: Exception) {
            Diagnostics.event("сеть: наблюдение не началось: ${e.javaClass.simpleName}")
        }
    }

    private fun netOf(caps: NetworkCapabilities?): Net {
        if (caps == null || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) {
            return Net(online = false, unmetered = false)
        }
        val unmetered = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) &&
            !caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
        return Net(online = true, unmetered = unmetered)
    }

    private fun set(net: Net) {
        _state.value = net
        online = net.online
    }
}
