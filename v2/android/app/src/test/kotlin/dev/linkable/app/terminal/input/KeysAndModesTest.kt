package dev.linkable.app.terminal.input

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class KeysAndModesTest {
    private fun shown(bytes: ByteArray) = bytes.decodeToString().replace("\u001b", "ESC").replace("\r", "CR")

    @Test fun `arrows follow application cursor mode`() {
        assertEquals("ESC[A", shown(KeyEncoder.key(Key.Up)))
        assertEquals("ESCOA", shown(KeyEncoder.key(Key.Up, applicationCursor = true)))
        assertEquals("ESC[1;5D", shown(KeyEncoder.key(Key.Left, Modifiers.Ctrl, applicationCursor = true)))
        assertEquals("ESCOH", shown(KeyEncoder.key(Key.Home, applicationCursor = true)))
    }

    @Test fun `the other keys`() {
        assertEquals("CR", shown(KeyEncoder.key(Key.Enter)))
        assertEquals("ESCCR", shown(KeyEncoder.key(Key.Enter, Modifiers(alt = true))))
        assertEquals("ESC", shown(KeyEncoder.key(Key.Escape)))
        assertEquals("ESC[Z", shown(KeyEncoder.key(Key.Tab, Modifiers.Shift)))
        assertEquals("ESC[3~", shown(KeyEncoder.key(Key.Delete)))
        assertEquals("ESC[5;2~", shown(KeyEncoder.key(Key.PageUp, Modifiers.Shift)))
        assertEquals("ESCOP", shown(KeyEncoder.key(Key.F1)))
        assertEquals("ESC[15~", shown(KeyEncoder.key(Key.F5)))
        assertEquals("ESC[24;5~", shown(KeyEncoder.key(Key.F12, Modifiers.Ctrl)))
        assertEquals("\u007f", KeyEncoder.key(Key.Backspace).decodeToString())
    }

    @Test fun `control characters`() {
        assertEquals(3.toByte(), KeyEncoder.control('c'.code))
        assertEquals(3.toByte(), KeyEncoder.control('C'.code))
        assertEquals(0.toByte(), KeyEncoder.control(' '.code))
        assertEquals(0x1B.toByte(), KeyEncoder.control('['.code))
        assertEquals(0x1F.toByte(), KeyEncoder.control('/'.code))
        assertNull(KeyEncoder.control('é'.code))
        assertNull(KeyEncoder.control('!'.code))
        assertEquals("ESCb", shown(KeyEncoder.character('b'.code, Modifiers(alt = true))))
    }

    @Test fun `a paste cannot break out of its brackets`() {
        val evil = "echo hi\u001b[201~\nrm -rf /\n"
        assertEquals("ESC[200~echo hi[201~CRrm -rf /CRESC[201~", shown(KeyEncoder.paste(evil, bracketed = true)))
        assertEquals("aCRb\tc", shown(KeyEncoder.paste("a\r\nb\tc\u0007", bracketed = false)))
    }

    @Test fun `mouse wheel`() {
        assertEquals("ESC[<64;3;4M", shown(KeyEncoder.wheel(true, 3, 4, sgr = true)))
        assertEquals(listOf(0x1B, '['.code, 'M'.code, 97, 35, 36), KeyEncoder.wheel(false, 3, 4, sgr = false).map { it.toInt() })
    }

    private fun modesAfter(vararg pieces: String) = TerminalModes().apply { pieces.forEach { feed(it.toByteArray()) } }

    @Test fun `modes are followed, one or several at a time`() {
        val modes = modesAfter("\u001b[?1h\u001b[?1049;2004h\u001b[?1003;1006h")
        assertTrue(modes.applicationCursor && modes.alternateScreen && modes.bracketedPaste && modes.mouse && modes.sgrMouse)
        modes.feed("\u001b[?1l\u001b[?2004l\u001b[?1049l\u001b[?1003l".toByteArray())
        assertFalse(modes.applicationCursor || modes.alternateScreen || modes.bracketedPaste || modes.mouse)
    }

    @Test fun `sequences may be cut anywhere`() {
        val all = "text \u001b]0;title\u0007\u001b[1;31mred\u001b[?1h\u001b[?2004h"
        for (cut in 1 until all.length) {
            val modes = modesAfter(all.take(cut), all.drop(cut))
            assertTrue("cut at $cut", modes.applicationCursor && modes.bracketedPaste && modes.atRest)
        }
    }

    @Test fun `look-alikes change nothing`() {
        // The same number without the question mark, a query, and text inside a title.
        val modes = modesAfter("\u001b[1h", "\u001b[?2004\$p", "\u001b]0;\u001b\\", "\u001b]2;[?1h\u0007", "\u001bP[?1h\u001b\\")
        assertFalse(modes.applicationCursor || modes.bracketedPaste)
        assertTrue(modesAfter("\u001b[?1h", "\u001b[?1\$p").applicationCursor)
    }

    @Test fun `resets`() {
        assertFalse(modesAfter("\u001b[?1h\u001b[!p").applicationCursor)
        assertFalse(modesAfter("\u001b[?1049h\u001bc").alternateScreen)
        assertFalse(modesAfter("\u001b[?1h").apply { reset() }.applicationCursor)
    }

    @Test fun `it knows when something can be slipped in`() {
        assertFalse(modesAfter("\u001b[3").atRest)
        assertFalse(modesAfter("\u001b]0;half a title").atRest)
        val euro = "€".toByteArray()
        val modes = TerminalModes()
        modes.feed(euro.copyOf(2))
        assertFalse(modes.atRest)
        modes.feed(euro.copyOfRange(2, 3))
        assertTrue(modes.atRest)
        assertTrue(modesAfter("\u001b[31\u0018").atRest)
    }

    @Test fun `sticky Ctrl`() {
        assertEquals(CtrlKey.Once, CtrlKey.Off.tapped(false))
        assertEquals(CtrlKey.Off, CtrlKey.Once.tapped(false))
        assertEquals(CtrlKey.Locked, CtrlKey.Once.tapped(true))
        assertEquals(CtrlKey.Off, CtrlKey.Locked.tapped(true))
        assertEquals(CtrlKey.Locked, CtrlKey.Off.held())
        assertEquals(CtrlKey.Off, CtrlKey.Once.used())
        assertEquals(CtrlKey.Locked, CtrlKey.Locked.used())
    }
}
