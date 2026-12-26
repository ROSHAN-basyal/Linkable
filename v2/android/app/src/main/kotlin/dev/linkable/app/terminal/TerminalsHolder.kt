package dev.linkable.app.terminal

import android.os.SystemClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import dev.linkable.core.api.Linkable
import dev.linkable.core.api.LinkableState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay

/** The terminal side of the app that must outlive a look at another page. */
@Stable
class TerminalsHolder(linkable: Linkable, screens: TerminalScreens, scope: CoroutineScope) {
    val sessions = TerminalSessions(linkable, screens, scope)

    var shelf by mutableStateOf(TerminalShelf())
        private set

    /** A terminal to bring to the front as soon as it is there: from a notification, or a newcomer. */
    var wanted by mutableStateOf<String?>(null)

    /** Ended terminals the user has put away before the PC stopped listing them. */
    var closed by mutableStateOf(emptySet<String>())

    /** Terminals the user ends from here. They need no last look. */
    private var ending = emptySet<String>()

    var currentId by mutableStateOf<String?>(null)
        private set

    private var usedAt: Long? = null

    val terminals get() = shelf.terminals.filter { it.id !in closed }

    fun update(state: LinkableState, keyboardOpen: Boolean) {
        val inFront = currentId?.takeIf { it !in closed && it !in ending && sessions[it] != null }
        val next = shelf.next(state.currentPcId, state.connection, state.terminals, inFront)
        // Someone with a real keyboard is typing too, although none is on the screen.
        val typing = keyboardOpen || usedAt?.let { SystemClock.uptimeMillis() - it < IN_USE_MS } == true
        next.arrival(shelf, typing)?.let { wanted = it }
        shelf = next
        val ids = next.terminals.mapTo(HashSet()) { it.id }
        closed = closed intersect ids
        ending = ending intersect ids
    }

    /** Something was typed or pressed. */
    fun used() {
        usedAt = SystemClock.uptimeMillis()
    }

    fun settledOn(id: String) {
        currentId = id
        shelf = shelf.showing(id)
    }

    fun willEnd(id: String) {
        ending = ending + id
    }

    fun letGo() {
        sessions.closeAll()
        // Its screen is gone now, so there is nothing left to read.
        shelf = shelf.showing(null)
    }
}

@Composable
fun rememberTerminals(linkable: Linkable, screens: TerminalScreens, visible: Boolean): TerminalsHolder {
    val scope = rememberCoroutineScope()
    val holder = remember(linkable, screens) { TerminalsHolder(linkable, screens, scope) }
    DisposableEffect(holder) { onDispose { holder.sessions.closeAll() } }
    LaunchedEffect(holder, visible) {
        if (!visible) {
            // While attached, the PC counts the phone as looking and holds back its alerts. A short trip keeps the
            // connection; a longer one gives it up.
            holder.sessions.activate(null)
            delay(LINGER_MS)
            holder.letGo()
        }
    }
    return holder
}

private const val LINGER_MS = 5_000L
private const val IN_USE_MS = 10_000L
