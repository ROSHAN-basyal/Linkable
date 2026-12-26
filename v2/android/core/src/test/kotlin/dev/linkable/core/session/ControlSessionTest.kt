package dev.linkable.core.session

import dev.linkable.core.api.Allowed
import dev.linkable.core.api.Connection
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.features.ScriptedPeer
import dev.linkable.core.protocol.Bye
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.NotifPost
import dev.linkable.core.protocol.Perms
import dev.linkable.core.protocol.Ping
import dev.linkable.core.protocol.Pong
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Terms
import dev.linkable.core.protocol.Unpair
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.PeerError
import java.io.IOException
import java.net.InetAddress
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ControlSessionTest {
    @Test fun connectedStartsWithThePermissionsAndMessagesArriveInOrder() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.connection()
        runCurrent()
        assertEquals(Connection.Connecting, phone.state)
        peer.message(Perms(notifications = true, files = false, terminals = true))
        peer.message(Terms(emptyList()))
        runCurrent()
        assertEquals(Allowed(notifications = true, files = false, terminals = true), (phone.state as Connection.Connected).allowed)
        assertEquals(listOf("connected my-pc", "Perms", "Terms"), phone.log)
    }

    @Test fun retriesQuicklyThenSlowlyWithoutFlicker() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.failure = IOException()
        phone.session.select(phone.pc)
        advanceTimeBy(130_000)
        val pauses = phone.tries.zipWithNext { a, b -> b - a }
        // Every try also listens 750 ms for announcements.
        assertEquals(listOf(1_250L, 1_750L, 2_750L, 5_750L, 10_750L, 30_750L, 30_750L), pauses.take(7))
        assertEquals(OfflineReason.PcNotFound, (phone.state as Connection.Offline).reason)
        assertEquals(1, phone.states.count { it == Connection.Connecting })
    }

    @Test fun aNewReasonToHopeStartsTheQuickPhaseAgain() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.failure = IOException()
        phone.session.select(phone.pc)
        advanceTimeBy(60_000)
        val before = phone.tries.size
        phone.session.retryNow()
        runCurrent()
        assertEquals(before + 1, phone.tries.size)
        assertEquals(Connection.Connecting, phone.state)
        advanceTimeBy(1_300)
        assertEquals(before + 2, phone.tries.size)
    }

    @Test fun aConnectionThatWorkedIsReplacedWithoutAnyTimer() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val first = phone.live()
        advanceTimeBy(20_000)
        first.disconnect()
        runCurrent()
        assertEquals(2, phone.tries.size)
        assertEquals(phone.tries[1], currentTime)
        assertEquals("disconnected", phone.log.last { it != "connected my-pc" })
    }

    @Test fun aPcThatHangsUpAtOnceIsNotHammered() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.onConnect = { it.disconnect() }
        phone.session.select(phone.pc)
        advanceTimeBy(120_000)
        assertTrue("${phone.tries.size} tries", phone.tries.size in 6..9)
        assertEquals(OfflineReason.Failed, (phone.state as Connection.Offline).reason)
    }

    @Test fun anUnknownPhoneStopsTryingUntilAsked() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.failure = PeerError("not_paired")
        phone.session.select(phone.pc)
        advanceTimeBy(500_000)
        assertEquals(1, phone.tries.size)
        assertEquals(OfflineReason.NotTrusted, (phone.state as Connection.Offline).reason)
        phone.session.retryNow()
        runCurrent()
        assertEquals(2, phone.tries.size)
    }

    @Test fun withoutWifiNothingIsTried() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.wifi = false
        phone.session.select(phone.pc)
        advanceTimeBy(3_600_000)
        assertEquals(0, phone.tries.size)
        assertEquals(Connection.Offline(OfflineReason.NoWifi, null), phone.state)
        phone.wifi = true
        phone.session.retryNow()
        phone.live()
        assertTrue(phone.state is Connection.Connected)
    }

    @Test fun aDeadPcIsNoticedByThePingAndAHealthyOneIsNeverDropped() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.live()
        repeat(20) {
            // Network changes, opening the app and pressing "try again" only ask whether the PC is there.
            phone.session.retryNow()
            phone.session.setVisible(it % 2 == 0)
            peer.answerPings(this)
            advanceTimeBy(5_000)
        }
        phone.session.setVisible(false)
        peer.answerPings(this)
        assertEquals(1, phone.tries.size)
        val start = currentTime
        while (!peer.closed && currentTime - start < 200_000) advanceTimeBy(1_000)
        assertTrue("after ${currentTime - start}", currentTime - start in 9_000..71_000)
    }

    @Test fun pingsAreRareInTheBackgroundAndFrequentOnScreen() = runTest(timeout = 5.seconds) {
        for ((visible, expected) in listOf(false to 10, true to 40)) {
            val phone = Phone(this)
            phone.session.setVisible(visible)
            phone.session.select(phone.pc)
            val peer = phone.live()
            var pings = 0
            repeat(600) {
                advanceTimeBy(1_000)
                pings += peer.answerPings(this)
            }
            assertTrue("$pings pings", pings in expected - 1..expected + 1)
            phone.session.select(null)
        }
    }

    @Test fun aNotificationFindsOutQuicklyWhetherTheLinkIsDead() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.live()
        advanceTimeBy(5_000)
        assertTrue(phone.session.sendTo("pc", post()))
        advanceTimeBy(10_100)
        assertTrue(peer.closed)
        assertFalse(phone.log.isEmpty())
        assertEquals("disconnected", phone.log.last { !it.startsWith("connected") })
    }

    @Test fun thePcIsFoundUnderANewAddressAndOthersAreIgnored() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.reachable = setOf(OTHER)
        phone.session.select(phone.pc)
        advanceTimeBy(60_000)
        assertEquals(setOf(HOME), phone.dialled.toSet())
        phone.found.value = listOf(DiscoveredPeer(HOME.copy(port = 9), "somebody-else-00"))
        advanceTimeBy(31_000)
        assertFalse(HOME.copy(port = 9) in phone.dialled)
        val before = currentTime
        phone.found.value = listOf(DiscoveredPeer(OTHER, null))
        phone.live()
        assertEquals(before, currentTime)
        // From now on this is the first address to try.
        phone.dialled.clear()
        phone.found.value = emptyList()
        advanceTimeBy(20_000)
        phone.peers.last().disconnect()
        runCurrent()
        assertEquals(OTHER, phone.dialled.first())
    }

    @Test fun anAnnouncedPcThatRefusesIsNotTriedForEver() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.failure = IOException()
        phone.session.select(phone.pc)
        repeat(60) {
            // Android reports the same service again and again.
            phone.found.value = if (it % 2 == 0) listOf(DiscoveredPeer(HOME, null)) else emptyList()
            advanceTimeBy(1_000)
        }
        assertTrue("${phone.tries.size} tries", phone.tries.size < 20)
    }

    @Test fun goodbyeReconnectsAndUnpairIsHeard() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val first = phone.live()
        advanceTimeBy(11_000)
        first.answerPings(this)
        first.message(Bye)
        val second = phone.live()
        assertTrue(first.closed)
        second.message(Unpair)
        runCurrent()
        assertTrue("Unpair" in phone.log)
        assertTrue(second.closed)
    }

    @Test fun unpairingTellsThePcAndStops() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.live()
        assertTrue(phone.session.unpair("pc"))
        runCurrent()
        assertTrue(generateSequence { peer.outgoing.tryReceive().getOrNull() }.any { it == Frame.JsonFrame(Unpair) })
        assertTrue(peer.closed)
        assertEquals(Connection.NoPc, phone.state)
        advanceTimeBy(600_000)
        assertEquals(1, phone.tries.size)
        assertFalse(phone.session.unpair("pc"))
    }

    @Test fun aMessageForAnotherPcIsRefused() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        phone.live()
        assertFalse(phone.session.sendTo("other", post()))
        phone.session.select(ControlTarget("other", PIN, HOME))
        val second = phone.live()
        assertFalse(phone.session.sendTo("pc", post()))
        assertTrue(phone.peers.first().closed)
        assertFalse(second.closed)
    }

    @Test fun aFloodFromThePcSlowsItDownInsteadOfBreakingTheLink() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.live()
        repeat(5_000) { peer.message(Terms(emptyList())) }
        runCurrent()
        assertEquals(5_000, phone.log.count { it == "Terms" })
        assertFalse(peer.closed)
    }

    @Test fun messagesOfOtherConnectionsAreRefused() = runTest(timeout = 5.seconds) {
        val phone = Phone(this)
        phone.session.select(phone.pc)
        val peer = phone.live()
        peer.message(post())
        runCurrent()
        assertTrue(peer.closed)
        assertFalse("NotifPost" in phone.log)
    }

    private suspend fun ScriptedPeer.answerPings(test: TestScope): Int {
        test.runCurrent()
        val pings = generateSequence { outgoing.tryReceive().getOrNull() }
            .mapNotNull { (it as? Frame.JsonFrame)?.message as? Ping }.toList()
        pings.forEach { message(Pong(it.n)) }
        test.runCurrent()
        return pings.size
    }

    private class Phone(private val test: TestScope) {
        val pc = ControlTarget("pc", PIN, HOME)
        val found = MutableStateFlow<List<DiscoveredPeer>>(emptyList())
        val log = mutableListOf<String>()
        val states = mutableListOf<Connection>()
        val tries = mutableListOf<Long>()
        val dialled = mutableListOf<Endpoint>()
        val peers = mutableListOf<ScriptedPeer>()
        var wifi = true
        var failure: IOException? = null
        var reachable: Set<Endpoint>? = null
        var onConnect: (ScriptedPeer) -> Unit = {}
        private val waiting = Channel<ScriptedPeer>(Channel.UNLIMITED)

        private val connector = object : PeerConnector {
            override suspend fun open(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?): PeerConnection {
                assertEquals(Role.Control, role)
                assertArrayEquals(PIN, pinnedSpki)
                if (tries.lastOrNull() != test.currentTime) tries += test.currentTime
                dialled += endpoint
                failure?.let { throw it }
                if (reachable?.contains(endpoint) == false) throw IOException()
                return ScriptedPeer().also {
                    peers += it
                    onConnect(it)
                    waiting.send(it)
                }
            }
        }

        val session = ControlSession(
            test.backgroundScope, connector, { wifi }, found,
            object : ControlListener {
                override suspend fun connected(pcId: String, pcName: String, endpoint: Endpoint, sender: ControlSender) {
                    log += "connected my-pc"
                }
                override suspend fun received(pcId: String, message: Message) { log += message.toString() }
                override suspend fun disconnected(pcId: String) { log += "disconnected" }
            },
            { test.currentTime }, { test.currentTime }, Backoff { it },
        )
        val state get() = session.state.value

        init {
            test.backgroundScope.launch(UnconfinedTestDispatcher(test.testScheduler)) {
                session.state.collect { states += it }
            }
        }

        suspend fun connection(): ScriptedPeer = waiting.receive()

        suspend fun live(): ScriptedPeer = connection().also {
            it.message(Perms(notifications = true, files = true, terminals = true))
            test.runCurrent()
        }
    }

    private companion object {
        val PIN = ByteArray(91) { 3 }
        val HOME = Endpoint(InetAddress.getByAddress(byteArrayOf(192.toByte(), 168.toByte(), 1, 5)), 47820)
        val OTHER = HOME.copy(address = InetAddress.getByAddress(byteArrayOf(10, 0, 0, 7)))

        fun post() = NotifPost(1, "k", "App", "app", "Title", null, "Text", 0, true, null, null, null)
    }
}
