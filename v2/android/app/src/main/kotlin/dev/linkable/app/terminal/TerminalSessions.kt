package dev.linkable.app.terminal

import androidx.compose.runtime.Stable
import androidx.compose.runtime.mutableStateMapOf
import dev.linkable.core.api.Linkable
import dev.linkable.core.api.TerminalInfo
import kotlinx.coroutines.CoroutineScope

/** Keeps the terminal in front and its neighbours attached, so that a swipe shows a live screen at once. */
@Stable
class TerminalSessions(private val linkable: Linkable, private val screens: TerminalScreens, private val scope: CoroutineScope) {
    private val open = mutableStateMapOf<String, TerminalSession>()

    operator fun get(id: String): TerminalSession? = open[id]

    /** Attaches the terminals [around] these ones, and lets go of all others. */
    fun show(terminals: List<TerminalInfo>, around: Set<String>) {
        val ids = terminals.map { it.id }
        val wanted = around.flatMapTo(HashSet()) { attachedAround(ids, ids.indexOf(it)) }
        (open.keys - wanted).forEach { open.remove(it)?.close() }
        terminals.filter { it.id in wanted }.forEach { info ->
            val session = open[info.id]
            if (session != null) session.update(info)
            else open[info.id] = TerminalSession(info, linkable.openTerminal(info.id), screens, scope)
        }
    }

    /** Only the settled, visible page may decide the size of its terminal. */
    fun activate(id: String?) = open.values.forEach { it.setActive(it.id == id) }

    fun closeAll() {
        open.values.forEach { it.close() }
        open.clear()
    }
}

/** The page [current] and one on each side. */
fun attachedAround(ids: List<String>, current: Int): Set<String> =
    if (current < 0) emptySet() else ids.filterIndexed { index, _ -> index in current - 1..current + 1 }.toSet()
