package dev.linkable.app.terminal

import android.graphics.Typeface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.TextUnit
import dev.linkable.app.ui.theme.SlabColors

/**
 * The emulator and its picture. Behind an interface because the real one is native code that only runs on Android,
 * while everything around it is tested on the PC.
 */
interface TerminalScreen {
    /** Starts from nothing at a new size and shows [bytes], without a blank moment in between. Any thread. */
    fun reset(grid: GridSize, bytes: ByteArray)
    fun write(bytes: ByteArray)

    /** Finds the cursor; the answer arrives through the callback the screen was created with. */
    fun askCursorPosition()
    fun setColors(colors: SlabColors)

    /** Leaves the history. Main thread. */
    fun showNewest()
    fun close()

    @Composable
    fun Content(style: TerminalStyle, actions: TerminalActions, modifier: Modifier)
}

data class TerminalStyle(val typeface: Typeface, val fontSize: TextUnit, val colors: SlabColors)

class TerminalActions(
    val onTap: () -> Unit,
    val onLink: (String) -> Unit,
    val onPaste: () -> Unit,
    val onSelection: (Selection) -> Unit,
)

/** Text selection on the screen, started with a long press. */
interface Selection {
    val active: Boolean
    fun copy()
    fun clear()
}

fun interface TerminalScreens {
    fun create(colors: SlabColors, onCursor: (CursorPosition) -> Unit): TerminalScreen
}
