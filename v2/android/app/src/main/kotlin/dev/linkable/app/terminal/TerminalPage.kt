package dev.linkable.app.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.res.ResourcesCompat
import dev.linkable.app.R
import dev.linkable.app.terminal.input.Key
import dev.linkable.app.terminal.input.KeyEncoder
import dev.linkable.app.ui.theme.slabFor
import kotlin.math.abs
import kotlin.math.roundToInt

class PageActions(
    val onTap: () -> Unit,
    val onLink: (String) -> Unit,
    val onPaste: () -> Unit,
    /** Arrow keys went to the program without the keyboard knowing. */
    val onArrows: () -> Unit,
)

/** One terminal, placed in whatever space the phone gives it. */
@Composable
fun TerminalPage(
    session: TerminalSession,
    turner: PageTurner,
    fontSp: Float,
    dimmed: Boolean,
    actions: PageActions,
    modifier: Modifier = Modifier,
    overlay: @Composable BoxScope.() -> Unit = {},
) {
    val density = LocalDensity.current
    val context = LocalContext.current
    val typeface = remember(context) {
        ResourcesCompat.getFont(context, R.font.adwaita_mono) ?: android.graphics.Typeface.MONOSPACE
    }
    val colors = slabFor(session.info.dark)

    var view by remember { mutableStateOf(IntSize.Zero) }
    val fitted = session.fitToPhone
    var viewport by remember(session, fitted, fontSp) { mutableStateOf<Viewpoint?>(null) }
    var renderedZoom by remember(session, fitted, fontSp) { mutableFloatStateOf(1f) }
    LaunchedEffect(session, session.cursorFocus) { viewport = null }

    val shown = session.grid
    val textPx = with(density) { fontSp.sp.toPx() }
    val baseFont = if (fitted && shown != null && view.width > 0) {
        remember(shown.columns, view.width, typeface, textPx) {
            GridFit.fontToFit(shown, view.width, Int.MAX_VALUE, textPx) { CellSize.measure(typeface, it) }
        }
    } else {
        textPx
    }
    val renderFont = baseFont * renderedZoom
    val fontPx = remember(shown, typeface, renderFont) {
        if (shown == null) renderFont else GridFit.fontToFit(shown, MAX_LAYOUT_PX, MAX_LAYOUT_PX, renderFont) {
            CellSize.measure(typeface, it)
        }
    }
    val cell = remember(typeface, fontPx) { CellSize.measure(typeface, fontPx) }
    val contentWidth = shown?.let { GridFit.width(it, cell) } ?: 0
    val contentHeight = shown?.let { GridFit.height(it, cell) } ?: 0
    // Between two sharp renderings the picture is simply stretched.
    val zoom = viewport?.zoom ?: renderedZoom
    val stretch = baseFont * zoom / fontPx
    val width = view.width.toFloat()
    val height = view.height.toFloat()

    val edge = with(density) { PageEdge.toPx() }
    val wheel = remember(session, cell) { WheelTurner(session, cell) }

    fun position(): Viewpoint {
        if (shown == null) return Viewpoint()
        viewport?.let { return it.within(width, height, contentWidth * stretch, contentHeight * stretch) }
        val displayedCell = CellSize(cell.width * stretch, cell.height * stretch)
        return Viewpoint(
            zoom = zoom,
            x = GridFit.left(view.width, shown, displayedCell, session.cursor.column),
            y = GridFit.top(view.height, shown, displayedCell, session.cursor.row),
        )
    }

    fun corner(): Offset = position().let { Offset(it.x, it.y) }

    val gestures = PageGestures(
        selecting = { session.selection?.active == true },
        canPan = { dx, dy ->
            // A sideways swipe still turns the page at the base zoom.
            (dx == 0f || zoom > 1f) && position().canMove(
                dx, dy, width, height, contentWidth * stretch, contentHeight * stretch,
            )
        },
        onPan = {
            viewport = position().movedBy(it.x, it.y).within(
                width, height, contentWidth * stretch, contentHeight * stretch,
            )
        },
        programScrolls = { session.modes.alternateScreen || session.modes.mouse },
        onWheel = { dy, at -> wheel.moved(dy / stretch, (at - Offset(edge, 0f) - corner()) / stretch, actions.onArrows) },
        onZoom = { factor, centre, pan ->
            val next = position().zoomedBy(factor, centre.x - edge, centre.y, MAX_ZOOM).movedBy(pan.x, pan.y)
            val nextStretch = baseFont * next.zoom / fontPx
            viewport = next.within(width, height, contentWidth * nextStretch, contentHeight * nextStretch)
        },
        onZoomEnd = {
            renderedZoom = viewport?.zoom ?: renderedZoom
        },
    )

    // The terminal takes the taps on its own screen. A tap next to a small one means the same.
    val tapBeside by rememberUpdatedState { at: Offset ->
        val screen = Rect(corner(), Size(contentWidth * stretch, contentHeight * stretch))
        if (!screen.contains(at)) actions.onTap()
    }

    Box(
        modifier
            .fillMaxSize()
            .background(colors.ground)
            .clipToBounds()
            .pageGestures(turner, gestures)
            // Text that touches the edge of the glass is hard to read, above all on rounded screens.
            .padding(horizontal = PageEdge)
            .onSizeChanged { view = it }
            .pointerInput(Unit) { detectTapGestures { tapBeside(it) } },
    ) {
        if (shown != null && view != IntSize.Zero) {
            val style = TerminalStyle(typeface, with(density) { fontPx.toSp() }, colors)
            val termActions = TerminalActions(actions.onTap, actions.onLink, actions.onPaste) { session.selection = it }
            session.screen.Content(
                style,
                termActions,
                Modifier
                    .layout { measurable, constraints ->
                        val placeable = measurable.measure(Constraints.fixed(contentWidth, contentHeight))
                        layout(constraints.maxWidth, constraints.maxHeight) {
                            val at = corner()
                            placeable.placeWithLayer(at.x.roundToInt(), at.y.roundToInt()) {
                                scaleX = stretch
                                scaleY = stretch
                                transformOrigin = TransformOrigin(0f, 0f)
                                alpha = if (dimmed) DIMMED else 1f
                            }
                        }
                    },
            )
        }
        overlay()
    }
}

