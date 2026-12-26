package dev.linkable.core.transport

import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Welcome
import java.io.Closeable
import java.io.IOException
import java.net.InetAddress
import java.net.Socket

data class Endpoint(val address: InetAddress, val port: Int)

data class Route(val openSocket: () -> Socket, val onLink: (InetAddress) -> Boolean)

class PeerError(val code: String) : IOException("Linkable peer rejected the request")
class NoLanRoute : IOException("No LAN route")
class AddressOutsideLan : IOException("Address is outside the LAN")
class PinMismatch : IOException("Linkable identity could not be verified")

interface PeerConnection : Closeable {
    val welcome: Welcome

    /** DER of the actual leaf certificate's SubjectPublicKeyInfo. */
    val peerSpki: ByteArray

    /** DER of the identity used for mutual TLS, available on TLS peers. */
    val localSpki: ByteArray? get() = null

    suspend fun read(): Frame

    /**
     * Waits for its turn to write and only then asks [next] for the frame, so that nothing can go out that has been
     * overtaken by events while it waited. Returns false if [next] had nothing after all.
     */
    suspend fun writeNext(next: suspend () -> Frame?): Boolean

    suspend fun write(frame: Frame) = check(writeNext { frame })
    suspend fun send(message: Message) = write(Frame.JsonFrame(message))
}

interface PendingPeer : Closeable {
    /** Send the only hello after competing TLS handshakes have completed. */
    suspend fun hello(): PeerConnection
}

fun interface PeerConnector {
    suspend fun open(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?): PeerConnection

    suspend fun prepare(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?): PendingPeer =
        object : PendingPeer {
            override suspend fun hello(): PeerConnection = open(endpoint, role, pinnedSpki)
            override fun close() = Unit
        }
}
