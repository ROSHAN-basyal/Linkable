package dev.linkable.core.transport

import dev.linkable.core.Protocol
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Frames
import dev.linkable.core.protocol.Hello
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Welcome
import java.io.Closeable
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.Socket
import java.security.cert.X509Certificate
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager
import kotlin.concurrent.thread

/** A PC on the loopback interface with real TLS. [play] runs once per connection, after the handshake. */
internal class FakePc(
    val identity: TestIdentity = TestIdentity(),
    alpn: String? = Protocol.ALPN,
    version: String = "TLSv1.3",
    private val play: FakePc.(Talk) -> Unit,
) : Closeable {
    class Talk(val input: InputStream, val output: OutputStream, val phone: X509Certificate?) {
        fun read(): Message = (Frames.read(input) as Frame.JsonFrame).message
        fun send(message: Message) = Frames.write(output, Frame.JsonFrame(message))
        fun welcome(): Hello = (read() as Hello).also { send(Welcome(2, "my-laptop", "2.0.0")) }

        /** Blocks until the phone hangs up. */
        fun untilClosed() {
            val buffer = ByteArray(1024)
            var count = 0
            while (count >= 0) count = input.read(buffer)
        }
    }

    val connections = AtomicInteger()
    private val sockets = CopyOnWriteArrayList<Socket>()
    private val server: SSLServerSocket

    init {
        val anyone = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<X509Certificate>?, type: String?) = Unit
            override fun checkServerTrusted(chain: Array<X509Certificate>?, type: String?) = Unit
            override fun getAcceptedIssuers() = emptyArray<X509Certificate>()
        }
        val context = SSLContext.getInstance("TLS").apply { init(arrayOf(identity.keyManager()), arrayOf(anyone), null) }
        server = context.serverSocketFactory.createServerSocket(0, 50, InetAddress.getLoopbackAddress()) as SSLServerSocket
        server.enabledProtocols = arrayOf(version)
        server.wantClientAuth = true
        if (alpn != null) server.sslParameters = server.sslParameters.apply { applicationProtocols = arrayOf(alpn) }
        thread(isDaemon = true) {
            while (!server.isClosed) {
                val socket = runCatching { server.accept() as SSLSocket }.getOrNull() ?: break
                sockets += socket
                connections.incrementAndGet()
                thread(isDaemon = true) {
                    quietly {
                        socket.startHandshake()
                        val phone = runCatching { socket.session.peerCertificates.first() }.getOrNull()
                        play(Talk(socket.inputStream, socket.outputStream, phone as? X509Certificate))
                    }
                    quietly { socket.close() }
                }
            }
        }
    }

    val endpoint = Endpoint(InetAddress.getLoopbackAddress(), server.localPort)

    override fun close() {
        server.close()
        sockets.forEach { quietly { it.close() } }
    }

    private fun quietly(block: () -> Unit) {
        try {
            block()
        } catch (_: Exception) {
            // Phones that hang up or refuse the handshake are what these tests are about.
        }
    }
}

internal fun connector(phone: TestIdentity = TestIdentity(), present: Boolean = true) = TlsConnector(
    phone.keyManager(present), { Route(::Socket) { true } }, "Pixel 8", allowLoopback = true,
)
