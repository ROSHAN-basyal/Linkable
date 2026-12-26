package dev.linkable.core.pairing

import dev.linkable.core.api.PairingError
import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.PairCancel
import dev.linkable.core.protocol.PairCommit
import dev.linkable.core.protocol.PairConfirm
import dev.linkable.core.protocol.PairDone
import dev.linkable.core.protocol.PairNonce
import dev.linkable.core.protocol.PairReveal
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.WireError
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.PeerError
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

class PairFailure(val reason: PairingError) : IOException("Linkable pairing failed")

class PairResult(val name: String, spki: ByteArray) {
    private val certificateKey = spki.copyOf()
    val spki: ByteArray get() = certificateKey.copyOf()
}

class PairClient(
    private val connector: PeerConnector,
    phoneSpki: ByteArray,
    private val random: SecureRandom = SecureRandom(),
) {
    private val phoneHash = sha256(phoneSpki)

    suspend fun pair(endpoint: Endpoint, onCompare: suspend (name: String, code: String) -> Boolean): PairResult {
        val peer = try {
            connector.open(endpoint, Role.Pair, null)
        } catch (error: PeerError) {
            throw PairFailure(error.pairingReason())
        } catch (_: SocketTimeoutException) {
            throw PairFailure(PairingError.Unreachable)
        } catch (_: IOException) {
            throw PairFailure(PairingError.Unreachable)
        }
        return peer.use {
            try {
                val nonce = ByteArray(32).also(random::nextBytes)
                val welcome = peer.welcome
                val pcSpki = peer.peerSpki
                val usedPhoneHash = peer.localSpki?.let { sha256(it) } ?: phoneHash
                if (!MessageDigest.isEqual(phoneHash, usedPhoneHash)) throw PairFailure(PairingError.Failed)
                val pcNonce = withTimeoutOrNull(5_000) {
                    peer.send(PairCommit(pairCommit(nonce).base64()))
                    val message = peer.next()
                    if (message !is PairNonce) throw BadRequest()
                    val revealed = message.nonce.decodeNonce()
                    peer.send(PairReveal(nonce.base64()))
                    revealed
                } ?: throw PairFailure(PairingError.TimedOut)
                val digits = pairCode(usedPhoneHash, sha256(pcSpki), nonce, pcNonce)
                val code = digits.take(3) + " " + digits.drop(3)
                confirm(peer) { onCompare(welcome.name, code) }
                PairResult(welcome.name, pcSpki)
            } catch (error: PairFailure) {
                if (error.reason == PairingError.TimedOut) peer.trySend(PairCancel)
                throw error
            } catch (error: CancellationException) {
                withContext(NonCancellable) { peer.trySend(PairCancel) }
                throw error
            } catch (error: PeerError) {
                throw PairFailure(error.pairingReason())
            } catch (_: BadRequest) {
                peer.trySend(WireError("bad_request", "Invalid request"))
                throw PairFailure(PairingError.Failed)
            } catch (_: IOException) {
                throw PairFailure(PairingError.Unreachable)
            }
        }
    }

    private suspend fun confirm(peer: PeerConnection, approve: suspend () -> Boolean) = coroutineScope {
        val deadline = launch {
            delay(60_000)
            peer.trySend(PairCancel)
            throw PairFailure(PairingError.TimedOut)
        }
        try {
            val local = async { approve() }
            // A decline or disconnect from the PC must dismiss the comparison while the user deliberates.
            val remote = async {
                if (peer.next() != PairConfirm) throw BadRequest()
            }
            select<Unit> {
                local.onAwait { approved ->
                    submitApproval(peer, approved)
                    remote.await()
                }
                remote.onAwait { submitApproval(peer, local.await()) }
            }
            if (peer.next() != PairDone) throw BadRequest()
        } finally {
            deadline.cancel()
        }
    }

    private suspend fun submitApproval(peer: PeerConnection, approved: Boolean) {
        if (!approved) {
            peer.trySend(PairCancel)
            throw PairFailure(PairingError.Declined)
        }
        peer.send(PairConfirm)
    }

    private suspend fun PeerConnection.next(): Message {
        return when (val message = (read() as? Frame.JsonFrame)?.message) {
            null -> throw BadRequest()
            PairCancel -> throw PairFailure(PairingError.Declined)
            is WireError -> throw PeerError(message.code)
            else -> message
        }
    }

    private suspend fun PeerConnection.trySend(message: Message) {
        try {
            withTimeoutOrNull(500) { send(message) }
        } catch (_: IOException) {
            // Declines also close the socket, so the PC can drop the pending attempt.
        }
    }

    private fun PeerError.pairingReason(): PairingError = when (code) {
        "pairing_closed" -> PairingError.NotOpenOnPc
        "busy" -> PairingError.Busy
        "version" -> PairingError.WrongVersion
        else -> PairingError.Failed
    }

    private fun ByteArray.base64(): String = Base64.getEncoder().encodeToString(this)

    private fun String.decodeNonce(): ByteArray {
        if (length != 44) throw BadRequest()
        val bytes = try {
            Base64.getDecoder().decode(this)
        } catch (_: IllegalArgumentException) {
            throw BadRequest()
        }
        if (bytes.size != 32 || this != bytes.base64()) throw BadRequest()
        return bytes
    }
}
