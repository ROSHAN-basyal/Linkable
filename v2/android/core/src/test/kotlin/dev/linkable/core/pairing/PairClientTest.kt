package dev.linkable.core.pairing

import dev.linkable.core.api.PairingError
import dev.linkable.core.features.ScriptedPeer
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.PairCancel
import dev.linkable.core.protocol.PairCommit
import dev.linkable.core.protocol.PairConfirm
import dev.linkable.core.protocol.PairDone
import dev.linkable.core.protocol.PairNonce
import dev.linkable.core.protocol.PairReveal
import dev.linkable.core.protocol.WireError
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.FakePc
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.PeerError
import dev.linkable.core.transport.TestIdentity
import dev.linkable.core.transport.certificateSpki
import dev.linkable.core.transport.connector
import java.io.IOException
import java.net.InetAddress
import java.util.Base64
import java.util.concurrent.atomic.AtomicReference
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PairClientTest {
    private val phone = TestIdentity()
    private val nonce = ByteArray(32) { it.toByte() }

    /** Runs the PC side of a real pairing and returns the code it would show. */
    private fun FakePc.Talk.pair(pc: TestIdentity): String {
        welcome()
        val commit = Base64.getDecoder().decode((read() as PairCommit).commit)
        send(PairNonce(Base64.getEncoder().encodeToString(nonce)))
        val phoneNonce = Base64.getDecoder().decode((read() as PairReveal).nonce)
        assertArrayEquals(pairCommit(phoneNonce), commit)
        return pairCode(sha256(certificateSpki(requireNotNull(phone))), sha256(pc.spki), phoneNonce, nonce)
    }

    @Test fun bothSidesShowTheSameCodeAndThePinIsTheCertificateOfThisConnection() {
        val pcCode = AtomicReference<String>()
        FakePc { talk ->
            pcCode.set(talk.pair(identity))
            talk.send(PairConfirm)
            assertEquals(PairConfirm, talk.read())
            talk.send(PairDone)
        }.use { pc ->
            var shown = ""
            val result = runBlocking {
                withTimeout(10_000) {
                    PairClient(connector(phone), phone.spki).pair(pc.endpoint) { name, code ->
                        assertEquals("my-laptop", name)
                        shown = code
                        true
                    }
                }
            }
            assertEquals(pcCode.get(), shown.replace(" ", ""))
            assertArrayEquals(pc.identity.spki, result.spki)
        }
    }

    @Test fun somebodyInTheMiddleProducesDifferentCodes() {
        // The attacker talks to both sides with a certificate of its own and passes the nonces on.
        val attacker = TestIdentity()
        val phoneNonce = ByteArray(32) { 9 }
        val onPhone = pairCode(sha256(phone.spki), sha256(attacker.spki), phoneNonce, nonce)
        val onPc = pairCode(sha256(attacker.spki), sha256(TestIdentity().spki), phoneNonce, nonce)
        assertNotEquals(onPhone, onPc)
    }

    @Test fun nothingIsStoredBeforeTheUserAgreesWhateverThePcClaims() = runTest(timeout = 5.seconds) {
        val pc = Script(this)
        pc.greet()
        pc.peer.message(PairConfirm)
        pc.peer.message(PairDone)
        runCurrent()
        assertFalse(pc.result.isCompleted)
        assertNull(pc.peer.outgoing.tryReceive().getOrNull())
        pc.user.complete(false)
        assertEquals(PairCancel, pc.sent())
        assertEquals(PairingError.Declined, pc.failure())
    }

    @Test fun thePhoneAloneCannotFinishEither() = runTest(timeout = 5.seconds) {
        val pc = Script(this)
        pc.greet()
        pc.user.complete(true)
        assertEquals(PairConfirm, pc.sent())
        pc.peer.message(PairDone)
        assertEquals(PairingError.Failed, pc.failure())
    }

    @Test fun aDeclineOnThePcEndsTheComparison() = runTest(timeout = 5.seconds) {
        val pc = Script(this)
        pc.greet()
        pc.peer.message(PairCancel)
        assertEquals(PairingError.Declined, pc.failure())
        assertTrue(pc.peer.closed)
    }

    @Test fun theComparisonEndsAfterAMinute() = runTest(timeout = 5.seconds) {
        val pc = Script(this)
        pc.greet()
        assertEquals(PairingError.TimedOut, pc.failure())
        assertEquals(60_000, currentTime)
        assertEquals(PairCancel, pc.sent())
    }

    @Test fun leavingTheScreenTellsThePc() = runTest(timeout = 5.seconds) {
        val pc = Script(this)
        pc.greet()
        pc.result.cancel()
        runCurrent()
        assertEquals(PairCancel, pc.sent())
        assertTrue(pc.peer.closed)
    }

    @Test fun badNoncesAndSilenceFail() = runTest(timeout = 5.seconds) {
        val invalid = listOf("", "AAAA", "x".repeat(44), Base64.getEncoder().encodeToString(ByteArray(33)))
        for (nonce in invalid) {
            val pc = Script(this)
            assertTrue(pc.sent() is PairCommit)
            pc.peer.message(PairNonce(nonce))
            assertEquals(PairingError.Failed, pc.failure())
            assertTrue(pc.sent() is WireError)
        }
        val silent = Script(this)
        assertEquals(PairingError.TimedOut, silent.failure())
    }

    @Test fun reasonsAreTranslated() = runTest(timeout = 5.seconds) {
        val reasons = mapOf(
            PeerError("pairing_closed") to PairingError.NotOpenOnPc, PeerError("busy") to PairingError.Busy,
            PeerError("version") to PairingError.WrongVersion, PeerError("other") to PairingError.Failed,
            IOException() to PairingError.Unreachable,
        )
        for ((error, reason) in reasons) {
            val client = PairClient({ _, _, _ -> throw error }, phone.spki)
            val failure = runCatching { client.pair(ENDPOINT) { _, _ -> true } }.exceptionOrNull()
            assertEquals(reason, (failure as PairFailure).reason)
        }
    }

    private inner class Script(test: TestScope) {
        val peer = ScriptedPeer()
        val user = CompletableDeferred<Boolean>()
        val result = test.backgroundScope.async {
            runCatching { PairClient(PeerConnector { _, _, _ -> peer }, phone.spki).pair(ENDPOINT) { _, _ -> user.await() } }
        }

        suspend fun sent(): Message = (peer.outgoing.receive() as Frame.JsonFrame).message

        suspend fun greet() {
            assertTrue(sent() is PairCommit)
            peer.message(PairNonce(Base64.getEncoder().encodeToString(nonce)))
            assertTrue(sent() is PairReveal)
        }

        suspend fun failure(): PairingError? = (result.await().exceptionOrNull() as? PairFailure)?.reason
    }

    private companion object {
        val ENDPOINT = Endpoint(InetAddress.getLoopbackAddress(), 1)
    }
}
