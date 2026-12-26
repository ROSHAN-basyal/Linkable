package dev.linkable.core.transport

import dev.linkable.core.Protocol
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Hello
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Welcome
import dev.linkable.core.protocol.WireError
import dev.linkable.core.protocol.cleanDeviceName
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.KeyManager
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLException
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509KeyManager
import javax.net.ssl.X509TrustManager

class TlsConnector(
    private val keyManager: X509KeyManager,
    private val sockets: (InetAddress) -> Route?,
    private val deviceName: String,
    private val appVersion: String = "2.0.0",
    private val allowLoopback: Boolean = false,
) : PeerConnector {
    override suspend fun open(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?): PeerConnection {
        val pending = prepare(endpoint, role, pinnedSpki)
        try {
            return pending.hello()
        } catch (error: Throwable) {
            pending.close()
            throw error
        }
    }

    override suspend fun prepare(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?): PendingPeer {
        // Only pairing may meet an unknown PC, and pairing never relies on an old pin.
        require((role == Role.Pair) == (pinnedSpki == null))
        if (endpoint.port !in 1..65535) throw AddressOutsideLan()
        val route = sockets(endpoint.address) ?: throw NoLanRoute()
        if (!isLanAddress(endpoint.address, route)) throw AddressOutsideLan()
        val owner = SocketOwner()
        try {
            return withTimeoutOrNull(TLS_DEADLINE_MS) {
                owner.blocking {
                    val pin = PinTrust(pinnedSpki?.copyOf())
                    // A fresh context prevents a resumed handshake from bypassing certificate presentation.
                    val context = SSLContext.getInstance("TLSv1.3").apply {
                        init(arrayOf<KeyManager>(keyManager), arrayOf(pin), null)
                    }
                    val raw = route.openSocket()
                    owner.installRaw(raw)
                    raw.tcpNoDelay = true
                    raw.connect(InetSocketAddress(endpoint.address, endpoint.port), TLS_DEADLINE_MS.toInt())
                    val tls = context.socketFactory.createSocket(
                        raw, endpoint.address.hostAddress, endpoint.port, false,
                    ) as SSLSocket
                    owner.installTls(tls)
                    tls.useClientMode = true
                    tls.enabledProtocols = arrayOf("TLSv1.3")
                    tls.soTimeout = TLS_DEADLINE_MS.toInt()
                    tls.sslParameters = tls.sslParameters.apply { applicationProtocols = arrayOf(Protocol.ALPN) }
                    try {
                        tls.startHandshake()
                    } catch (error: SSLException) {
                        if (pin.rejected.get()) throw PinMismatch()
                        if (error.message.orEmpty().contains("application_protocol", ignoreCase = true)) {
                            throw PeerError("version")
                        }
                        throw error
                    }
                    if (tls.applicationProtocol != Protocol.ALPN) throw PeerError("version")
                    val certificate = tls.session.peerCertificates.firstOrNull() as? X509Certificate
                        ?: throw PinMismatch()
                    val spki = certificateSpki(certificate)
                    // The handshake already checked this. A provider that skipped the check must not get through.
                    if (!pin.accepts(spki)) throw PinMismatch()
                    val local = tls.session.localCertificates?.firstOrNull() as? X509Certificate
                        ?: throw SSLException("Linkable mutual TLS was not negotiated")
                    val localSpki = certificateSpki(local)
                    tls.soTimeout = 0
                    TlsPending(owner, tls, spki, localSpki, role)
                }
            } ?: throw SocketTimeoutException("Linkable TLS handshake timed out")
        } catch (error: CancellationException) {
            owner.close()
            throw error
        } catch (error: IOException) {
            owner.close()
            throw error
        } catch (error: Exception) {
            // Providers also fail with security and runtime exceptions. To the callers all of them mean: no connection.
            owner.close()
            throw IOException("Linkable TLS handshake failed", error)
        }
    }

    private fun isLanAddress(address: InetAddress, route: Route): Boolean {
        if (address.isAnyLocalAddress || address.isMulticastAddress) return false
        if (address.isLoopbackAddress) return allowLoopback
        return address.isSiteLocalAddress || address.isLinkLocalAddress ||
            (address.address.size == 16 && (address.address[0].toInt() and 0xfe) == 0xfc) ||
            route.onLink(address)
    }

    private inner class TlsPending(
        private val owner: SocketOwner,
        private val socket: SSLSocket,
        private val spki: ByteArray,
        private val localSpki: ByteArray,
        private val role: Role,
    ) : PendingPeer {
        private val started = AtomicBoolean()

        override suspend fun hello(): PeerConnection {
            check(started.compareAndSet(false, true))
            val peer = SocketPeer(owner, socket, spki, localSpki, role)
            try {
                val welcome = withTimeoutOrNull(TLS_DEADLINE_MS) {
                    peer.send(Hello(Protocol.VERSION, role, cleanDeviceName(deviceName), appVersion))
                    when (val reply = (peer.read() as? Frame.JsonFrame)?.message) {
                        is Welcome -> reply
                        is WireError -> throw PeerError(reply.code)
                        else -> peer.reject()
                    }
                } ?: throw SocketTimeoutException("Linkable hello timed out")
                if (welcome.v != Protocol.VERSION) throw PeerError("version")
                peer.welcome = welcome.copy(name = cleanDeviceName(welcome.name))
                return peer
            } catch (error: Throwable) {
                peer.close()
                throw error
            }
        }

        override fun close() = owner.close()
    }

    private class PinTrust(private val expected: ByteArray?) : X509TrustManager {
        val rejected = AtomicBoolean()

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()

        override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {
            throw CertificateException("Unexpected Linkable client verification")
        }

        override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
            val spki = chain.firstOrNull()?.let(::certificateSpki)
            if (spki == null || !accepts(spki)) {
                rejected.set(true)
                throw CertificateException("Unexpected Linkable identity")
            }
        }

        fun accepts(spki: ByteArray): Boolean =
            isP256(spki) && (expected == null || MessageDigest.isEqual(expected, spki))
    }

    private companion object {
        const val TLS_DEADLINE_MS = 5_000L
    }
}
