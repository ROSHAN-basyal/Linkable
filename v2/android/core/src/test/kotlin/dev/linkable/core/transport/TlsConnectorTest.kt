package dev.linkable.core.transport

import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Bye
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Ping
import dev.linkable.core.protocol.Pong
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.WireError
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.Timeout

/** Real TLS over loopback: nobody but the paired PC gets a word out of this phone. */
class TlsConnectorTest {
    @get:Rule val timeout: Timeout = Timeout.seconds(20)

    private val phone = TestIdentity()

    @Test fun bothSidesSeeTheRealCertificatesAndTalk() {
        val seen = AtomicReference<ByteArray>()
        FakePc { talk ->
            seen.set(talk.phone?.let(::certificateSpki))
            assertEquals(Role.Control, talk.welcome().role)
            talk.send(Pong((talk.read() as Ping).n))
        }.use { pc ->
            runBlocking {
                connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki).use { peer ->
                    assertEquals("my-laptop", peer.welcome.name)
                    assertArrayEquals(pc.identity.spki, peer.peerSpki)
                    assertArrayEquals(phone.spki, peer.localSpki)
                    peer.send(Ping(7))
                    assertEquals(Frame.JsonFrame(Pong(7)), peer.read())
                }
            }
            assertArrayEquals(phone.spki, seen.get())
        }
    }

    @Test fun aMessageIsChosenOnlyWhenItIsItsTurn() {
        val heard = AtomicReference<List<Any?>>()
        val done = CountDownLatch(1)
        FakePc { talk ->
            talk.welcome()
            heard.set(listOf(talk.read(), talk.read()))
            done.countDown()
        }.use { pc ->
            runBlocking {
                connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki).use { peer ->
                    val first = CompletableDeferred<Frame>()
                    var wanted: Frame? = Frame.JsonFrame(Ping(2))
                    val slow = async(start = CoroutineStart.UNDISPATCHED) { peer.writeNext { first.await() } }
                    val waiting = async(start = CoroutineStart.UNDISPATCHED) { peer.writeNext { wanted } }
                    // Something changed while the second one was waiting.
                    wanted = null
                    first.complete(Frame.JsonFrame(Ping(1)))
                    assertTrue(slow.await())
                    assertFalse(waiting.await())
                    peer.send(Ping(3))
                    assertTrue(done.await(5, TimeUnit.SECONDS))
                }
            }
            assertEquals(listOf(Ping(1), Ping(3)), heard.get())
        }
    }

    @Test fun aPcWithAnotherKeyHearsNothingInAnyRole() {
        val heard = AtomicReference<Any>()
        FakePc { talk -> heard.set(talk.read()) }.use { impostor ->
            for (role in listOf(Role.Control, Role.Term, Role.File)) {
                assertThrows(PinMismatch::class.java) {
                    runBlocking { connector(phone).open(impostor.endpoint, role, TestIdentity().spki).close() }
                }
            }
            assertEquals(null, heard.get())
        }
    }

    @Test fun withoutAPinOnlyPairingIsPossible() {
        FakePc { it.welcome() }.use { pc ->
            for (role in listOf(Role.Control, Role.Term, Role.File)) {
                assertThrows(IllegalArgumentException::class.java) {
                    runBlocking { connector(phone).open(pc.endpoint, role, null).close() }
                }
            }
            assertThrows(IllegalArgumentException::class.java) {
                runBlocking { connector(phone).open(pc.endpoint, Role.Pair, pc.identity.spki).close() }
            }
            assertEquals(0, pc.connections.get())
            runBlocking { connector(phone).open(pc.endpoint, Role.Pair, null).close() }
        }
    }

    @Test fun otherKeyTypesAreRefusedEvenForPairing() {
        FakePc(TestIdentity("secp384r1")) { it.welcome() }.use { pc ->
            assertThrows(PinMismatch::class.java) {
                runBlocking { connector(phone).open(pc.endpoint, Role.Pair, null).close() }
            }
        }
    }

    @Test fun olderTlsAndOtherProtocolsAreRefused() {
        FakePc(version = "TLSv1.2") { it.welcome() }.use { pc ->
            assertThrows(IOException::class.java) {
                runBlocking { connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki).close() }
            }
        }
        for (alpn in listOf("linkable/3", null)) FakePc(alpn = alpn) { it.welcome() }.use { pc ->
            val error = assertThrows(PeerError::class.java) {
                runBlocking { connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki).close() }
            }
            assertEquals("version", error.code)
        }
    }

    @Test fun aPhoneThatShowsNoCertificateGetsNoConnection() {
        FakePc { it.welcome() }.use { pc ->
            assertThrows(IOException::class.java) {
                runBlocking { connector(phone, present = false).open(pc.endpoint, Role.Control, pc.identity.spki).close() }
            }
        }
    }

    @Test fun theErrorOfThePcIsPassedOn() {
        FakePc { talk ->
            talk.read()
            talk.send(WireError("not_paired", "Unknown phone"))
        }.use { pc ->
            val error = assertThrows(PeerError::class.java) {
                runBlocking { connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki).close() }
            }
            assertEquals("not_paired", error.code)
        }
    }

    @Test fun addressesOutsideTheLanAreNeverDialled() {
        var opened = 0
        val strict = TlsConnector(phone.keyManager(), { Route({ opened++; Socket() }) { false } }, "Pixel 8")
        for (address in listOf("8.8.8.8", "127.0.0.1", "224.0.0.251", "0.0.0.0", "2001:4860:4860::8888")) {
            assertThrows(AddressOutsideLan::class.java) {
                runBlocking { strict.open(Endpoint(InetAddress.getByName(address), 47820), Role.Pair, null).close() }
            }
        }
        val away = TlsConnector(phone.keyManager(), { null }, "Pixel 8")
        assertThrows(NoLanRoute::class.java) {
            runBlocking { away.open(Endpoint(InetAddress.getByName("192.168.1.5"), 47820), Role.Pair, null).close() }
        }
        assertEquals(0, opened)
    }

    @Test fun framesThatDoNotBelongHereEndTheConnection() {
        val garbage = listOf(
            byteArrayOf(0, 0, 0, 0, 0), // no payload at all
            byteArrayOf(127, 0, 0, 0, 1), // two gigabytes
            byteArrayOf(0, 0, 0, 2, 9, 9), // unknown kind
            byteArrayOf(0, 0, 0, 3, 1, 123, 34), // broken JSON
            byteArrayOf(0, 0, 0, 2, 2, 1), // file data on the control connection
        )
        for (bytes in garbage) {
            val answer = AtomicReference<Any>()
            val done = CountDownLatch(1)
            FakePc { talk ->
                talk.welcome()
                talk.output.write(bytes)
                talk.output.flush()
                answer.set(talk.read())
                talk.untilClosed()
                done.countDown()
            }.use { pc ->
                runBlocking {
                    val peer = connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki)
                    assertThrows(BadRequest::class.java) { runBlocking { peer.read() } }
                }
                assertTrue(done.await(5, TimeUnit.SECONDS))
                assertEquals("bad_request", (answer.get() as WireError).code)
            }
        }
    }

    @Test fun aServerThatNeverAnswersIsGivenUp() {
        ServerSocket(0, 5, InetAddress.getLoopbackAddress()).use { silent ->
            val start = System.nanoTime()
            assertThrows(IOException::class.java) {
                runBlocking {
                    connector(phone).open(Endpoint(silent.inetAddress, silent.localPort), Role.Pair, null).close()
                }
            }
            val seconds = (System.nanoTime() - start) / 1e9
            assertTrue("took $seconds s", seconds in 4.0..8.0)
        }
    }

    @Test fun cancellingAHandshakeOrAReadClosesTheSocketAtOnce() {
        val hungUp = CountDownLatch(2)
        ServerSocket(0, 5, InetAddress.getLoopbackAddress()).use { silent ->
            thread(isDaemon = true) {
                silent.accept().use { socket ->
                    var byte = 0
                    while (byte >= 0) byte = socket.getInputStream().read()
                    hungUp.countDown()
                }
            }
            FakePc { talk ->
                talk.welcome()
                talk.untilClosed()
                hungUp.countDown()
            }.use { pc ->
                runBlocking {
                    val dialling = async {
                        connector(phone).open(Endpoint(silent.inetAddress, silent.localPort), Role.Pair, null)
                    }
                    val peer = connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki)
                    val reading = async { peer.read() }
                    delay(200)
                    withTimeout(1_000) {
                        dialling.cancel()
                        reading.cancel()
                        dialling.join()
                        reading.join()
                    }
                }
                assertTrue(hungUp.await(3, TimeUnit.SECONDS))
            }
        }
    }

    @Test fun aDroppedConnectionFailsReadsAndWrites() {
        FakePc { talk ->
            talk.welcome()
            talk.send(Bye)
        }.use { pc ->
            runBlocking {
                val peer = connector(phone).open(pc.endpoint, Role.Control, pc.identity.spki)
                assertEquals(Frame.JsonFrame(Bye), peer.read())
                assertThrows(IOException::class.java) { runBlocking { peer.read() } }
                assertThrows(IOException::class.java) { runBlocking { repeat(100) { peer.send(Ping(1)) } } }
            }
        }
    }

    @Test fun onlyTheExactKeyMatches() {
        val other = TestIdentity()
        assertTrue(isP256(phone.spki) && isP256(other.spki))
        assertFalse(isP256(TestIdentity("secp384r1").spki))
        assertFalse(isP256(phone.spki + 0))
        assertFalse(isP256(ByteArray(0)))
        assertArrayEquals(phone.spki, certificateSpki(phone.certificate))
    }
}
