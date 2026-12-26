package dev.linkable.app.ui

import android.view.inputmethod.EditorInfo
import androidx.activity.ComponentActivity
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import dev.linkable.app.demo.Demo
import dev.linkable.app.demo.DemoLink
import dev.linkable.app.demo.DemoLinkable
import dev.linkable.app.demo.DemoScreens
import dev.linkable.core.api.Connection
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.api.TerminalInfo
import dev.linkable.core.api.TerminalStatus.Phase
import dev.linkable.core.api.UiEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode

/** What a finger and a keyboard do to the terminals, from the glass down to the bytes. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class TerminalUseTest {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()
    private val stage by lazy { Stage(rule) }
    private val links get() = stage.linkable.links

    @Before fun phone() = RuntimeEnvironment.setQualifiers("w411dp-h891dp-420dpi")

    private fun open(prepare: (TerminalInfo) -> DemoLink = { DemoLink(it) }) = stage.open(DemoLinkable().apply { this.prepare = prepare })

    private fun swipe(from: Offset, to: Offset, ms: Long = 150) {
        rule.onRoot().performTouchInput { swipe(Offset(from.x * width, from.y * height), Offset(to.x * width, to.y * height), ms) }
        stage.settle()
    }

    private fun turnLeft() = swipe(Offset(.8f, .5f), Offset(.2f, .5f))
    private fun tab(name: String) = rule.onNodeWithContentDescription(name, substring = true)
    private fun sent(info: TerminalInfo) = links.getValue(info.id).sent.joinToString("") { it.decodeToString() }

    private fun input() = stage.input()

    private fun type(text: String) {
        rule.runOnUiThread { input().onCreateInputConnection(EditorInfo()).commitText(text, 1) }
        stage.settle()
    }

    private fun list(terminals: List<TerminalInfo>) {
        rule.runOnUiThread { stage.linkable.state.value = stage.linkable.state.value.copy(terminals = terminals) }
        stage.settle()
    }

    @Test fun `a swipe turns to the next terminal, and only that one decides its size`() {
        open()
        tab("Linkable-v2, claude").assertIsSelected()
        assertTrue(links.getValue("a1").isActive)
        assertEquals("the neighbour is there already", setOf("a1", "b2"), links.keys)
        turnLeft()
        tab("api, cargo").assertIsSelected()
        assertEquals(setOf("a1", "b2", "c3"), links.keys)
        assertEquals(listOf(false, true, false), listOf("a1", "b2", "c3").map { links.getValue(it).isActive })
        swipe(Offset(.2f, .5f), Offset(.8f, .5f))
        tab("Linkable-v2, claude").assertIsSelected()
        assertTrue("two pages away: let go", links.getValue("c3").isClosed)
    }

    @Test fun `scrolling up and down does not turn the page`() {
        open()
        swipe(Offset(.4f, .3f), Offset(.6f, .6f))
        tab("Linkable-v2, claude").assertIsSelected()
        assertEquals("a shell has its own history", "", sent(Demo.claude))
    }

    @Test fun `typing goes to the terminal in front`() {
        open()
        type("yes")
        turnLeft()
        type("q")
        assertEquals("yes", sent(Demo.claude))
        assertEquals("q", sent(Demo.cargo))
    }

    @Test fun `keys of the row`() {
        open()
        for (key in listOf("Escape", "Tab", "Up", "Control C, stop", "Enter")) rule.onNodeWithContentDescription(key).performClick()
        rule.onNodeWithContentDescription("Control").performClick()
        type("d")
        assertEquals("\u001b\t\u001b[A\u0003\r\u0004", sent(Demo.claude))
    }

    @Test fun `holding an arrow repeats it`() {
        open()
        rule.onNodeWithContentDescription("Down").performTouchInput { down(center); advanceEventTime(700); up() }
        val times = sent(Demo.claude).split("\u001b[B").size - 1
        assertTrue("$times times", times in 3..8)
    }

    @Test fun `tapping a tab turns to it`() {
        open()
        tab("notes, bash").performTouchInput { click() }
        stage.settle()
        tab("notes, bash").assertIsSelected()
        assertTrue(links.getValue("c3").isActive)
    }

    @Test fun `fitting and typing keep the PC grid`() {
        open { if (it.id == "a1") DemoLink(it, content = DemoScreens::wide, pcSize = 150 to 42) else DemoLink(it) }
        rule.onNodeWithContentDescription("Terminal menu").performClick()
        rule.onNodeWithText("Fit to phone").performClick()
        stage.settle()
        rule.onRoot().performTouchInput { click(Offset(width * .5f, height * .7f)) }
        stage.settle()
        type("abc")
        val status = links.getValue("a1").status.value
        assertEquals(150 to 42, status.columns to status.rows)
        assertEquals("abc", sent(Demo.claude))
        rule.onNodeWithContentDescription("Terminal menu").performClick()
        rule.onNodeWithText("Actual size").assertExists()
    }

    @Test fun `ending asks first`() {
        open()
        rule.onNodeWithContentDescription("Terminal menu").performClick()
        rule.onNodeWithText("End terminal").performClick()
        stage.settle()
        assertFalse(stage.linkable.calls.any { it.startsWith("end") })
        rule.onNodeWithText("End").performClick()
        stage.settle()
        assertTrue("end a1" in stage.linkable.calls)
        tab("api, cargo").assertIsSelected()
    }

    @Test fun `when the PC goes away the screen stays and nothing is typed`() {
        open()
        rule.runOnUiThread {
            stage.linkable.state.value = Demo.connected.copy(connection = Connection.Offline(OfflineReason.PcNotFound, null), terminals = emptyList())
            links.values.forEach { it.status.value = it.status.value.copy(phase = Phase.Reconnecting) }
        }
        stage.settle()
        tab("Linkable-v2, claude").assertIsSelected()
        type("lost")
        assertEquals("", sent(Demo.claude))
        rule.onNodeWithText("Try again").performClick()
        assertTrue("reconnect" in stage.linkable.calls)
    }

    @Test fun `a notification opens its terminal from anywhere`() {
        open()
        rule.onNodeWithText("Files").performClick()
        stage.settle()
        rule.runOnUiThread { stage.linkable.events.tryEmit(UiEvent.OpenTerminal("c3")) }
        stage.settle()
        tab("notes, bash").assertIsSelected()
    }

    @Test fun `a notification opens its terminal from another terminal`() {
        open()
        rule.runOnUiThread { stage.linkable.events.tryEmit(UiEvent.OpenTerminal("c3")) }
        stage.settle()
        tab("notes, bash").assertIsSelected()
        assertTrue(links.getValue("c3").isActive)
        type("y")
        assertEquals("y", sent(Demo.shell))
    }

    @Test fun `a newly shared terminal comes to the front, but not away from someone typing`() {
        val newer = Demo.shell.copy(id = "d4", title = "web · bash", created = 4)
        val newest = Demo.shell.copy(id = "e5", title = "docs · bash", created = 5)
        open()
        list(listOf(Demo.claude, Demo.cargo, Demo.shell, newer))
        tab("web, bash").assertIsSelected()
        type("l")
        list(listOf(Demo.claude, Demo.cargo, Demo.shell, newer, newest))
        tab("web, bash").assertIsSelected()
    }

    @Test fun `what is typed never reaches a page that only passes by`() {
        open()
        rule.mainClock.autoAdvance = false
        tab("notes, bash").performTouchInput { click() }
        repeat(30) {
            rule.mainClock.advanceTimeByFrame()
            rule.runOnUiThread { input().type("x") }
        }
        rule.mainClock.autoAdvance = true
        stage.settle()
        tab("notes, bash").assertIsSelected()
        assertEquals("", sent(Demo.cargo))
        assertTrue("typing arrives where the user is going", sent(Demo.shell).isNotEmpty())
    }

    @Test fun `a terminal that ends under the fingers stays, and the next one gets nothing`() {
        open()
        turnLeft()
        rule.runOnUiThread {
            links.getValue("b2").status.value = links.getValue("b2").status.value.copy(phase = Phase.Ended, exitCode = 0)
        }
        list(listOf(Demo.claude, Demo.shell))
        tab("api, cargo").assertIsSelected()
        type("y\n")
        assertEquals("", sent(Demo.claude) + sent(Demo.cargo) + sent(Demo.shell))
        assertTrue(stage.shows("Ended"))
        rule.onNodeWithText("Close").performClick()
        stage.settle()
        tab("api, cargo").assertDoesNotExist()
        tab("notes, bash").assertIsSelected()
    }

    @Test fun `an ended terminal goes when its page is left`() {
        open()
        turnLeft()
        list(listOf(Demo.claude, Demo.shell))
        turnLeft()
        tab("notes, bash").assertIsSelected()
        tab("api, cargo").assertDoesNotExist()
        assertTrue(links.getValue("b2").isClosed)
        type("ls")
        assertEquals("ls", sent(Demo.shell))
    }

    @Test fun `one that ends beside the page does not disturb the typing`() {
        open()
        turnLeft()
        type("car")
        list(listOf(Demo.cargo, Demo.shell))
        tab("api, cargo").assertIsSelected()
        assertEquals("the line is still known", "car", input().content.toString())
        type("go")
        assertEquals("cargo", sent(Demo.cargo))
        assertEquals("", sent(Demo.shell))
    }

    @Test fun `once the PC types too, the line is forgotten`() {
        open()
        type("abc")
        rule.runOnUiThread { links.getValue("a1").let { it.status.value = it.status.value.copy(pcInput = 1) } }
        stage.settle()
        assertEquals("", input().content.toString())
    }

    @Test fun `pasting several lines asks first where they would run at once`() {
        open { DemoLink(it, bracketedPaste = false) }
        type("make\nmake install\n")
        assertTrue(stage.shows("Paste 2 lines?"))
        rule.onNodeWithText("Cancel").performClick()
        stage.settle()
        assertFalse(stage.shows("Paste 2 lines?"))
        assertEquals("", sent(Demo.claude))
        type("make\nmake install\n")
        rule.onNodeWithText("Paste").performClick()
        stage.settle()
        assertEquals("make\rmake install", sent(Demo.claude))
        assertFalse(stage.shows("Paste 2 lines?"))
    }

    @Test fun `the question goes when the connection does`() {
        open { DemoLink(it, bracketedPaste = false) }
        type("make\nmake install\n")
        rule.runOnUiThread { links.getValue("a1").let { it.status.value = it.status.value.copy(phase = Phase.Reconnecting) } }
        stage.settle()
        assertFalse(stage.shows("Paste 2 lines?"))
        rule.runOnUiThread { links.getValue("a1").let { it.status.value = it.status.value.copy(phase = Phase.Live) } }
        stage.settle()
        assertFalse(stage.shows("Paste 2 lines?"))
        assertEquals("", sent(Demo.claude))
    }

    @Test fun `typing leaves the history`() {
        open()
        type("a")
        assertTrue(stage.screens.first().timesShownNewest > 0)
    }

    @Test fun `terminals are let go a while after leaving them`() {
        open()
        rule.onNodeWithText("Files").performClick()
        stage.settle()
        assertTrue(links.values.none { it.isActive })
        assertTrue("a short look elsewhere keeps them", links.values.none { it.isClosed })
        rule.mainClock.advanceTimeBy(6_000)
        stage.settle()
        assertTrue(links.values.all { it.isClosed })
        rule.onNodeWithText("Terminals").performClick()
        stage.settle()
        assertTrue(rule.onAllNodesWithTag("terminal").fetchSemanticsNodes().isNotEmpty())
        assertTrue(links.getValue("a1").isActive)
    }

    @Test fun `pairing from start to end`() {
        stage.open(DemoLinkable(Demo.connected.copy(pcs = emptyList(), currentPcId = null, connection = Connection.NoPc, terminals = emptyList())))
        rule.onNodeWithText("my-laptop").performClick()
        stage.settle()
        rule.onNodeWithText("047 291", useUnmergedTree = true).assertExists()
        rule.onNodeWithText("Yes, same").performClick()
        stage.settle()
        assertTrue(stage.shows("Connected to my-laptop"))
        rule.onNodeWithText("Continue").performClick()
        stage.settle()
        assertFalse(stage.shows("Connected to my-laptop"))
        assertTrue(stage.shows("Terminals"))
    }
}
