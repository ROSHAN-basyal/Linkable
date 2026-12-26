package dev.linkable.app.terminal.input

import dev.linkable.core.api.TerminalKind

/**
 * What one Backspace removes. Line editors do not agree on this, and counting wrong eats or leaves characters
 * when a suggestion replaces a word written with accents, emoji or an Indic script.
 */
enum class DeleteUnit {
    /** One Unicode code point: zsh, prompt_toolkit, the kernel's own line editing. */
    CodePoint,

    /** A character that takes space, together with the marks on it: readline (bash) and fish. */
    WithMarks,

    /** What a person sees as one character: most AI tools. */
    Grapheme;

    /** Indexes in [text] where a unit starts, in order. Not empty unless [text] is. */
    fun starts(text: String): List<Int> = when (this) {
        Grapheme -> GRAPHEME.findAll(text).map { it.range.first }.toList()
        CodePoint -> codePointStarts(text) { true }
        WithMarks -> codePointStarts(text) { !it.isZeroWidth() }
    }

    fun count(text: String): Int = if (text.isEmpty()) 0 else starts(text).size

    private inline fun codePointStarts(text: String, startsUnit: (Int) -> Boolean): List<Int> = buildList {
        var index = 0
        while (index < text.length) {
            val codePoint = text.codePointAt(index)
            if (index == 0 || startsUnit(codePoint)) add(index)
            index += Character.charCount(codePoint)
        }
    }

    companion object {
        // java.text.BreakIterator differs between Android and older JVMs; \X means the same on both.
        private val GRAPHEME = Regex("\\X", RegexOption.DOT_MATCHES_ALL)

        private val codePointPrograms = setOf("zsh", "gemini", "aider", "python", "python3", "ipython", "node", "cat")

        fun of(kind: TerminalKind, program: String): DeleteUnit = when {
            program.substringAfterLast('/').lowercase() in codePointPrograms -> CodePoint
            kind == TerminalKind.Ai -> Grapheme
            else -> WithMarks
        }
    }
}

/** Follows glibc's wcwidth, which readline and fish use. */
private fun Int.isZeroWidth(): Boolean = when (Character.getType(this).toByte()) {
    Character.NON_SPACING_MARK, Character.ENCLOSING_MARK -> true
    Character.FORMAT -> this != SOFT_HYPHEN
    else -> this in 0x1160..0x11FF // Hangul vowels and finals join the letter before them.
}

private const val SOFT_HYPHEN = 0xAD
