package dev.linkable.app.terminal

import android.graphics.Paint
import android.graphics.Typeface
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.min

/** One character cell in pixels, measured exactly the way the terminal library draws it. */
data class CellSize(val width: Float, val height: Float) {
    companion object {
        fun measure(typeface: Typeface, fontPx: Float): CellSize {
            val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                this.typeface = typeface
                textSize = fontPx
            }
            val metrics = paint.fontMetrics
            return CellSize(paint.measureText("M"), ceil(metrics.descent - metrics.ascent).coerceAtLeast(1f))
        }
    }
}

data class GridSize(val columns: Int, val rows: Int)
data class CursorPosition(val row: Int, val column: Int)

/** Rules for how a grid of characters sits in the space a phone has. Pure, so that they can be tested. */
object GridFit {
    fun width(grid: GridSize, cell: CellSize) = pixelsFor(grid.columns, cell.width)
    fun height(grid: GridSize, cell: CellSize) = pixelsFor(grid.rows, cell.height)

    /** Whole pixels that hold [count] cells. The library divides them by the cell again and must get [count] back. */
    private fun pixelsFor(count: Int, cell: Float): Int {
        val pixels = ceil(count * cell).toInt()
        // Rounding can leave the division a hair below the whole number, which would cost a column.
        return if (floor(pixels / cell).toInt() < count) pixels + 1 else pixels
    }

    /** The largest font, up to [maxPx], with which the grid fits the pixel limits. */
    fun fontToFit(grid: GridSize, maxWidth: Int, maxHeight: Int, maxPx: Float, measure: (Float) -> CellSize): Float {
        val cell = measure(maxPx)
        var font = maxPx * min(1f, min(maxWidth / (grid.columns * cell.width), maxHeight / (grid.rows * cell.height)))
        repeat(MAX_STEPS) {
            val fitted = measure(font)
            if (width(grid, fitted) <= maxWidth && height(grid, fitted) <= maxHeight) return font
            font *= .97f
        }
        return font
    }

    /**
     * Keep the cursor visible when the phone is narrower than the grid.
     */
    fun left(viewWidth: Int, grid: GridSize, cell: CellSize, cursorColumn: Int): Float {
        val cursorRight = (cursorColumn.coerceIn(0, grid.columns - 1) + 1) * cell.width
        return min(0f, viewWidth - cursorRight)
    }

    /**
     * Where the top of the grid goes so the cursor stays visible, including when the keyboard slides in.
     */
    fun top(viewHeight: Int, grid: GridSize, cell: CellSize, cursorRow: Int): Float {
        val contentHeight = grid.rows * cell.height
        val spare = viewHeight - contentHeight
        if (spare < 0) {
            val cursorBottom = (cursorRow.coerceIn(0, grid.rows - 1) + 1) * cell.height
            return (viewHeight - cursorBottom).coerceIn(spare, 0f)
        }
        val wholeRows = floor(spare / cell.height)
        // With the cursor at the bottom there is history, and growing will bring some of it back above.
        return if (wholeRows >= 1f && cursorRow >= grid.rows - NEAR_BOTTOM) wholeRows * cell.height else 0f
    }

    private const val MAX_STEPS = 40
    private const val NEAR_BOTTOM = 4
}

/** Zoom and position of a screen on the phone. Position is that of its top left corner. */
data class Viewpoint(val zoom: Float = 1f, val x: Float = 0f, val y: Float = 0f) {
    fun zoomedBy(factor: Float, centreX: Float, centreY: Float, max: Float): Viewpoint {
        val next = (zoom * factor).coerceIn(1f, max)
        val real = next / zoom
        return Viewpoint(next, centreX - (centreX - x) * real, centreY - (centreY - y) * real)
    }

    fun movedBy(dx: Float, dy: Float) = copy(x = x + dx, y = y + dy)

    /** Content smaller than the view is at the top, in the middle; larger content has no gap at its edges. */
    fun within(viewWidth: Float, viewHeight: Float, contentWidth: Float, contentHeight: Float) = copy(
        x = if (contentWidth <= viewWidth) (viewWidth - contentWidth) / 2 else x.coerceIn(viewWidth - contentWidth, 0f),
        y = if (contentHeight <= viewHeight) 0f else y.coerceIn(viewHeight - contentHeight, 0f),
    )

    fun canMove(dx: Float, dy: Float, viewWidth: Float, viewHeight: Float, contentWidth: Float, contentHeight: Float): Boolean {
        val moved = movedBy(dx, dy).within(viewWidth, viewHeight, contentWidth, contentHeight)
        val still = within(viewWidth, viewHeight, contentWidth, contentHeight)
        return (dx != 0f && moved.x != still.x) || (dy != 0f && moved.y != still.y)
    }
}
