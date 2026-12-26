package dev.linkable.app.lan

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.IpPrefix
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.TetheringInterface
import android.net.TetheringManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import dev.linkable.core.transport.Route
import java.io.IOException
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.net.SocketException
import java.nio.ByteBuffer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * The Wi-Fi, cable and hotspot networks of the phone, and sockets that leave through them and nothing else.
 *
 * The state comes from what the callbacks deliver. Asking the system again on every callback would be slow, since signal
 * strength alone causes one every few seconds, and it can return newer or older facts than the callback is about.
 */
internal class LanNetworks(private val context: Context) {
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private val current = MutableStateFlow(Paths(emptyList(), emptyList()))
    val paths: StateFlow<Paths> = current.asStateFlow()

    // Only touched on the main thread.
    private val networks = LinkedHashMap<Network, LanPath>()
    private var hotspotInterfaces = emptySet<String>()
    private var vpn = false

    init {
        val lan = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
            .build()
        connectivity.registerNetworkCallback(lan, object : ConnectivityManager.NetworkCallback() {
            override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
                networks[network] = LanPath(network, properties.interfaceName, onLinkPrefixes(properties))
                publish()
            }

            override fun onLost(network: Network) {
                networks.remove(network)
                publish()
            }
        }, main)
        connectivity.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) =
                setVpn(capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN))

            override fun onLost(network: Network) = setVpn(false)
        }, main)
        if (Build.VERSION.SDK_INT < 36 || !watchTethering()) watchTetheringBroadcast()
    }

    fun available(): Boolean = current.value.let { it.networks.isNotEmpty() || it.hotspots.isNotEmpty() }

    /** How to reach this address on the LAN; null if no network can. Never the mobile network or a VPN. */
    fun route(address: InetAddress): Route? {
        val now = current.value
        now.hotspots.firstOrNull { it.contains(address) }?.let { hotspot ->
            return Route({ socket { bind(InetSocketAddress(hotspot.address, 0)) } }, hotspot::contains)
        }
        // A PC behind another router of the same house is not on-link, but still on the only LAN there is.
        val path = now.networks.firstOrNull { it.contains(address) } ?: now.networks.singleOrNull() ?: return null
        return Route({ socket { path.network.bindSocket(this) } }, path::contains)
    }

    private fun socket(prepare: Socket.() -> Unit): Socket {
        val socket = Socket()
        try {
            socket.prepare()
            return socket
        } catch (error: Exception) {
            socket.close()
            throw error as? IOException ?: IOException(error)
        }
    }

    private fun onLinkPrefixes(properties: LinkProperties): Set<IpPrefix> =
        properties.routes.filter { !it.isDefaultRoute && !it.hasGateway() }.map { it.destination }.toSet()

    private fun setVpn(active: Boolean) {
        if (vpn == active) return
        vpn = active
        publish()
    }

    private fun setHotspots(interfaces: Collection<String>) {
        hotspotInterfaces = interfaces.toSet()
        publish()
    }

    private fun publish() {
        // Android has no Network object for the phone's own hotspot. A VPN would swallow what is only bound to an address.
        val hotspots = if (vpn) emptyList() else hotspotInterfaces.sorted().flatMap(::hotspotPaths)
        current.value = Paths(networks.values.toList(), hotspots)
    }

    private fun hotspotPaths(name: String): List<HotspotPath> = try {
        NetworkInterface.getByName(name)?.takeIf { it.isUp && !it.isLoopback }?.interfaceAddresses.orEmpty().mapNotNull {
            val address = it.address as? Inet4Address ?: return@mapNotNull null
            val bits = it.networkPrefixLength.toInt()
            if (!address.isSiteLocalAddress || bits !in 16..30) null else HotspotPath(address, bits)
        }
    } catch (_: SocketException) {
        emptyList()
    }

    @RequiresApi(36)
    private fun watchTethering(): Boolean = try {
        context.getSystemService(TetheringManager::class.java).registerTetheringEventCallback(
            context.mainExecutor,
            object : TetheringManager.TetheringEventCallback {
                override fun onTetheredInterfacesChanged(interfaces: Set<TetheringInterface>) =
                    setHotspots(interfaces.filter { it.type == TetheringManager.TETHERING_WIFI }.map { it.`interface` })
            },
        )
        true
    } catch (_: RuntimeException) {
        // Some systems keep this for themselves.
        false
    }

    private fun watchTetheringBroadcast() {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) =
                setHotspots(intent.getStringArrayListExtra("tetherArray").orEmpty().filter(HOTSPOT_INTERFACE::matches))
        }
        ContextCompat.registerReceiver(
            context, receiver, IntentFilter("android.net.conn.TETHER_STATE_CHANGED"), ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    data class Paths(val networks: List<LanPath>, val hotspots: List<HotspotPath>) {
        /** Whether an announcement that came in through [network] can be used. Null means that Android did not say. */
        fun reach(address: InetAddress, network: Network?): Boolean =
            networks.any { (network == null || it.network == network) && it.contains(address) } ||
                network == null && hotspots.any { it.contains(address) }
    }

    data class LanPath(val network: Network, val interfaceName: String?, val prefixes: Set<IpPrefix>) {
        fun contains(address: InetAddress): Boolean {
            val scope = (address as? Inet6Address)?.scopedInterface?.name
            return (scope == null || scope == interfaceName) && prefixes.any { it.contains(address) }
        }
    }

    data class HotspotPath(val address: Inet4Address, val prefixBits: Int) {
        fun contains(peer: InetAddress): Boolean =
            peer is Inet4Address && peer != address && (bits(peer) xor bits(address)) ushr (32 - prefixBits) == 0

        private fun bits(address: Inet4Address): Int = ByteBuffer.wrap(address.address).int
    }

    private companion object {
        val HOTSPOT_INTERFACE = Regex("(?:wlan|swlan|ap|softap)[0-9]{1,2}")
    }
}
