package dev.linkable.app.ui

import android.content.Intent
import android.net.Uri
import dev.linkable.app.MainActivity
import dev.linkable.app.demo.Demo
import dev.linkable.app.terminal.webAddress
import dev.linkable.app.ui.notifications.matching
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class TextRulesTest {
    private fun size(bytes: Long, locale: Locale = Locale.US) = Formats.size(bytes, locale)

    @Test fun `sizes`() {
        assertEquals("0 B", size(0))
        assertEquals("999 B", size(999))
        assertEquals("1 kB", size(1_000))
        assertEquals("820 kB", size(820_000))
        assertEquals("1.0 MB", size(999_950))
        assertEquals("3.1 MB", size(3_100_000))
        assertEquals("12 MB", size(12_400_000))
        assertEquals("9,8 GB", size(9_800_000_000, Locale.GERMANY))
        assertEquals("a wrong number is not a crash", "0 B", size(-5))
    }

    @Test fun `progress`() {
        val join = { a: String, b: String -> "$a of $b" }
        assertEquals("12 of 48 MB", Formats.progress(12_400_000, 48_200_000, Locale.US, join))
        assertEquals("0 of 3.1 MB", Formats.progress(0, 3_100_000, Locale.US, join))
        assertEquals("never more than all", "48 of 48 MB", Formats.progress(99_000_000, 48_200_000, Locale.US, join))
        assertEquals(.5f, Formats.percent(5, 10))
        assertNull(Formats.percent(5, null))
        assertNull(Formats.percent(0, 0))
    }

    @Test fun `time left`() {
        assertEquals(4L, Formats.secondsLeft(12_400_000, 48_200_000, 11_300_000))
        assertNull(Formats.secondsLeft(1, 100, 0))
        assertNull(Formats.secondsLeft(1, null, 10))
        assertEquals(0L, Formats.secondsLeft(100, 100, 10))
    }

    @Test fun `searching apps`() {
        assertEquals(listOf("WhatsApp", "Maps"), matching(Demo.apps, "ap").map { it.label })
        assertEquals(listOf("Gmail"), matching(Demo.apps, " gm ").map { it.label })
        assertEquals(Demo.apps, matching(Demo.apps, " "))
    }

    @Test fun `only web links open`() {
        assertNotNull(webAddress("https://example.com/a?b=c"))
        assertNotNull(webAddress(" HTTP://example.com "))
        for (bad in listOf("intent://x#Intent;end", "file:///etc/hosts", "tel:112", "javascript:alert(1)", "https://", "example.com", "")) {
            assertNull(bad, webAddress(bad))
        }
    }

    @Test fun `the terminal a notification points at`() {
        fun intent(action: String, address: String?) = Intent(action, address?.let(Uri::parse))
        assertEquals("9f1c", MainActivity.terminalIn(intent(MainActivity.OPEN_TERMINAL, "linkable-terminal://view/pc/9f1c")))
        assertNull(MainActivity.terminalIn(intent(Intent.ACTION_MAIN, "linkable-terminal://view/pc/9f1c")))
        assertNull(MainActivity.terminalIn(intent(MainActivity.OPEN_TERMINAL, null)))
        assertNull(MainActivity.terminalIn(intent(MainActivity.OPEN_TERMINAL, "linkable-terminal://view/" + "x".repeat(200))))
        assertNull(MainActivity.terminalIn(null))
    }
}
