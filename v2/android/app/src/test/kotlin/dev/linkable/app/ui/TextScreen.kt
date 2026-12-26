package dev.linkable.app.ui

import android.graphics.Paint
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import dev.linkable.app.terminal.CellSize
import dev.linkable.app.terminal.CursorPosition
import dev.linkable.app.terminal.GridSize
import dev.linkable.app.terminal.Selection
import dev.linkable.app.terminal.TerminalActions
import dev.linkable.app.terminal.TerminalScreen
import dev.linkable.app.terminal.TerminalStyle
import dev.linkable.app.ui.theme.SlabColors
import kotlin.math.ceil

/**
 * Draws terminal text without the real emulator, whose native code does not run on the PC. It understands just
 * enough (colours, new lines, clearing a line) for the pictures and for checking what arrives.
 */
class TextScreen(private var colors: SlabColors, private val onCursor: (CursorPosition) -> Unit) : TerminalScreen {
    private data class Cell(val text: String, val ink: Color?, val ground: Color?, val bold: Boolean, val dim: Boolean)
    private data class Picture(val rows: List<Map<Int, Cell>>, val row: Int, val column: Int)

    private val rows = mutableListOf<MutableMap<Int, Cell>>(mutableMapOf())
    private var row = 0
    private var column = 0
    private var ink: Color? = null
    private var ground: Color? = null
    private var bold = false
    private var dim = false
    private var swapped = false
    private var picture by mutableStateOf(Picture(emptyList(), 0, 0))
    var grid: GridSize? = null
    var closed = false
    var timesShownNewest = 0

    override fun reset(grid: GridSize, bytes: ByteArray) {
        this.grid = grid
        rows.clear()
        rows += mutableMapOf<Int, Cell>()
        row = 0
        column = 0
        write(bytes)
    }

    override fun showNewest() {
        timesShownNewest++
    }

    override fun write(bytes: ByteArray) {
        check(!closed)
        val text = bytes.decodeToString()
        var index = 0
        while (index < text.length) {
            val sequence = SEQUENCE.matchAt(text, index)
            if (sequence != null) {
                index = sequence.range.last + 1
                control(sequence.groupValues[1], sequence.groupValues[2])
                continue
            }
            val codePoint = text.codePointAt(index)
            index += Character.charCount(codePoint)
            when (codePoint) {
                '\r'.code -> column = 0
                '\n'.code -> newLine()
                else -> {
                    if (column >= (grid?.columns ?: Int.MAX_VALUE)) {
                        column = 0
                        newLine()
                    }
                    val front = if (swapped) ground ?: colors.ground else ink
                    val back = if (swapped) ink ?: colors.text else ground
                    rows[row][column++] = Cell(String(Character.toChars(codePoint)), front, back, bold, dim)
                }
            }
        }
        picture = Picture(rows.map { it.toMap() }, row, column)
    }

    private fun newLine() {
        row++
        while (rows.size <= row) rows += mutableMapOf<Int, Cell>()
        grid?.let { if (row >= it.rows) { rows.removeAt(0); row-- } }
    }

    private fun control(parameters: String, final: String) {
        val numbers = parameters.split(';').map { it.toIntOrNull() ?: 0 }
        when (final) {
            "K" -> rows[row].keys.removeAll { it >= column }
            "D" -> column = (column - numbers[0].coerceAtLeast(1)).coerceAtLeast(0)
            "m" -> {
                var index = 0
                while (index < numbers.size) {
                    when (val number = numbers[index]) {
                        0 -> { ink = null; ground = null; bold = false; dim = false; swapped = false }
                        1 -> bold = true
                        2 -> dim = true
                        7 -> swapped = true
                        in 30..37 -> ink = colors.ansi[number - 30]
                        38, 48 -> {
                            val colour = Color(numbers[index + 2], numbers[index + 3], numbers[index + 4])
                            if (number == 38) ink = colour else ground = colour
                            index += 4
                        }
                    }
                    index++
                }
            }
        }
    }

    override fun askCursorPosition() = onCursor(CursorPosition(row, column))
    override fun setColors(colors: SlabColors) { this.colors = colors }
    override fun close() { closed = true }

    @Composable
    override fun Content(style: TerminalStyle, actions: TerminalActions, modifier: Modifier) {
        val size = with(LocalDensity.current) { style.fontSize.toPx() }
        val cell = CellSize.measure(style.typeface, size)
        actions.onSelection(NoSelection)
        Canvas(modifier.testTag("terminal").pointerInput(Unit) { detectTapGestures { actions.onTap() } }) {
            val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { typeface = style.typeface; textSize = size }
            val baseline = ceil(-paint.fontMetrics.ascent)
            drawIntoCanvas { canvas ->
                fun block(row: Int, column: Int, colour: Color) {
                    paint.color = colour.toArgb()
                    canvas.nativeCanvas.drawRect(
                        column * cell.width, row * cell.height, (column + 1) * cell.width, (row + 1) * cell.height, paint,
                    )
                }
                picture.rows.forEachIndexed { row, cells ->
                    cells.forEach { (column, value) -> value.ground?.let { block(row, column, it) } }
                    cells.forEach { (column, value) ->
                        paint.isFakeBoldText = value.bold
                        paint.color = (value.ink ?: style.colors.text).copy(alpha = if (value.dim) .6f else 1f).toArgb()
                        canvas.nativeCanvas.drawText(value.text, column * cell.width, row * cell.height + baseline, paint)
                    }
                }
                block(picture.row, picture.column, style.colors.text)
            }
        }
    }

    private object NoSelection : Selection {
        override val active = false
        override fun copy() = Unit
        override fun clear() = Unit
    }

    private companion object {
        val SEQUENCE = Regex("\u001b\\[([0-9;?]*)([A-Za-z])")
    }
}
