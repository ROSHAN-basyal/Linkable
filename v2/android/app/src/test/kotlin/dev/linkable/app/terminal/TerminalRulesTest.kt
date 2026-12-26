package dev.linkable.app.terminal

import dev.linkable.app.demo.Demo
import dev.linkable.app.demo.DemoLink
import dev.linkable.app.ui.TextScreen
import dev.linkable.core.api.Connection
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.api.TerminalLink
import kotlin.math.ceil
import kotlin.math.floor
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalRulesTest {
    @Test fun `a live terminal can refuse typing`() = runTest {
        val link = object : TerminalLink by DemoLink(Demo.shell) {
            override fun send(bytes: ByteArray) = false
        }
        val session = TerminalSession(Demo.shell, link, TerminalScreens(::TextScreen), backgroundScope)
        try {
            assertTrue(session.live)
            assertFalse(session.send(byteArrayOf(65)))
        } finally {
            session.close()
        }
    }

    private val cell = CellSize(10f, 20f)
    private fun cellAt(font: Float) = CellSize(font * .6f, ceil(font * 1.2f))

    @Test fun `the drawn size gives the same grid back`() {
        for (font in 14..90) {
            val real = CellSize(font * .6f, ceil(font * 1.17f))
            val grid = GridSize(115, 60)
            assertEquals(grid.columns, floor(GridFit.width(grid, real) / real.width).toInt())
            assertEquals(grid.rows, floor(GridFit.height(grid, real) / real.height).toInt())
        }
    }

    @Test fun `fit to phone shows all columns without changing the grid`() {
        val grid = GridSize(150, 42)
        val font = GridFit.fontToFit(grid, 1080, Int.MAX_VALUE, 40f, ::cellAt)
        assertTrue(GridFit.width(grid, cellAt(font)) <= 1080)
        assertTrue("not smaller than needed", GridFit.width(grid, cellAt(font)) > 1080 * .94)
        assertEquals(40f, GridFit.fontToFit(GridSize(20, 42), 1080, Int.MAX_VALUE, 40f, ::cellAt))
        val large = GridSize(500, 300)
        val bounded = cellAt(GridFit.fontToFit(large, 8190, 8190, 200f, ::cellAt))
        assertTrue(GridFit.width(large, bounded) <= 8190 && GridFit.height(large, bounded) <= 8190)
    }

    @Test fun `the cursor stays in view while the keyboard slides in`() {
        val grid = GridSize(40, 40)
        assertEquals("cursor at the top: nothing moves", 0f, GridFit.top(400, grid, cell, 3))
        assertEquals("cursor at the bottom: the bottom stays", -400f, GridFit.top(400, grid, cell, 39))
        assertEquals("in between: just enough", -20f, GridFit.top(400, grid, cell, 20))
        assertEquals("the keyboard goes, with history above", 400f, GridFit.top(1200, grid, cell, 39))
        assertEquals("the keyboard goes, after clear", 0f, GridFit.top(1200, grid, cell, 0))
        assertEquals("a gap of less than a line is left at the bottom", 0f, GridFit.top(815, grid, cell, 39))
        assertEquals("the cursor stays visible on a wide grid", -30f, GridFit.left(200, grid, cell, 22))
        assertEquals("a cursor already in view leaves the left edge alone", 0f, GridFit.left(200, grid, cell, 5))
    }

    @Test fun `zooming keeps the point under the fingers`() {
        val zoomed = Viewpoint(1f, 0f, 100f).zoomedBy(2f, 300f, 400f, 6f)
        assertEquals(Viewpoint(2f, -300f, -200f), zoomed)
        assertEquals("no smaller than fitted", 1f, Viewpoint().zoomedBy(.2f, 0f, 0f, 6f).zoom)
        assertEquals(6f, Viewpoint().zoomedBy(100f, 0f, 0f, 6f).zoom)
    }

    @Test fun `moving stops at the edges`() {
        val view = Viewpoint(3f, -100f, -50f).movedBy(500f, -5000f).within(400f, 800f, 1200f, 1000f)
        assertEquals(Viewpoint(3f, 0f, -200f), view)
        assertEquals("small content is at the top, in the middle", Viewpoint(1f, 50f, 0f), Viewpoint().within(400f, 800f, 300f, 300f))
        assertTrue(view.canMove(-1f, 0f, 400f, 800f, 1200f, 1000f))
        assertFalse(view.canMove(1f, 0f, 400f, 800f, 1200f, 1000f))
        assertFalse(view.canMove(0f, -1f, 400f, 800f, 1200f, 1000f))
    }

    @Test fun `who gets a drag`() {
        val stuck = { _: Float, _: Float -> false }
        val free = { _: Float, _: Float -> true }
        assertEquals(DragOwner.Pages, dragOwner(30f, 5f, stuck, false))
        assertEquals("a slanted drag scrolls", DragOwner.Terminal, dragOwner(20f, 18f, stuck, false))
        assertEquals(DragOwner.Terminal, dragOwner(2f, -30f, stuck, false))
        assertEquals(DragOwner.Wheel, dragOwner(2f, -30f, stuck, true))
        assertEquals("turning the page still works in full-screen programs", DragOwner.Pages, dragOwner(-30f, 3f, stuck, true))
        assertEquals(DragOwner.Pan, dragOwner(-30f, 3f, free, true))
        assertEquals("at the edge of a zoomed screen", DragOwner.Pages, dragOwner(-30f, 0f, { dx, _ -> dx > 0 }, false))
    }

    @Test fun `where a swipe comes to rest`() {
        assertEquals(1, pageToSettleOn(1, 1.3f, 0f, 3))
        assertEquals(2, pageToSettleOn(1, 1.6f, 0f, 3))
        assertEquals("a quick flick is enough", 2, pageToSettleOn(1, 1.1f, 3f, 3))
        assertEquals(0, pageToSettleOn(1, .9f, -3f, 3))
        assertEquals("flicked back: stay", 1, pageToSettleOn(1, 1.2f, -3f, 3))
        assertEquals("no page there", 2, pageToSettleOn(2, 2f, 5f, 3))
        assertEquals(0, pageToSettleOn(0, 0f, -5f, 3))
    }

    @Test fun `the open terminal and its neighbours stay attached`() {
        val ids = listOf("a", "b", "c", "d")
        assertEquals(setOf("a", "b"), attachedAround(ids, 0))
        assertEquals(setOf("b", "c", "d"), attachedAround(ids, 2))
        assertEquals(setOf("a"), attachedAround(listOf("a"), 0))
        assertEquals(emptySet<String>(), attachedAround(emptyList(), 0))
        assertEquals("not there", emptySet<String>(), attachedAround(ids, -1))
    }

    private val connected = Connection.Connected(0, Demo.all)
    private val away = Connection.Offline(OfflineReason.PcNotFound, null)

    @Test fun `tabs keep the order in which terminals were shared`() {
        val shelf = TerminalShelf().next("pc", connected, listOf(Demo.shell, Demo.claude, Demo.cargo, Demo.claude))
        assertEquals(listOf(Demo.claude, Demo.cargo, Demo.shell), shelf.terminals)
    }

    @Test fun `tabs survive a lost connection, but not another PC or an empty list from the PC`() {
        val shelf = TerminalShelf("pc", listOf(Demo.claude))
        assertEquals(shelf, shelf.next("pc", away, emptyList()))
        assertEquals(shelf, shelf.next("pc", Connection.Connecting, emptyList()))
        assertEquals(TerminalShelf("other"), shelf.next("other", away, emptyList()))
        assertEquals(TerminalShelf("pc"), shelf.next("pc", connected, emptyList()))
    }

    @Test fun `a terminal that ends in front stays until another one is there`() {
        val shelf = TerminalShelf("pc", listOf(Demo.claude, Demo.cargo, Demo.shell))
        val left = listOf(Demo.claude, Demo.shell)
        val after = shelf.next("pc", connected, left, inFront = Demo.cargo.id)
        assertEquals(listOf(Demo.claude, Demo.cargo, Demo.shell), after.terminals)
        assertEquals("the next list does not change that", after, after.next("pc", connected, left, Demo.cargo.id))
        assertEquals(after, after.showing(Demo.cargo.id))
        assertEquals(TerminalShelf("pc", left), after.showing(Demo.shell.id))
        assertEquals("others go at once", TerminalShelf("pc", left), shelf.next("pc", connected, left, Demo.shell.id))
        assertEquals("another PC knows nothing of it", TerminalShelf("other", left), shelf.next("other", connected, left, Demo.cargo.id))
    }

    @Test fun `a new terminal comes to the front unless the user is typing`() {
        val before = TerminalShelf("pc", listOf(Demo.claude))
        val after = TerminalShelf("pc", listOf(Demo.claude, Demo.cargo))
        assertEquals(Demo.cargo.id, after.arrival(before, typing = false))
        assertNull(after.arrival(before, typing = true))
        assertNull("the first list is no news", after.arrival(TerminalShelf(), typing = false))
        assertNull("another PC's list neither", after.arrival(before.copy(pcId = "other"), typing = false))
        assertNull(before.arrival(after, typing = false))
    }

    @Test fun `tab names`() {
        fun name(title: String) = tabName(Demo.claude.copy(title = title))
        assertEquals("api" to "claude", name("api · claude"))
        assertEquals("api" to null, name("api"))
        assertEquals("a · b" to null, tabName(Demo.claude.copy(title = "a · b")).let { (a, b) -> "$a · $b" to null })
        assertEquals("claude" to null, name(""))
        assertEquals(Demo.claude.id to null, tabName(Demo.claude.copy(title = " ", program = "")))
    }

    @Test fun `the emulator's answer about the cursor`() {
        assertEquals(CursorPosition(11, 39), TermlibScreen.cursorPositionIn("\u001b[12;40R".toByteArray()))
        assertEquals(CursorPosition(0, 0), TermlibScreen.cursorPositionIn("\u001b[0;0R".toByteArray()))
        assertNull(TermlibScreen.cursorPositionIn("\u001b[?1;2c".toByteArray()))
        assertNull(TermlibScreen.cursorPositionIn("\u001b[99999999999;1R".toByteArray()))
    }

    @Test fun `font sizes snap to half steps`() {
        assertEquals(12.5f, snapFont(12.37f))
        assertEquals(MIN_FONT_SP, snapFont(1f))
        assertEquals(MAX_FONT_SP, snapFont(99f))
    }
}
