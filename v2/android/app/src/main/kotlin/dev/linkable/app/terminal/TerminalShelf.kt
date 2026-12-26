package dev.linkable.app.terminal

import dev.linkable.core.api.Connection
import dev.linkable.core.api.TerminalInfo

/**
 * The terminals that have a tab. While the PC is away the last known ones stay, so the screen the user was
 * reading does not vanish when Wi-Fi drops for a moment.
 *
 * A terminal that ends while it is in front stays as well ([kept]). Its last words are what the user is waiting for,
 * and without it the next terminal would slide under an open keyboard and get the rest of the typing.
 */
data class TerminalShelf(
    val pcId: String? = null,
    val terminals: List<TerminalInfo> = emptyList(),
    val kept: String? = null,
) {
    fun next(pcId: String?, connection: Connection, listed: List<TerminalInfo>, inFront: String? = null): TerminalShelf {
        val samePc = pcId == this.pcId
        if (connection !is Connection.Connected && listed.isEmpty() && samePc) return this
        val ended = if (samePc && listed.none { it.id == inFront }) terminals.firstOrNull { it.id == inFront } else null
        val sorted = (listed + listOfNotNull(ended)).distinctBy { it.id }.sortedWith(compareBy({ it.created }, { it.id }))
        return TerminalShelf(pcId, sorted, ended?.id)
    }

    /** An ended terminal goes once another one is in front. */
    fun showing(inFront: String?): TerminalShelf =
        if (kept == null || kept == inFront) this else copy(terminals = terminals.filter { it.id != kept }, kept = null)

    /** The newcomer to turn to, if any. Never while the user is typing somewhere else. */
    fun arrival(previous: TerminalShelf, typing: Boolean): String? {
        if (typing || previous.terminals.isEmpty() || previous.pcId != pcId) return null
        val known = previous.terminals.mapTo(HashSet()) { it.id }
        return terminals.lastOrNull { it.id !in known }?.id
    }
}

/** Splits the PC's "folder · program" so the folder can stand out. */
fun tabName(info: TerminalInfo): Pair<String, String?> {
    val folder = info.title.substringBefore(SEPARATOR).trim()
    val program = info.title.substringAfter(SEPARATOR, "").trim()
    return when {
        folder.isEmpty() && program.isEmpty() -> info.program.ifBlank { info.id } to null
        folder.isEmpty() -> program to null
        else -> folder to program.ifEmpty { null }
    }
}

private const val SEPARATOR = " · "