/** Turns a drag into what a mouse wheel, or the arrow keys, would send to a program that fills the screen. */
private class WheelTurner(private val session: TerminalSession, private val cell: CellSize) {
    private var rest = 0f

    /** [at] is counted from the corner of the screen of the program. */
    fun moved(dy: Float, at: Offset, onArrows: () -> Unit) {
        rest += dy
        val rowsPerStep = if (session.modes.mouse) WHEEL_ROWS else 1
        val step = cell.height * rowsPerStep
        val steps = (rest / step).toInt()
        if (steps == 0) return
        rest -= steps * step
        val up = steps > 0
        val one = if (session.modes.mouse) {
            val grid = session.grid ?: return
            val column = (at.x / cell.width).toInt().coerceIn(0, grid.columns - 1) + 1
            val row = (at.y / cell.height).toInt().coerceIn(0, grid.rows - 1) + 1
            KeyEncoder.wheel(up, column, row, session.modes.sgrMouse)
        } else {
            KeyEncoder.key(
                if (up) Key.Up else Key.Down,
                applicationCursor = session.modes.applicationCursor,
            )
        }
        val count = abs(steps).coerceAtMost(MAX_STEPS)
        session.send(ByteArray(one.size * count) { one[it % one.size] })
        if (!session.modes.mouse) onArrows()
    }

    private companion object {
        const val WHEEL_ROWS = 3
        const val MAX_STEPS = 10
    }
}

const val MIN_FONT_SP = 7f
const val MAX_FONT_SP = 28f
const val DEFAULT_FONT_SP = 12f

/** Half steps: fine enough to choose freely, coarse enough to land on the same size again. */
fun snapFont(sp: Float): Float = ((sp * 2).roundToInt() / 2f).coerceIn(MIN_FONT_SP, MAX_FONT_SP)

private val PageEdge = 4.dp
private const val MAX_ZOOM = 6f
private const val DIMMED = .45f
// Compose packs constraints into a fixed number of bits. Scale larger grids after measuring the emulator.
private const val MAX_LAYOUT_PX = 8190
