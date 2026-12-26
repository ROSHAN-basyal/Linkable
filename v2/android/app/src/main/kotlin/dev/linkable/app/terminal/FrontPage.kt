package dev.linkable.app.terminal

import androidx.compose.foundation.pager.PagerState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import dev.linkable.core.api.TerminalInfo
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.filterNotNull

/**
 * Which terminal is in front. The pager only counts pages, and for a moment after a terminal came or went its number
 * means a different one. Keys typed in that moment would go to the wrong program, so this goes by name instead.
 */
@Stable
class FrontPage(private val pager: PagerState, private val holder: TerminalsHolder) {
    private class Trip(val id: String)

    private var trip by mutableStateOf<Trip?>(null)

    /** Where the pages are moving by themselves right now. */
    val heading: String? get() = trip?.id

    private val placed by derivedStateOf {
        pager.layoutInfo.visiblePagesInfo.firstOrNull { it.index == pager.currentPage }?.key as? String
    }

    /** The page that fills most of the view. */
    fun inView(): TerminalInfo? {
        val terminals = holder.terminals
        return terminals.firstOrNull { it.id == placed } ?: terminals.getOrNull(pager.currentPage.coerceIn(terminals.indices))
    }

    /** The pages at rest, one after the other. */
    val settled: Flow<String> = snapshotFlow { placed.takeIf { !pager.isScrollInProgress } }.filterNotNull()

    suspend fun turnTo(page: Int) {
        holder.terminals.getOrNull(page)?.let { turnTo(it.id) }
    }

    suspend fun turnTo(id: String) {
        val trip = Trip(id)
        fun page() = holder.terminals.indexOfFirst { it.id == id }
        if (page() < 0) return
        this.trip = trip
        try {
            pager.animateScrollToPage(page())
            // The list may have changed on the way.
            page().takeIf { it >= 0 && it != pager.currentPage }?.let { pager.scrollToPage(it) }
        } finally {
            if (this.trip === trip) this.trip = null
        }
    }
}
