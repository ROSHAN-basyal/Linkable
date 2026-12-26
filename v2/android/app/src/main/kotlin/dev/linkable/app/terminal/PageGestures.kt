package dev.linkable.app.terminal

import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.pager.PagerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.input.pointer.util.addPointerInputChange
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch

/** Who gets a one-finger drag. */
enum class DragOwner { Pages, Pan, Wheel, Terminal }

/**
 * Sideways turns the page, unless a zoomed screen can still move that way. Up and down scrolls the history, which
 * the terminal does itself, or the program when it fills the screen and has no history.
 */
fun dragOwner(dx: Float, dy: Float, canPan: (Float, Float) -> Boolean, programScrolls: Boolean): DragOwner =
    if (abs(dx) > abs(dy) * SIDEWAYS) {
        if (canPan(dx, 0f)) DragOwner.Pan else DragOwner.Pages
    } else {
        when {
            canPan(0f, dy) -> DragOwner.Pan
            programScrolls -> DragOwner.Wheel
            else -> DragOwner.Terminal
        }
    }

/** The page to come to rest on. [position] is the page the view is at now, with its fraction. */
fun pageToSettleOn(start: Int, position: Float, velocityPagesPerSecond: Float, count: Int): Int {
    val target = when {
        velocityPagesPerSecond > FLING -> if (position > start) start + 1 else position.roundToInt()
        velocityPagesPerSecond < -FLING -> if (position < start) start - 1 else position.roundToInt()
        else -> position.roundToInt()
    }
    return target.coerceIn(0, (count - 1).coerceAtLeast(0))
}

private const val SIDEWAYS = 1.3f
private const val FLING = .8f

class PageGestures(
    val selecting: () -> Boolean,
    val canPan: (Float, Float) -> Boolean,
    val onPan: (Offset) -> Unit,
    val programScrolls: () -> Boolean,
    val onWheel: (Float, Offset) -> Unit,
    val onZoom: (Float, Offset, Offset) -> Unit,
    val onZoomEnd: () -> Unit,
)

/**
 * Decides who gets a touch before the terminal sees it. The terminal takes every movement it is shown, so a normal
 * pager around it would never turn a page.
 */
@Composable
fun Modifier.pageGestures(turner: PageTurner, gestures: PageGestures): Modifier {
    val current by rememberUpdatedState(gestures)
    return pointerInput(turner) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            val velocity = VelocityTracker()
            var owner: DragOwner? = null
            var zooming = false
            var moved = Offset.Zero
            var turn: PageTurn? = null
            var last = down.position
            try {
                while (true) {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val fingers = event.changes.count { it.pressed }
                    if (!zooming && fingers >= 2 && owner != DragOwner.Pages && !current.selecting()) zooming = true
                    if (zooming) {
                        if (fingers >= 2) {
                            current.onZoom(event.calculateZoom(), event.calculateCentroid(), event.calculatePan())
                        }
                        event.consumeAll()
                    } else {
                        val change = event.changes.firstOrNull { it.id == down.id } ?: event.changes.first()
                        val delta = change.positionChange()
                        moved += delta
                        last = change.position
                        velocity.addPointerInputChange(change)
                        if (owner == null) {
                            val pastSlop = moved.getDistance() > viewConfiguration.touchSlop
                            val held = change.uptimeMillis - down.uptimeMillis >= viewConfiguration.longPressTimeoutMillis
                            owner = when {
                                // A long press or a selection handle belongs to the terminal until it is let go.
                                current.selecting() || (held && !pastSlop) -> DragOwner.Terminal
                                pastSlop -> dragOwner(moved.x, moved.y, current.canPan, current.programScrolls())
                                else -> null
                            }
                            if (owner == DragOwner.Pages) turn = PageTurn(turner)
                        }
                        when (owner) {
                            DragOwner.Pages -> turn?.drag(delta.x)
                            DragOwner.Pan -> current.onPan(delta)
                            DragOwner.Wheel -> current.onWheel(delta.y, last)
                            DragOwner.Terminal, null -> Unit
                        }
                        if (owner != null && owner != DragOwner.Terminal) event.consumeAll()
                    }
                    if (fingers == 0) break
                }
                turn?.release(velocity.calculateVelocity().x)
            } finally {
                turn?.release(0f)
                if (zooming) current.onZoomEnd()
            }
        }
    }
}

private fun PointerEvent.consumeAll() = changes.forEach { it.consume() }

/**
 * What turning pages needs. The [scope] has to outlive a single page: one that disappears under the finger must not
 * leave the pager standing between two others.
 */
class PageTurner(val pager: PagerState, val scope: CoroutineScope, val settleOn: suspend (Int) -> Unit)

/** One drag of the pager, from the first movement until it rests on a page. */
private class PageTurn(turner: PageTurner) {
    private val pager = turner.pager
    private val drags = Channel<Float>(Channel.UNLIMITED)
    private val start = pager.currentPage
    private var speed = 0f
    private var released = false

    init {
        turner.scope.launch {
            pager.scroll(MutatePriority.UserInput) { for (drag in drags) scrollBy(-drag) }
            val width = pager.layoutInfo.pageSize.coerceAtLeast(1)
            val position = pager.currentPage + pager.currentPageOffsetFraction
            turner.settleOn(pageToSettleOn(start, position, -speed / width, pager.pageCount))
        }
    }

    fun drag(dx: Float) {
        drags.trySend(dx)
    }

    fun release(velocity: Float) {
        if (released) return
        released = true
        speed = velocity
        drags.close()
    }
}
