package dev.linkable.app.terminal.input

/** One step that makes the line in the terminal equal to the line the keyboard believes in. */
sealed interface LineEdit {
    data class Backspace(val count: Int) : LineEdit
    data class Type(val text: String) : LineEdit
    data class Left(val count: Int) : LineEdit
    data class Right(val count: Int) : LineEdit
}

/**
 * Remembers what was typed since the line was last known to be empty, and works out what to send when the
 * keyboard changes it: a glided word that replaces a guess, an autocorrection, a growing voice transcript.
 *
 * It only ever knows about its own text. What a program has on the line besides that is left alone.
 */
class LineSync {
    var text: String = ""
        private set
    var cursor: Int = 0
        private set

    fun reset() {
        text = ""
        cursor = 0
    }

    fun update(newText: String, newCursor: Int, unit: DeleteUnit): List<LineEdit> {
        val target = newCursor.coerceIn(0, newText.length)
        val oldAfter = text.substring(cursor)
        val newAfter = newText.substring(target)
        val edits = when {
            newText == text -> move(text, cursor, target, unit)
            oldAfter == newAfter -> replace(text.substring(0, cursor), newText.substring(0, target), unit)
            // Something behind the cursor changed too: go to the end, fix it from there, come back.
            else -> buildList {
                right(unit.count(oldAfter))
                addAll(replace(text, newText, unit))
                left(unit.count(newAfter))
            }
        }
        text = newText
        cursor = target
        return edits
    }

    private fun move(text: String, from: Int, to: Int, unit: DeleteUnit): List<LineEdit> = buildList {
        if (to < from) left(unit.count(text.substring(to, from)))
        if (to > from) right(unit.count(text.substring(from, to)))
    }

    private fun replace(old: String, new: String, unit: DeleteUnit): List<LineEdit> = buildList {
        val common = commonPrefix(old, new)
        // Deleting works in whole units, so the cut moves back to where one starts. Adding does not need that.
        val starts = if (common == old.length) emptyList() else unit.starts(old)
        val keep = if (starts.isEmpty()) common else starts.last { it <= common }
        val deletions = starts.count { it >= keep }
        if (deletions > 0) add(LineEdit.Backspace(deletions))
        if (keep < new.length) add(LineEdit.Type(new.substring(keep)))
    }

    private fun MutableList<LineEdit>.left(count: Int) { if (count > 0) add(LineEdit.Left(count)) }
    private fun MutableList<LineEdit>.right(count: Int) { if (count > 0) add(LineEdit.Right(count)) }

    private fun commonPrefix(a: String, b: String): Int {
        val limit = minOf(a.length, b.length)
        var index = 0
        while (index < limit && a[index] == b[index]) index++
        // Never cut a surrogate pair in half.
        if (index > 0 && index < maxOf(a.length, b.length) && a[index - 1].isHighSurrogate()) index--
        return index
    }
}
