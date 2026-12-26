package dev.linkable.app.terminal.input

import dev.linkable.app.terminal.input.DeleteUnit.CodePoint
import dev.linkable.app.terminal.input.DeleteUnit.Grapheme
import dev.linkable.app.terminal.input.DeleteUnit.WithMarks
import dev.linkable.app.terminal.input.LineEdit.Backspace
import dev.linkable.app.terminal.input.LineEdit.Left
import dev.linkable.app.terminal.input.LineEdit.Right
import dev.linkable.app.terminal.input.LineEdit.Type
import dev.linkable.core.api.TerminalKind
import org.junit.Assert.assertEquals
import org.junit.Test

class LineSyncTest {
    private fun edits(vararg steps: String, unit: DeleteUnit = WithMarks): List<LineEdit> {
        val line = LineSync()
        return steps.map { line.update(it, it.length, unit) }.last()
    }

    @Test fun `typing sends one letter at a time`() {
        assertEquals(listOf(Type("l")), edits("l"))
        assertEquals(listOf(Type("s")), edits("l", "ls"))
        assertEquals(listOf(Type(" ")), edits("ls", "ls "))
    }

    @Test fun `the same text sends nothing`() = assertEquals(emptyList<LineEdit>(), edits("ls", "ls"))

    @Test fun `a glided word replaces the guess before it`() {
        assertEquals(listOf(Backspace(4), Type("ow are")), edits("hello", "how are"))
    }

    @Test fun `autocorrection only rewrites from the mistake on`() {
        assertEquals(listOf(Backspace(2), Type("he ")), edits("fix teh", "fix the "))
    }

    @Test fun `voice typing changes its mind`() {
        assertEquals(listOf(Backspace(5), Type("write this")), edits("please right", "please write this"))
        assertEquals(listOf(Type(" the tests")), edits("run", "run the tests"))
    }

    @Test fun `deleting backwards`() = assertEquals(listOf(Backspace(2)), edits("hello", "hel"))

    @Test fun `editing in the middle leaves the rest alone`() {
        val line = LineSync()
        line.update("cat file", 8, WithMarks)
        assertEquals(listOf(Left(5)), line.update("cat file", 3, WithMarks))
        assertEquals(listOf(Type("s")), line.update("cats file", 4, WithMarks))
        assertEquals(listOf(Backspace(1)), line.update("cat file", 3, WithMarks))
        assertEquals(listOf(Right(5)), line.update("cat file", 8, WithMarks))
    }

    @Test fun `a change behind the cursor is made from the end`() {
        val line = LineSync()
        line.update("one two", 1, WithMarks)
        assertEquals(listOf(Right(6), Backspace(1), Left(5)), line.update("one tw", 1, WithMarks))
    }

    @Test fun `emoji are never cut in half`() {
        // 😀 and 😁 share their first half.
        assertEquals(listOf(Backspace(1), Type("😁")), edits("😀", "😁"))
        assertEquals(listOf(Backspace(1)), edits("ok 😀", "ok "))
    }

    @Test fun `an emoji of several parts depends on who deletes`() {
        val family = "👨‍👩‍👧"
        assertEquals(listOf(Backspace(1)), edits(family, "", unit = Grapheme))
        assertEquals(listOf(Backspace(3)), edits(family, "", unit = WithMarks))
        assertEquals(listOf(Backspace(5)), edits(family, "", unit = CodePoint))
        assertEquals(listOf(Backspace(1)), edits("👍🏽", "", unit = Grapheme))
        assertEquals(listOf(Backspace(2)), edits("👍🏽", "", unit = WithMarks))
        assertEquals(listOf(Backspace(1)), edits("🇳🇵", "", unit = Grapheme))
        assertEquals(listOf(Backspace(2)), edits("🇳🇵", "", unit = CodePoint))
    }

    @Test fun `accents typed as marks`() {
        val composed = "e\u0301"
        assertEquals(listOf(Backspace(1)), edits(composed, "", unit = WithMarks))
        assertEquals(listOf(Backspace(2)), edits(composed, "", unit = CodePoint))
        // Taking the accent off means deleting the letter with it and typing it again.
        assertEquals(listOf(Backspace(1), Type("e")), edits(composed, "e", unit = WithMarks))
        assertEquals(listOf(Backspace(1)), edits(composed, "e", unit = CodePoint))
    }

    @Test fun `Devanagari typed letter by letter only adds`() {
        val word = "नमस्ते"
        for (end in 1..word.length) {
            for (unit in DeleteUnit.entries) {
                assertEquals(listOf(Type(word.substring(end - 1, end))), edits(word.take(end - 1), word.take(end), unit = unit))
            }
        }
    }

    @Test fun `Devanagari deleted`() {
        // न म स्ते: the virama and the vowel sign take no room of their own.
        assertEquals(listOf(Backspace(4)), edits("नमस्ते", "", unit = WithMarks))
        assertEquals(listOf(Backspace(6)), edits("नमस्ते", "", unit = CodePoint))
        // कि to की: the sign goes alone where it is a letter of its own, with its consonant where it is not.
        assertEquals(listOf(Backspace(1), Type("ी")), edits("कि", "की", unit = WithMarks))
        assertEquals(listOf(Backspace(1), Type("की")), edits("कि", "की", unit = Grapheme))
    }

    @Test fun `a transliterated word replaces its Latin spelling`() {
        assertEquals(listOf(Backspace(7), Type("नमस्ते ")), edits("namaste", "नमस्ते "))
    }

    @Test fun `every program gets its own way of counting`() {
        assertEquals(WithMarks, DeleteUnit.of(TerminalKind.Shell, "bash"))
        assertEquals(CodePoint, DeleteUnit.of(TerminalKind.Shell, "/usr/bin/zsh"))
        assertEquals(Grapheme, DeleteUnit.of(TerminalKind.Ai, "claude"))
        assertEquals(CodePoint, DeleteUnit.of(TerminalKind.Ai, "gemini"))
        assertEquals(WithMarks, DeleteUnit.of(TerminalKind.Program, "psql"))
    }

    @Test fun `after a reset only new text is sent`() {
        val line = LineSync()
        line.update("ls", 2, WithMarks)
        line.reset()
        assertEquals(listOf(Type("cd")), line.update("cd", 2, WithMarks))
    }
}
