package dev.linkable.app.lan

import android.content.Context
import android.net.Network
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import androidx.annotation.RequiresApi
import dev.linkable.core.api.FoundPc
import dev.linkable.core.protocol.cleanDeviceName
import dev.linkable.core.session.DiscoveredPeer
import dev.linkable.core.transport.Endpoint
import java.net.InetAddress
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * Looks for PCs that announce themselves (docs/PROTOCOL.md 6). What it finds is only a hint where to knock.
 * Use it on the main thread only; [scope] has to run there too. Android calls back on threads of its own choice.
 */
internal class NsdDiscovery(private val context: Context, private val scope: CoroutineScope) {
    class Hit(val found: FoundPc, val peer: DiscoveredPeer)

    private val manager = context.getSystemService(NsdManager::class.java)
    private val wifi = context.getSystemService(WifiManager::class.java)
    private val hits = MutableStateFlow<List<Hit>>(emptyList())
    val found: StateFlow<List<Hit>> = hits.asStateFlow()
    private var scan: Scan? = null

    fun start(paths: LanNetworks.Paths) {
        stop()
        scan = Scan(paths).also(Scan::start)
    }

    /** What was found stays in [found], since a PC does not go away because we stop listening. */
    fun stop() {
        scan?.close()
        scan = null
    }

    fun forgetFound() {
        hits.value = emptyList()
    }

