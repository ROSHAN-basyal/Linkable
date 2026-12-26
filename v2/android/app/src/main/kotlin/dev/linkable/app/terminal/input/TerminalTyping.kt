package dev.linkable.app.terminal.input

import dev.linkable.core.api.TerminalKind

/** The terminal that gets what is typed. */
interface TypingTarget {
    val modes: TerminalModes
    val kind: TerminalKind
    val deleteUnit: DeleteUnit

    /** Whether the terminal can take input right now. */
    val live: Boolean

    /** False when the terminal cannot take input right now; nothing was sent then. */
    fun send(bytes: ByteArray): Boolean
}

/** Several lines for a program that would run each of them on arrival. */
class HeldPaste(val text: String) {
    val lines: Int = text.replace("\r\n", "\n").count { it == '\n' || it == '\r' } + 1
}

/** What the keyboard's own copy of the line must do after an edit. */
enum class LineFate {
    /** It still matches the terminal. */
    Keep,

    /** A new line begins, or what is on the line is no longer known. */
    Forget,
}

/**
 * Turns edits and keys into bytes for the current terminal. It has no Android types, so all of its rules can
 * be tested directly; [TerminalInputView] connects it to the keyboard.
 */
class TerminalTyping(
    private val onCtrlChange: (CtrlKey) -> Unit = {},
    private val onHeldChange: (HeldPaste?) -> Unit = {},
    private val onRefused: () -> Unit = {},
) {
    var target: TypingTarget? = null
        set(value) {
            field = value
            held = null
            line.reset()
        }

    /** Waits for the user's answer. Meant for one terminal only, so it goes when another one takes its place. */
    var held: HeldPaste? = null
        private set(value) {
            if (field != value) {
                field = value
                onHeldChange(value)
            }
        }

    var ctrl: CtrlKey = CtrlKey.Off
        set(value) {
            if (field != value) {
                field = value
                onCtrlChange(value)
            }
        }

    private val line = LineSync()

    /** The keyboard's line now reads [text] with the cursor at [cursor]. Sends what changed. */
    fun edited(text: String, cursor: Int): LineFate {
        val target = target ?: return LineFate.Forget
        val edits = line.update(text, cursor, target.deleteUnit)
        if (edits.isEmpty()) return LineFate.Keep
        val typed = edits.firstNotNullOfOrNull { (it as? LineEdit.Type)?.text }.orEmpty()

        if (ctrl != CtrlKey.Off && typed.isNotEmpty() && typed.codePointCount(0, typed.length) == 1) {
            val control = KeyEncoder.control(typed.codePointAt(0))
            ctrl = ctrl.used()
            if (control != null) {
                emit(target, encode(target, edits.filter { it !is LineEdit.Type }) + control)
                return forget()
            }
        }

        val lastLine = typed.removeSuffix("\n")
        val fate = when {
            '\n' in lastLine -> {
                // Several lines at once can only be a paste, for example from the keyboard's clipboard.
                val before = edits.takeWhile { it !is LineEdit.Type }
                emit(target, encode(target, before))
                return paste(lastLine)
            }
            lastLine.length != typed.length -> LineFate.Forget
            text.length > MAX_LINE -> LineFate.Forget
            else -> LineFate.Keep
        }
        val sent = pieces(target, edits, typed.endsWith('\n')).all { emit(target, it) }
        return if (!sent || fate == LineFate.Forget) forget() else fate
    }

    /**
     * A shell gets a correction in one piece, so that it cannot flicker. AI tools read what arrives together as one
     * event, and take text with other keys around it for a paste; they get one kind of key at a time.
     */
    private fun pieces(target: TypingTarget, edits: List<LineEdit>, enter: Boolean): List<ByteArray> {
        if (target.kind != TerminalKind.Ai) return listOf(encode(target, edits))
        return edits.flatMap { edit ->
            val whole = encode(target, listOf(edit))
            if (enter && edit is LineEdit.Type && whole.size > 1) {
                listOf(whole.copyOfRange(0, whole.size - 1), whole.copyOfRange(whole.size - 1, whole.size))
            } else {
                listOf(whole)
            }
        }
    }

    /** A key that is not text. Ctrl from the key row counts too. */
    fun key(key: Key, modifiers: Modifiers = Modifiers.None): LineFate {
        val target = target ?: return LineFate.Forget
        val all = if (ctrl == CtrlKey.Off) modifiers else modifiers.copy(ctrl = true)
        // Inside an AI prompt Shift+Enter on a real keyboard means a new line, which these tools read as Alt+Enter.
        val newLine = key == Key.Enter && all.shift && target.kind == TerminalKind.Ai
        ctrl = ctrl.used()
        emit(target, KeyEncoder.key(key, if (newLine) Modifiers(alt = true) else all, target.modes.applicationCursor))
        return forget()
    }

    /** A character from a real keyboard or the key row that bypasses the keyboard's line. */
    fun character(codePoint: Int, modifiers: Modifiers): LineFate {
        val target = target ?: return LineFate.Forget
        val all = if (ctrl == CtrlKey.Off) modifiers else modifiers.copy(ctrl = true)
        ctrl = ctrl.used()
        emit(target, KeyEncoder.character(codePoint, all))
        return forget()
    }

    /** Deletes [count] characters the keyboard's line knows nothing about. */
    fun backspaceBeyond(count: Int) {
        val target = target ?: return
        if (count > 0) emit(target, ByteArray(count.coerceAtMost(MAX_LINE)) { DELETE })
    }

    /**
     * Pasting never presses Enter at the end: whoever pastes a command wants to see it first. A program that cannot
     * tell pasted text from typed text would still run every line but the last, so then the user is asked.
     */
    fun paste(text: String, confirmed: Boolean = false): LineFate {
        val target = target ?: return LineFate.Forget
        val shown = withoutLastEnter(text)
        when {
            shown.isEmpty() -> Unit
            !confirmed && needsAnswer(text) -> hold(text)
            else -> emit(target, KeyEncoder.paste(shown, target.modes.bracketedPaste))
        }
        return forget()
    }

    /** False as well when the terminal takes nothing now: then there is nothing to ask about. */
    fun needsAnswer(text: String): Boolean {
        val target = target ?: return false
        return target.live && !target.modes.bracketedPaste && HeldPaste(withoutLastEnter(text)).lines > 1
    }

    fun hold(text: String) {
        held = HeldPaste(withoutLastEnter(text))
    }

    fun dropHeld() {
        held = null
    }

    private fun withoutLastEnter(text: String) = text.trimEnd('\r', '\n')

    fun forget(): LineFate {
        line.reset()
        return LineFate.Forget
    }

    private fun emit(target: TypingTarget, bytes: ByteArray): Boolean {
        if (bytes.isEmpty()) return true
        val sent = target.send(bytes)
        if (!sent) onRefused()
        return sent
    }

    private fun encode(target: TypingTarget, edits: List<LineEdit>): ByteArray {
        val application = target.modes.applicationCursor
        return edits.fold(ByteArray(0)) { bytes, edit ->
            bytes + when (edit) {
                is LineEdit.Backspace -> ByteArray(edit.count) { DELETE }
                is LineEdit.Type -> edit.text.replace('\n', '\r')
                    .filter { it == '\r' || it == '\t' || !it.isISOControl() }.toByteArray()
                is LineEdit.Left -> repeated(KeyEncoder.key(Key.Left, applicationCursor = application), edit.count)
                is LineEdit.Right -> repeated(KeyEncoder.key(Key.Right, applicationCursor = application), edit.count)
            }
        }
    }

    private fun repeated(bytes: ByteArray, count: Int) = ByteArray(bytes.size * count) { bytes[it % bytes.size] }

    private companion object {
        const val DELETE: Byte = 0x7F

        /** Longer than any line a person edits on a phone; keeps every keystroke cheap. */
        const val MAX_LINE = 2_000
    }
}
