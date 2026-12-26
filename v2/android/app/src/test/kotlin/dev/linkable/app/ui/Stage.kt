package dev.linkable.app.ui

import android.app.Activity
import android.view.View
import android.view.ViewGroup
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.junit4.AndroidComposeTestRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ApplicationProvider
import dev.linkable.app.demo.DemoLinkable
import dev.linkable.app.terminal.TerminalScreens
import dev.linkable.app.terminal.input.TerminalInputView
import dev.linkable.app.ui.theme.LinkableTheme

/** Puts the whole app on a phone-like window with system bars, and a stand-in for the keyboard when it is open. */
class Stage<A : androidx.activity.ComponentActivity>(private val rule: AndroidComposeTestRule<*, A>) {
    val screens = mutableListOf<TextScreen>()
    lateinit var linkable: DemoLinkable
    private var keyboard by mutableStateOf(0)

    fun open(linkable: DemoLinkable, dark: Boolean = false, fontSp: Float? = null) {
        this.linkable = linkable
        val preferences = Preferences(ApplicationProvider.getApplicationContext())
        fontSp?.let { preferences.fontSp = it }
        rule.setContent {
            LinkableTheme(dark) {
                Box {
                    LinkableApp(linkable, preferences, TerminalScreens { colors, row -> TextScreen(colors, row).also { screens += it } })
                    if (keyboard > 0) Keyboard(keyboard, dark, Modifier.align(Alignment.BottomCenter))
                }
            }
        }
        insets()
        settle()
    }

    fun keyboard(heightDp: Int) {
        rule.runOnUiThread { keyboard = heightDp }
        insets()
        settle()
    }

    /** Terminals work on their own threads and wait a moment before they resize. */
    fun settle() {
        repeat(12) {
            rule.mainClock.advanceTimeBy(100)
            rule.waitForIdle()
            Thread.sleep(8)
        }
    }

    private fun insets() = rule.runOnUiThread {
        val activity: Activity = rule.activity
        val dp = activity.resources.displayMetrics.density
        fun px(value: Int) = (value * dp).toInt()
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, px(28), 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, px(20)))
            .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, px(keyboard)))
            .setVisible(WindowInsetsCompat.Type.ime(), keyboard > 0)
            .build()
        ViewCompat.dispatchApplyWindowInsets(activity.window.decorView, insets)
    }

    fun input(): TerminalInputView {
        fun find(view: View): TerminalInputView? = when (view) {
            is TerminalInputView -> view
            is ViewGroup -> (0 until view.childCount).firstNotNullOfOrNull { find(view.getChildAt(it)) }
            else -> null
        }
        return checkNotNull(find(rule.activity.window.decorView))
    }

    fun shows(text: String) = rule.onAllNodesWithText(text, substring = true).fetchSemanticsNodes().isNotEmpty()
}

@Composable
private fun Keyboard(height: Int, dark: Boolean, modifier: Modifier) {
    val ground = if (dark) Color(0xFF1F2124) else Color(0xFFE8EAED)
    val key = if (dark) Color(0xFF3C4043) else Color.White
    val ink = if (dark) Color.White else Color.Black
    Column(
        modifier.fillMaxWidth().height(height.dp).background(ground).padding(4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(Modifier.fillMaxWidth().height(36.dp), Arrangement.SpaceEvenly, Alignment.CenterVertically) {
            listOf("make", "makes", "making").forEach { Text(it, color = ink, fontSize = 14.sp) }
        }
        listOf("qwertyuiop", "asdfghjkl", "zxcvbnm", "  ⎵  ↵").forEach { letters ->
            Row(Modifier.fillMaxWidth().weight(1f), Arrangement.spacedBy(5.dp)) {
                letters.forEach { letter ->
                    Box(Modifier.weight(1f).fillMaxHeight().background(key, RoundedCornerShape(5.dp)), Alignment.Center) {
                        Text(letter.toString(), color = ink, fontSize = 18.sp)
                    }
                }
            }
        }
    }
}
