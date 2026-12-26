package dev.linkable.core.terminal

import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.api.TerminalStatus
import dev.linkable.core.api.TerminalStatus.Phase
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.features.ScriptedPeer
import dev.linkable.core.protocol.Attach
import dev.linkable.core.protocol.Exit
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Meta
import dev.linkable.core.protocol.Release
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Size
import dev.linkable.core.protocol.Take
import dev.linkable.core.protocol.WireError
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class TerminalClientTest {
    @Test fun attachesShowsTheFirstPictureAndReattachesByItself() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val first = pc.connection()
        assertEquals(Attach(term = "term", cols = 80, rows = 24), first.sent())
        first.message(Size(100, 40, "pc"))
        first.incoming.send(snapshot(100, 40, true, byteArrayOf(1, 2)))
        runCurrent()
        assertTrue(pc.screen.isEmpty())
        first.incoming.send(snapshot(100, 40, false, byteArrayOf(3)))
        first.incoming.send(Frame.Output(byteArrayOf(4)))
        runCurrent()
        assertEquals(TerminalStatus(Phase.Live, 100, 40, null), pc.status)
        assertArrayEquals(byteArrayOf(1, 2, 3), (pc.screen[0] as ScreenEvent.Snapshot).bytes)
        assertArrayEquals(byteArrayOf(4), (pc.screen[1] as ScreenEvent.Output).bytes)

        first.disconnect()
        runCurrent()
        assertEquals(Phase.Reconnecting, pc.status.phase)
        val second = pc.connection()
        assertEquals(Attach(term = "term", cols = 80, rows = 24), second.sent())
        second.picture(52, 18, "pc")
        runCurrent()
        assertEquals(TerminalStatus(Phase.Live, 52, 18, null), pc.status)
        second.message(Exit(3))
        runCurrent()
        assertEquals(Phase.Ended, pc.status.phase)
        assertEquals(3, pc.status.exitCode)
        assertTrue(first.closed && second.closed)
    }

    @Test fun typedBytesKeepTheirOrderAndAreNeverPartlySent() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        assertFalse(pc.viewer.send(byteArrayOf(99)))
        val peer = pc.live()
        val expected = ByteArrayOutputStream()
        fun type(bytes: ByteArray) {
            assertTrue(pc.viewer.send(bytes))
            expected.write(bytes)
            // The caller may use its buffer again.
            bytes.fill(99)
        }
        type(byteArrayOf(6))
        type(byteArrayOf(7))
        type(ByteArray(200_000) { it.toByte() })
        type(byteArrayOf(8))
        // Too much for the queue: nothing of it may arrive.
        assertFalse(pc.viewer.send(ByteArray(5 * 1024 * 1024)))
        type(byteArrayOf(9))
        runCurrent()
        val received = ByteArrayOutputStream()
        while (true) {
            val frame = peer.outgoing.tryReceive().getOrNull() ?: break
            val bytes = (frame as Frame.Input).bytes
            assertTrue(bytes.size <= 64 * 1024)
            received.write(bytes)
        }
        assertArrayEquals(expected.toByteArray(), received.toByteArray())
    }

    @Test fun nothingTypedWhileDisconnectedIsSentLater() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        pc.live().disconnect()
        runCurrent()
        assertFalse(pc.viewer.send("rm -r x\r".encodeToByteArray()))
        val peer = pc.live()
        assertNull(peer.outgoing.tryReceive().getOrNull())
    }

    @Test fun reportsVisibilityAfterSettlingAndClearsItWhenLeaving() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val peer = pc.live()
        pc.viewer.setActive(true)
        advanceTimeBy(399)
        pc.viewer.setActive(false)
        advanceTimeBy(1_000)
        assertNull(peer.outgoing.tryReceive().getOrNull())
        pc.viewer.setActive(true)
        advanceTimeBy(401)
        assertEquals(Take, peer.sent())
        pc.viewer.setActive(false)
        assertEquals(Release, peer.sent())
    }

    @Test fun pcTypingIsReportedWithoutChangingTheScreenOrInterruptingVisibility() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val peer = pc.live()
        val grid = pc.status.columns to pc.status.rows
        peer.message(meta(1_000, pcInput = 41))
        pc.viewer.setActive(true)
        advanceTimeBy(401)
        assertEquals(Take, peer.sent())
        assertEquals(41L, pc.status.pcInput)
        peer.message(meta(0, pcInput = 42))
        runCurrent()
        assertEquals(42L, pc.status.pcInput)
        assertEquals(grid, pc.status.columns to pc.status.rows)
        assertEquals(1, pc.screen.size)
        assertNull(peer.outgoing.tryReceive().getOrNull())
        pc.viewer.setActive(false)
        assertEquals(Release, peer.sent())
    }

    @Test fun invalidPicturesEndTheConnection() = runTest(timeout = 5.seconds) {
        val part = ByteArray(1024 * 1024 - 4)
        val bad: List<suspend (ScriptedPeer) -> Unit> = listOf(
            { it.message(Size(80, 24, "none")); it.incoming.send(snapshot(79, 24, false, byteArrayOf(1))) },
            { it.incoming.send(snapshot(80, 24, false, byteArrayOf(1))) },
            { it.incoming.send(Frame.Output(byteArrayOf(1))) },
            { it.message(Size(501, 24, "none")) },
            { it.message(Size(80, 24, "root")) },
            { it.message(Size(80, 24, "none")); it.incoming.send(snapshot(80, 24, true, ByteArray(0))) },
            { it.message(Size(80, 24, "none")); repeat(9) { _ -> it.incoming.send(snapshot(80, 24, true, part)) } },
        )
        for (attack in bad) {
            val pc = Host(this)
            val peer = pc.connection()
            peer.sent()
            attack(peer)
            assertEquals("bad_request", (peer.sent() as WireError).code)
            runCurrent()
            assertTrue(peer.closed)
            assertTrue(pc.screen.isEmpty())
            pc.viewer.close()
        }
    }

    @Test fun goneAndForbiddenTerminalsAreNotTriedAgain() = runTest(timeout = 5.seconds) {
        for ((code, phase) in listOf("not_found" to Phase.Ended, "not_allowed" to Phase.NotAllowed)) {
            val pc = Host(this)
            pc.connection().message(WireError(code, "No"))
            advanceTimeBy(60_000)
            assertEquals(phase, pc.status.phase)
            assertEquals(1, pc.opened)
        }
    }

    @Test fun waitsWhileThePcIsAwayAndReturnsAtOnce() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val peer = pc.live()
        pc.online(false)
        peer.disconnect()
        advanceTimeBy(600_000)
        assertEquals(1, pc.opened)
        assertEquals(Phase.Reconnecting, pc.status.phase)
        pc.online(true)
        runCurrent()
        assertEquals(2, pc.opened)
    }

    @Test fun aConnectionThatDiesWithTheControlConnectionIsReplaced() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val silent = pc.live()
        advanceTimeBy(3_600_000)
        assertEquals(Phase.Live, pc.status.phase)
        pc.online(false)
        advanceTimeBy(3_001)
        assertEquals(Phase.Reconnecting, pc.status.phase)
        assertTrue(silent.closed)
        pc.online(true)
        val talking = pc.live()
        pc.online(false)
        repeat(10) {
            advanceTimeBy(1_000)
            talking.incoming.send(Frame.Output(byteArrayOf(1)))
        }
        assertEquals(Phase.Live, pc.status.phase)
        assertFalse(talking.closed)
    }

    @Test fun losingThePermissionStopsTheView() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val peer = pc.live()
        pc.route.value = pc.route.value.copy(terminals = false)
        runCurrent()
        assertEquals(Phase.NotAllowed, pc.status.phase)
        assertTrue(peer.closed)
        pc.route.value = pc.route.value.copy(terminals = true)
        pc.live()
        assertEquals(Phase.Live, pc.status.phase)
    }

    @Test fun closingDetachesForGood() = runTest(timeout = 5.seconds) {
        val pc = Host(this)
        val peer = pc.live()
        pc.viewer.close()
        assertFalse(pc.viewer.send(byteArrayOf(1)))
        pc.viewer.setActive(true)
        advanceTimeBy(60_000)
        assertTrue(peer.closed)
        assertEquals(1, pc.opened)
        assertNull(peer.outgoing.tryReceive().getOrNull())
    }

    private class Host(private val test: TestScope) {
        var opened = 0
        private val waiting = Channel<ScriptedPeer>(Channel.UNLIMITED)
        val route = MutableStateFlow(
            FeatureRoute("pc", files = false, terminals = true, online = true) { role ->
                assertEquals(Role.Term, role)
                opened++
                ScriptedPeer().also { waiting.send(it) }
            },
        )
        val viewer = TerminalViewer(test.backgroundScope, route, "pc", "term") { test.testScheduler.currentTime }
        val screen = mutableListOf<ScreenEvent>()
        val status get() = viewer.status.value

        init {
            test.backgroundScope.launch(UnconfinedTestDispatcher(test.testScheduler)) {
                viewer.screen.collect {
                    // Whoever draws a picture must already see its size.
                    if (it is ScreenEvent.Snapshot) assertEquals(it.columns to it.rows, status.columns to status.rows)
                    screen.add(it)
                }
            }
        }

        fun online(online: Boolean) {
            route.value = route.value.copy(online = online)
        }

        suspend fun connection(): ScriptedPeer = waiting.receive()

        suspend fun live(): ScriptedPeer {
            val peer = connection()
            assertTrue(peer.sent() is Attach)
            peer.picture(80, 24, "pc")
            test.testScheduler.runCurrent()
            return peer
        }
    }

    private companion object {
        fun meta(age: Long, pcInput: Long) =
            Meta("term", "title", "/test", "sh", "shell", 0, 100, 40, true, false, false, age, pcInput = pcInput)

        fun snapshot(cols: Int, rows: Int, more: Boolean, body: ByteArray): Frame.Snapshot {
            val flags = if (more) 0x8000 else 0
            return Frame.Snapshot(
                ByteBuffer.allocate(4 + body.size)
                    .putShort((cols or flags).toShort()).putShort(rows.toShort()).put(body).array(),
            )
        }

        suspend fun ScriptedPeer.sent(): Message = (outgoing.receive() as Frame.JsonFrame).message

        suspend fun ScriptedPeer.picture(columns: Int, rows: Int, owner: String) {
            message(Size(columns, rows, owner))
            incoming.send(snapshot(columns, rows, false, byteArrayOf(8)))
        }
    }
}
