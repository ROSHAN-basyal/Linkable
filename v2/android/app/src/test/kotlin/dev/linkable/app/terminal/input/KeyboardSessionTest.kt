package dev.linkable.app.terminal.input

import android.text.InputType
import android.text.Selection
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.test.core.app.ApplicationProvider
import dev.linkable.app.demo.LineEditor
import dev.linkable.core.api.TerminalKind
import kotlin.random.Random
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

/** Plays what real keyboards do and looks at the line a shell would end up with. */
@RunWith(RobolectricTestRunner::class)
class KeyboardSessionTest {
    private class Terminal(override val kind: TerminalKind = TerminalKind.Shell, override val deleteUnit: DeleteUnit = DeleteUnit.WithMarks) :
        TypingTarget {
        override val modes = TerminalModes()
        val editor = LineEditor(deleteUnit)
        val sent = mutableListOf<ByteArray>()
        override var live = true

        override fun send(bytes: ByteArray): Boolean {
            if (!live) return false
            sent += bytes
            editor.feed(bytes)
            return true
        }
    }

    private val view = TerminalInputView(ApplicationProvider.getApplicationContext())
    private var info = EditorInfo()

    private fun open(terminal: Terminal): InputConnection {
        view.setTarget(terminal)
        info = EditorInfo()
        return view.onCreateInputConnection(info)
    }

    private fun InputConnection.key(code: Int) {
        sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
        sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
    }

