package dev.linkable.app.lan

import android.app.Application
import java.net.Inet4Address
import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class LanAddressTest {
    @Test fun numericAddressesOnly() {
        fun parsed(text: String) = parseEndpoint(text)?.let { "${it.address.hostAddress} ${it.port}" }
        assertEquals("192.168.1.5 47820", parsed(" 192.168.1.5 "))
        assertEquals("192.168.1.5 1234", parsed("192.168.1.5:1234"))
        assertEquals("fd00:0:0:0:0:0:0:1 47820", parsed("fd00::1"))
        assertEquals("fd00:0:0:0:0:0:0:1 99", parsed("[fd00::1]:99"))
        for (bad in listOf("", "my-laptop", "my-laptop.local:1", "192.168.1.5:0", "192.168.1.5:70000", "192.168.1", "[fd00::1", "[fd00::1]99", "1.2.3.4:x", "fe80::1%")) {
            assertNull(bad, parseEndpoint(bad))
        }
    }

    @Test fun thePhonesHotspotReachesItsOwnNetworkOnly() {
        fun address(text: String) = InetAddress.getByName(text)
        val hotspot = LanNetworks.HotspotPath(address("192.168.43.1") as Inet4Address, 24)
        assertTrue(hotspot.contains(address("192.168.43.254")))
        assertFalse("the phone itself", hotspot.contains(address("192.168.43.1")))
        for (other in listOf("192.168.44.1", "10.0.0.1", "8.8.8.8", "fe80::1")) assertFalse(other, hotspot.contains(address(other)))
        val wide = LanNetworks.HotspotPath(address("172.20.200.1") as Inet4Address, 16)
        assertTrue(wide.contains(address("172.20.0.9")))
        assertFalse(wide.contains(address("172.21.200.1")))
        val paths = LanNetworks.Paths(emptyList(), listOf(hotspot))
        assertTrue(paths.reach(address("192.168.43.7"), null))
        assertFalse(paths.reach(address("192.168.1.7"), null))
    }
}
