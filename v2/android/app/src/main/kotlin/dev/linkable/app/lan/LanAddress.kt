package dev.linkable.app.lan

import android.net.InetAddresses
import dev.linkable.core.transport.Endpoint

internal const val DEFAULT_PORT = 47820

/** Numeric endpoints keep manual pairing from invoking DNS outside the selected LAN. */
internal fun parseEndpoint(value: String, defaultPort: Int = DEFAULT_PORT): Endpoint? {
    val input = value.trim()
    if (input.length !in 1..100) return null
    val host: String
    val port: Int
    if (input.startsWith('[')) {
        val end = input.indexOf(']')
        if (end < 0) return null
        host = input.substring(1, end)
        val tail = input.substring(end + 1)
        port = if (tail.isEmpty()) defaultPort else {
            if (!tail.startsWith(':')) return null
            tail.substring(1).toIntOrNull() ?: return null
        }
    } else if (input.count { it == ':' } == 1) {
        host = input.substringBefore(':')
        port = input.substringAfter(':').toIntOrNull() ?: return null
    } else {
        host = input
        port = defaultPort
    }
    if (port !in 1..65535) return null
    val address = if ('%' in host) {
        val scope = host.substringAfter('%')
        val numeric = host.substringBefore('%')
        if (scope.isEmpty() || !scope.all { it.isLetterOrDigit() || it in "_-." }) return null
        val parsed = runCatching { InetAddresses.parseNumericAddress(numeric) }.getOrNull()
        if (parsed !is java.net.Inet6Address || !parsed.isLinkLocalAddress) return null
        val scopeId = scope.toIntOrNull()
        runCatching {
            if (scopeId != null) java.net.Inet6Address.getByAddress(null, parsed.address, scopeId)
            else java.net.Inet6Address.getByAddress(null, parsed.address, java.net.NetworkInterface.getByName(scope))
        }.getOrNull() ?: return null
    } else {
        // Android also reads "192.168.1" as an address, namely 192.168.0.1. Here it is one that is not finished.
        if (':' !in host && host.count { it == '.' } != 3) return null
        runCatching { InetAddresses.parseNumericAddress(host) }.getOrNull() ?: return null
    }
    return Endpoint(address, port)
}
