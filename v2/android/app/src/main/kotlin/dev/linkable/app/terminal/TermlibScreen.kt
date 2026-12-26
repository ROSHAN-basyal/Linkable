package dev.linkable.app.terminal

import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import dev.linkable.app.ui.theme.SlabColors
import org.connectbot.terminal.SelectionController
import org.connectbot.terminal.Terminal
import org.connectbot.terminal.TerminalAccessibilityController
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.TerminalEmulatorFactory

/** ConnectBot's terminal, used as a display only: what it would like to send back is never passed on. */
class TermlibScreen(colors: SlabColors, onCursor: (CursorPosition) -> Unit) : TerminalScreen {
    private val emulator: TerminalEmulator = TerminalEmulatorFactory.create(
        defaultForeground = colors.text,
        defaultBackground = colors.ground,
        // Replies are for the PC to give, so everything here ends except the answer to our own question.
        onKeyboardInput = { reply -> cursorPositionIn(reply)?.let(onCursor) },
        autoDetectUrls = true,
        boldAsBright = false,
    )
    private var applied: SlabColors? = null
    private var reader: TerminalAccessibilityController? = null
    private val onReader: (TerminalAccessibilityController) -> Unit = { reader = it }

    override fun reset(grid: GridSize, bytes: ByteArray) {
        emulator.resize(grid.rows, grid.columns)
        // One write, so that no frame can show the emptied screen.
        emulator.writeInput(CLEAN_SLATE + bytes)
    }

    override fun write(bytes: ByteArray) = emulator.writeInput(bytes)

    override fun askCursorPosition() = emulator.writeInput(CURSOR_QUESTION)

    override fun setColors(colors: SlabColors) {
        if (applied == colors) return
        applied = colors
        emulator.applyColorScheme(
            IntArray(16) { colors.ansi[it].toArgb() },
            colors.text.toArgb(),
            colors.ground.toArgb(),
        )
    }

    /** The library's own scroll control is internal; this one, made for screen readers, also goes to the newest line. */
    override fun showNewest() {
        reader?.returnToInput()
    }

    override fun close() = emulator.close()

    @Composable
    override fun Content(style: TerminalStyle, actions: TerminalActions, modifier: Modifier) {
        // The library gives the emulator as many cells as fit into its area. When only the letters change it works
        // that out once with the new letters and the old area, and what falls outside is lost for good. One that
        // starts anew measures first.
        key(style.fontSize) {
            Terminal(
                terminalEmulator = emulator,
                modifier = modifier,
                typeface = style.typeface,
                initialFontSize = style.fontSize,
                backgroundColor = style.colors.ground,
                foregroundColor = style.colors.text,
                selectionBackgroundColor = SELECTION,
                selectionForegroundColor = Color.White,
                keyboardEnabled = false,
                onTerminalTap = actions.onTap,
                onSelectionControllerAvailable = { actions.onSelection(TermlibSelection(it)) },
                onHyperlinkClick = actions.onLink,
                onPasteRequest = actions.onPaste,
                onAccessibilityControllerAvailable = onReader,
            )
        }
    }

    private class TermlibSelection(private val controller: SelectionController) : Selection {
        override val active get() = controller.isSelectionActive
        override fun copy() { controller.copySelection() }
        override fun clear() = controller.clearSelection()
    }

    companion object {
        /** Ends a sequence cut in half, leaves the alternate screen, resets, and drops the history. */
        private val CLEAN_SLATE = "\u0018\u001b[?1049l\u001bc\u001b[3J".toByteArray()
        private val CURSOR_QUESTION = "\u001b[6n".toByteArray()
        private val CURSOR_ANSWER = Regex("\u001b\\[(\\d{1,5});(\\d{1,5})R")
        private val SELECTION = Color(0xFF1C7D76)

        internal fun cursorPositionIn(reply: ByteArray): CursorPosition? {
            val match = CURSOR_ANSWER.find(reply.decodeToString()) ?: return null
            val (row, column) = match.destructured
            return CursorPosition((row.toInt() - 1).coerceAtLeast(0), (column.toInt() - 1).coerceAtLeast(0))
        }
    }
}