    @Test fun `letters appear while the word is still being composed`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        for (end in 1..4) keyboard.setComposingText("make".take(end), 1)
        assertEquals("make", terminal.editor.line.toString())
        assertEquals(listOf("m", "a", "k", "e"), terminal.sent.map { it.decodeToString() })
        keyboard.finishComposingText()
        keyboard.key(KeyEvent.KEYCODE_ENTER)
        assertEquals(listOf("make"), terminal.editor.entered)
        assertEquals("", view.content.toString())
    }

    @Test fun `glide typing, then another suggestion, then a space`() {
        val terminal = Terminal(TerminalKind.Ai, DeleteUnit.Grapheme)
        val keyboard = open(terminal)
        keyboard.setComposingText("hello", 1)
        keyboard.beginBatchEdit()
        keyboard.commitText("help ", 1)
        keyboard.endBatchEdit()
        keyboard.setComposingText("me", 1)
        keyboard.commitText("me", 1)
        // Punctuation after an automatic space.
        keyboard.beginBatchEdit()
        keyboard.commitText(" ", 1)
        keyboard.deleteSurroundingText(1, 0)
        keyboard.commitText(". ", 1)
        keyboard.endBatchEdit()
        assertEquals("help me. ", terminal.editor.line.toString())
    }

    @Test fun `a batch is sent as one piece`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("teh", 1)
        terminal.sent.clear()
        keyboard.beginBatchEdit()
        keyboard.setComposingRegion(0, 3)
        keyboard.setComposingText("the", 1)
        keyboard.finishComposingText()
        keyboard.commitText(" ", 1)
        keyboard.endBatchEdit()
        assertEquals("the ", terminal.editor.line.toString())
        assertEquals(1, terminal.sent.size)
        assertArrayEquals("\u007f\u007fhe ".toByteArray(), terminal.sent.single())
    }

    @Test fun `voice typing`() {
        val terminal = Terminal(TerminalKind.Ai, DeleteUnit.Grapheme)
        val keyboard = open(terminal)
        listOf("right", "write a", "write a test", "Write a test for the parser").forEach { keyboard.setComposingText(it, 1) }
        keyboard.commitText("Write a test for the parser", 1)
        assertEquals("Write a test for the parser", terminal.editor.line.toString())
    }

    @Test fun `deleting goes on beyond what was typed here`() {
        val terminal = Terminal()
        terminal.editor.feed("from the history".toByteArray())
        val keyboard = open(terminal)
        keyboard.commitText("!", 1)
        repeat(4) { keyboard.key(KeyEvent.KEYCODE_DEL) }
        keyboard.deleteSurroundingText(2, 0)
        assertEquals("from the hi", terminal.editor.line.toString())
    }

    @Test fun `a word picked up again after a space`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("hello ", 1)
        keyboard.deleteSurroundingText(1, 0)
        keyboard.setComposingRegion(0, 5)
        keyboard.setComposingText("hell", 1)
        keyboard.setComposingText("help", 1)
        assertEquals("help", terminal.editor.line.toString())
    }

    @Test fun `moving the cursor with the space bar and typing there`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("cat file", 1)
        keyboard.setSelection(3, 3)
        keyboard.commitText("s", 1)
        assertEquals("cats file", terminal.editor.line.toString())
        keyboard.key(KeyEvent.KEYCODE_DPAD_LEFT)
        keyboard.key(KeyEvent.KEYCODE_DEL)
        assertEquals("cas file", terminal.editor.line.toString())
        assertEquals("cas file", view.content.toString())
    }

    @Test fun `several lines from the keyboard's clipboard are pasted, not run`() {
        val terminal = Terminal()
        terminal.modes.feed("\u001b[?2004h".toByteArray())
        val keyboard = open(terminal)
        keyboard.commitText("one\ntwo\n", 1)
        assertEquals(emptyList<String>(), terminal.editor.entered)
        assertEquals("one\ntwo", terminal.editor.line.toString())
    }

    @Test fun `Enter in all the ways keyboards send it`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("a", 1)
        keyboard.commitText("\n", 1)
        keyboard.commitText("b", 1)
        keyboard.performEditorAction(EditorInfo.IME_ACTION_DONE)
        keyboard.commitText("c", 1)
        keyboard.key(KeyEvent.KEYCODE_ENTER)
        keyboard.setComposingText("d", 1)
        keyboard.commitText("d\n", 1)
        assertEquals(listOf("a", "b", "c", "d"), terminal.editor.entered)
    }

    @Test fun `one line from the keyboard's clipboard waits for Enter`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        for (text in listOf("sudo reboot\n", "sudo reboot\r\n", "sudo reboot\r")) {
            keyboard.commitText(text, 1)
            assertEquals(emptyList<String>(), terminal.editor.entered)
            assertEquals("sudo reboot", terminal.editor.line.toString())
            repeat(11) { keyboard.key(KeyEvent.KEYCODE_DEL) }
        }
        view.paste("ls\n")
        assertEquals(emptyList<String>(), terminal.editor.entered)
    }

    /** The Paste key, and the clipboard of the keyboard, which arrives as ordinary text. */
    private val waysToPaste = listOf<(InputConnection, String) -> Unit>({ _, text -> view.paste(text) }, { keyboard, text -> keyboard.commitText(text, 1) })
    private val twoLines = "cd /tmp\r\nrm -rf x\n\n"

    @Test fun `several lines wait for an answer when the program would run each of them`() {
        for (paste in waysToPaste) {
            val terminal = Terminal()
            val keyboard = open(terminal)
            val asked = mutableListOf<Int?>()
            view.onHeldPaste = { asked += it?.lines }
            keyboard.commitText("x", 1)

            paste(keyboard, twoLines)
            assertEquals(listOf<Int?>(2), asked)
            assertEquals("nothing is sent before the answer", listOf("x"), terminal.sent.map { it.decodeToString() })
            view.answerPaste(false)
            view.answerPaste(true)
            assertEquals("no means no", 1, terminal.sent.size)
            assertEquals(listOf(2, null), asked)

            paste(keyboard, twoLines)
            view.answerPaste(true)
            assertEquals("cd /tmp\rrm -rf x", terminal.sent.last().decodeToString())
            assertEquals(listOf("xcd /tmp"), terminal.editor.entered)

            paste(keyboard, "one line\n")
            assertEquals("a single line never asks", 4, asked.size)
        }
    }

    @Test fun `several lines are not asked about when the program knows a paste`() {
        for (paste in waysToPaste) {
            val terminal = Terminal()
            val keyboard = open(terminal)
            view.onHeldPaste = { throw AssertionError("asked") }
            terminal.modes.feed("\u001b[?2004h".toByteArray())
            paste(keyboard, twoLines)
            assertEquals("\u001b[200~cd /tmp\rrm -rf x\u001b[201~", terminal.sent.single().decodeToString())
            view.onHeldPaste = {}
        }
    }

    @Test fun `the answer uses what the program understands by then`() {
        val terminal = Terminal()
        open(terminal)
        view.paste(twoLines)
        terminal.modes.feed("\u001b[?2004h".toByteArray())
        view.answerPaste(true)
        assertEquals("\u001b[200~cd /tmp\rrm -rf x\u001b[201~", terminal.sent.single().decodeToString())
    }

    @Test fun `a waiting paste is dropped with its terminal`() {
        val first = Terminal()
        val second = Terminal()
        open(first)
        view.paste(twoLines)
        view.setTarget(second)
        view.answerPaste(true)
        view.paste(twoLines)
        view.dropPaste()
        view.answerPaste(true)
        assertEquals(0, first.sent.size + second.sent.size)
        second.live = false
        view.onHeldPaste = { throw AssertionError("asked for nothing") }
        view.paste(twoLines)
        assertEquals(0, second.sent.size)
    }

    @Test fun `a paste replaces what is selected`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("cat old", 1)
        keyboard.setSelection(4, 7)
        view.paste("new")
        assertEquals("cat new", terminal.editor.line.toString())
    }

    @Test fun `Enter inside a batch comes after the correction before it`() {
        for (enter in listOf<(InputConnection) -> Unit>({ it.key(KeyEvent.KEYCODE_ENTER) }, { it.performEditorAction(EditorInfo.IME_ACTION_DONE) })) {
            val terminal = Terminal()
            val keyboard = open(terminal)
            keyboard.setComposingText("teh", 1)
            keyboard.beginBatchEdit()
            keyboard.commitText("the", 1)
            enter(keyboard)
            keyboard.endBatchEdit()
            assertEquals(listOf("the"), terminal.editor.entered)
            assertEquals("", terminal.editor.line.toString())
        }
    }

    @Test fun `Backspace removes a whole selection`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("rm -rf old", 1)
        keyboard.setSelection(3, 7)
        keyboard.key(KeyEvent.KEYCODE_DEL)
        assertEquals("rm old", terminal.editor.line.toString())
        assertEquals("rm old", view.content.toString())
    }

    @Test fun `deleting in front of a word that is still being written leaves the word alone`() {
        val terminal = Terminal()
        terminal.editor.feed("x".toByteArray())
        val keyboard = open(terminal)
        keyboard.setComposingText("hel", 1)
        keyboard.deleteSurroundingText(1, 0)
        keyboard.deleteSurroundingTextInCodePoints(1, 0)
        assertEquals("xhel", terminal.editor.line.toString())
        assertEquals("hel", view.content.toString())
    }

    @Test fun `an AI tool gets one kind of key at a time`() {
        val terminal = Terminal(TerminalKind.Ai, DeleteUnit.Grapheme)
        val keyboard = open(terminal)
        keyboard.setComposingText("teh", 1)
        terminal.sent.clear()
        keyboard.commitText("the\n", 1)
        assertEquals(listOf("\u007f\u007f", "he", "\r"), terminal.sent.map { it.decodeToString() })
        assertEquals(listOf("the"), terminal.editor.entered)
    }

    @Test fun `Enter on an empty line leaves nothing behind and counts as use`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        view.requestFocus()
        var used = 0
        view.onUsed = { used++ }
        keyboard.commitText("\n", 1)
        assertEquals(listOf(""), terminal.editor.entered)
        assertEquals("", view.content.toString())
        assertTrue(used > 0)
    }

    @Test fun `a line changed by others is forgotten`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("git psuh", 1)
        view.forget()
        terminal.editor.feed(" origin".toByteArray())
        keyboard.commitText("x", 1)
        assertEquals("git psuh originx", terminal.editor.line.toString())
    }

    @Test fun `Ctrl applies to the next letter only`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.commitText("sleep 9", 1)
        view.ctrl = CtrlKey.Once
        keyboard.setComposingText("c", 1)
        assertEquals(listOf("^C"), terminal.editor.keys)
        assertEquals(CtrlKey.Off, view.ctrl)
        val again = view.onCreateInputConnection(EditorInfo())
        again.setComposingText("c", 1)
        assertEquals("c", terminal.editor.line.toString())
    }

    @Test fun `locked Ctrl stays`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        view.ctrl = CtrlKey.Locked
        keyboard.commitText("x", 1)
        keyboard.commitText("e", 1)
        assertEquals(listOf("^X", "^E"), terminal.editor.keys)
        assertEquals(CtrlKey.Locked, view.ctrl)
    }

    @Test fun `Tab forgets the line, because completion changes it`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.setComposingText("cd Doc", 1)
        view.press(Key.Tab)
        terminal.editor.feed("uments/".toByteArray())
        assertEquals("", view.content.toString())
        view.onCreateInputConnection(EditorInfo()).commitText("x", 1)
        assertEquals("cd Documents/x", terminal.editor.line.toString())
    }

    @Test fun `symbols from the key row join the line`() {
        val terminal = Terminal()
        val keyboard = open(terminal)
        keyboard.setComposingText("ls", 1)
        view.type("|")
        keyboard.commitText("wc", 1)
        assertEquals("ls|wc", terminal.editor.line.toString())
        assertEquals("ls|wc", view.content.toString())
    }

    @Test fun `nothing is kept while the terminal cannot take it`() {
        val terminal = Terminal().apply { live = false }
        val keyboard = open(terminal)
        keyboard.commitText("rm", 1)
        assertEquals("", view.content.toString())
        terminal.live = true
        keyboard.commitText("ls", 1)
        assertEquals("ls", terminal.editor.line.toString())
    }

    @Test fun `another terminal starts with an empty line`() {
        val first = Terminal()
        val second = Terminal()
        open(first).commitText("half", 1)
        view.setTarget(second)
        assertEquals("", view.content.toString())
        view.onCreateInputConnection(EditorInfo()).commitText("ls", 1)
        assertEquals("half", first.editor.line.toString())
        assertEquals("ls", second.editor.line.toString())
    }

    @Test fun `a shell gets suggestions but no corrections and teaches the keyboard nothing`() {
        open(Terminal())
        assertEquals(InputType.TYPE_CLASS_TEXT, info.inputType)
        assertTrue(info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0)
        assertEquals(0, info.initialCapsMode)
    }

    @Test fun `an AI tool gets corrections and capitals`() {
        open(Terminal(TerminalKind.Ai))
        val wanted = InputType.TYPE_TEXT_FLAG_AUTO_CORRECT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
        assertEquals(wanted, info.inputType and wanted)
        assertFalse(info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0)
        assertTrue(info.initialCapsMode != 0)
    }

    @Test fun `a real keyboard`() {
        val terminal = Terminal()
        open(terminal)
        fun down(code: Int, meta: Int = 0) = view.onKeyDown(code, KeyEvent(0, 0, KeyEvent.ACTION_DOWN, code, 0, meta))
        assertTrue(down(KeyEvent.KEYCODE_L) && down(KeyEvent.KEYCODE_S))
        assertEquals("ls", terminal.editor.line.toString())
        down(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON)
        down(KeyEvent.KEYCODE_F5)
        down(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals(listOf("^C", "[15~", "[A"), terminal.editor.keys)
        assertFalse("volume keys stay volume keys", down(KeyEvent.KEYCODE_VOLUME_UP))
        assertFalse(down(KeyEvent.KEYCODE_BACK))
    }

    @Test fun `accents on a real keyboard`() {
        val accents = mapOf('~' to 0x02DC, '^' to 0x02C6, '`' to 0x02CB, '\'' to 0x00B4, '¨' to 0x00A8)
        fun line(vararg keys: Any): String {
            val terminal = Terminal()
            open(terminal)
            for (key in keys) when (key) {
                is Key -> view.press(key)
                is String -> view.typed(key[0].code, Modifiers.None)
                else -> view.typed(accents.getValue(key as Char) or KeyCharacterMap.COMBINING_ACCENT, Modifiers.None)
            }
            return (terminal.editor.entered + terminal.editor.line.toString()).joinToString("⏎")
        }
        assertEquals("~/x", line('~', "/", "x"))
        assertEquals("~", line('~', " "))
        assertEquals("~x", line('~', '~', "x"))
        assertEquals("ñ", line('~', "n"))
        assertEquals("é", line('\'', "e"))
        assertEquals("'t", line('\'', "t"))
        assertEquals("`ê", line('`', '^', "e"))
    }

    /** Whatever a keyboard does, its text and the line in the shell must stay the same. */
    @Test fun `random editing never drifts`() {
        val words = listOf("a", "git", "push ", "naïve", "e\u0301", "नमस्ते", "कि", "😀", "👨‍👩‍👧", "👍🏽", "日本語", " ", "x. ")
        for (unit in DeleteUnit.entries) repeat(150) { seed ->
            val random = Random(seed)
            val terminal = Terminal(deleteUnit = unit)
            val keyboard = open(terminal)
            repeat(30) {
                val length = view.content.length
                when (random.nextInt(8)) {
                    0, 1 -> keyboard.setComposingText(words.random(random), 1)
                    2 -> keyboard.commitText(words.random(random), 1)
                    3 -> keyboard.finishComposingText()
                    4 -> if (Selection.getSelectionEnd(view.content) > 0) keyboard.key(KeyEvent.KEYCODE_DEL)
                    5 -> if (length > 0) unit.starts(view.content.toString()).random(random).let { keyboard.setSelection(it, it) }
                    6 -> keyboard.setSelection(length, length)
                    7 -> {
                        val starts = unit.starts(view.content.toString()) + length
                        val from = starts.random(random)
                        val to = starts.random(random)
                        keyboard.setComposingRegion(minOf(from, to), maxOf(from, to))
                    }
                }
                assertEquals("$unit, seed $seed", view.content.toString(), terminal.editor.line.toString())
            }
            assertEquals(emptyList<String>(), terminal.editor.keys)
        }
    }

}