    private inner class Scan(private val paths: LanNetworks.Paths) {
        private val browsers = LinkedHashSet<NsdManager.DiscoveryListener>()
        private val advertised = LinkedHashMap<Key, NsdServiceInfo>()
        private val services = LinkedHashMap<Key, List<Hit>>()
        private val watchers = HashMap<Key, NsdManager.ServiceInfoCallback>()
        private val queue = LinkedHashSet<Key>()
        private var resolving: Job? = null
        private var repeating: Job? = null
        private val isCurrent get() = scan === this

        // Many phones filter multicast to save power, at the latest when the screen is off.
        private val multicast = wifi.createMulticastLock("linkable-discovery").apply { setReferenceCounted(false) }

        fun start() {
            multicast.acquire()
            // Without a network Android 13 and later listen on the default one only, which may be the mobile network.
            val perNetwork = Build.VERSION.SDK_INT >= 33 && paths.hotspots.isEmpty()
            if (perNetwork) paths.networks.forEach { browse(it.network) } else browse(null)
            if (Build.VERSION.SDK_INT < 34) repeating = scope.launch {
                // Old versions report a service once. Whether its PC is ready to pair changes after that.
                while (true) {
                    delay(RESOLVE_AGAIN)
                    queue += advertised.keys
                    resolveNext()
                }
            }
        }

        fun close() {
            repeating?.cancel()
            resolving?.cancel()
            browsers.forEach { ignoring { manager.stopServiceDiscovery(it) } }
            if (Build.VERSION.SDK_INT >= 34) watchers.values.forEach { ignoring { manager.unregisterServiceInfoCallback(it) } }
            multicast.release()
        }

        private fun browse(network: Network?) {
            val listener = object : NsdManager.DiscoveryListener {
                override fun onDiscoveryStarted(serviceType: String) = Unit
                override fun onDiscoveryStopped(serviceType: String) = Unit
                override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) = onMain { browsers.remove(this) }
                override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = Unit
                override fun onServiceFound(service: NsdServiceInfo) = onMain { appeared(service, networkOf(service) ?: network) }
                override fun onServiceLost(service: NsdServiceInfo) = onMain { vanished(Key(service.serviceName, networkOf(service) ?: network)) }
            }
            browsers += listener
            ignoring {
                if (Build.VERSION.SDK_INT >= 33 && network != null) {
                    manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, network, context.mainExecutor, listener)
                } else {
                    manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
                }
            }
        }

        private fun appeared(service: NsdServiceInfo, network: Network?) {
            val key = Key(service.serviceName, network)
            if (!isCurrent || key in advertised || advertised.size >= MAX_SERVICES) return
            advertised[key] = service
            if (Build.VERSION.SDK_INT >= 34) watch(key, service) else {
                queue += key
                resolveNext()
            }
        }

        private fun vanished(key: Key) {
            if (!isCurrent) return
            advertised.remove(key)
            queue.remove(key)
            watchers.remove(key)?.let { if (Build.VERSION.SDK_INT >= 34) ignoring { manager.unregisterServiceInfoCallback(it) } }
            services.remove(key)
            publish()
        }

        @RequiresApi(34)
        private fun watch(key: Key, service: NsdServiceInfo) {
            val callback = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                    watchers.remove(key)
                    // Free the place, so that the next announcement is another chance.
                    advertised.remove(key)
                }
                override fun onServiceUpdated(serviceInfo: NsdServiceInfo) = resolved(key, serviceInfo)
                override fun onServiceLost() {
                    if (!isCurrent) return
                    services.remove(key)
                    publish()
                }
                override fun onServiceInfoCallbackUnregistered() = Unit
            }
            watchers[key] = callback
            ignoring { manager.registerServiceInfoCallback(service, context.mainExecutor, callback) }
        }

        /** Before Android 14 only one service can be resolved at a time, and sometimes the answer never comes. */
        @Suppress("DEPRECATION")
        private fun resolveNext() {
            if (!isCurrent || resolving?.isActive == true) return
            val key = queue.firstOrNull() ?: return
            queue.remove(key)
            val service = advertised[key] ?: return resolveNext()
            val attempt = scope.launch {
                delay(RESOLVE_LIMIT)
                resolving = null
                resolveNext()
            }
            resolving = attempt
            fun finish(result: NsdServiceInfo?) = onMain {
                if (result != null) resolved(key, result)
                if (resolving !== attempt) return@onMain
                attempt.cancel()
                resolving = null
                resolveNext()
            }
            ignoring {
                manager.resolveService(service, object : NsdManager.ResolveListener {
                    override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) = finish(null)
                    override fun onServiceResolved(serviceInfo: NsdServiceInfo) = finish(serviceInfo)
                })
            }
        }

        private fun resolved(key: Key, info: NsdServiceInfo) {
            if (!isCurrent || key !in advertised) return
            services[key] = if (info.port in 1..65535 && info.txt("v") == "2") hitsOf(key, info) else emptyList()
            publish()
        }

        private fun hitsOf(key: Key, info: NsdServiceInfo): List<Hit> {
            val id = info.txt("id")?.takeIf(ID_HINT::matches)
            val name = cleanDeviceName(info.txt("name") ?: info.serviceName).ifBlank { info.serviceName }
            return addresses(info).filter { paths.reach(it, key.network) }.take(MAX_ADDRESSES).map {
                Hit(
                    FoundPc(name, it.hostAddress.orEmpty(), info.port, ready = info.txt("pair") == "1", id),
                    DiscoveredPeer(Endpoint(it, info.port), id),
                )
            }
        }

        private fun publish() {
            hits.value = services.values.flatten().distinctBy { it.peer.endpoint }
        }
    }

    private fun onMain(block: () -> Unit) = context.mainExecutor.execute(block)

    /** The service behind NsdManager fails in many ways, and there is always the next scan. */
    private fun ignoring(block: () -> Unit) {
        try {
            block()
        } catch (_: RuntimeException) {
            // Listener unknown, too many requests, or the service has died.
        }
    }

    @Suppress("DEPRECATION")
    private fun addresses(info: NsdServiceInfo): List<InetAddress> =
        if (Build.VERSION.SDK_INT >= 34) info.hostAddresses else listOfNotNull(info.host)

    private fun networkOf(info: NsdServiceInfo): Network? = if (Build.VERSION.SDK_INT >= 33) info.network else null

    private fun NsdServiceInfo.txt(name: String): String? = attributes[name]?.takeIf { it.size <= 255 }?.decodeToString()

    private data class Key(val name: String, val network: Network?)

    private companion object {
        const val SERVICE_TYPE = "_linkable2._tcp."
        const val MAX_SERVICES = 32
        const val MAX_ADDRESSES = 4
        const val RESOLVE_AGAIN = 5_000L
        const val RESOLVE_LIMIT = 5_000L
        val ID_HINT = Regex("[a-f0-9]{16}")
    }
}
