package dev.linkable.app.terminal.input

import android.content.Context
import android.os.Build
import android.text.InputType
import android.text.Selection
import android.text.SpannableStringBuilder
import android.view.HapticFeedbackConstants
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.core.view.inputmethod.EditorInfoCompat
import dev.linkable.core.api.TerminalKind

/**
 * The invisible text field behind the terminal. The keyboard edits a real line of text here, which is what makes
 * suggestions, glide typing, voice typing and its clipboard work; every change is sent to the terminal at once.
 */
class TerminalInputView(context: Context) : View(context) {
    var onPaste: () -> Unit = {}
    var onCopy: () -> Unit = {}
    var onSwitchTerminal: (Int) -> Unit = {}
    var onCtrlChange: (CtrlKey) -> Unit = {}

    /** A paste that waits for [answerPaste], or null once there is none any more. */
    var onHeldPaste: (HeldPaste?) -> Unit = {}

    /** Something was typed or pressed, on whichever keyboard. */
    var onUsed: () -> Unit = {}

    private val typing = TerminalTyping({ onCtrlChange(it) }, { onHeldPaste(it) }, ::refuse)
    // Without a cursor from the start, keyboards get no context and never begin with a capital.
    internal val content = SpannableStringBuilder().also { Selection.setSelection(it, 0) }
    private var accent = 0
    private var writesProse = false
    private var opensWithWindow = false

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        // Drawing a focus frame around an invisible view only leaves a stray dot.
        defaultFocusHighlightEnabled = false
    }

    private val inputMethods: InputMethodManager? get() = context.getSystemService(InputMethodManager::class.java)

    /** Called when another terminal comes to the front, or the same one starts running something else. */
    fun setTarget(target: TypingTarget?) {
        val prose = target?.kind == TerminalKind.Ai
        val sameTerminal = typing.target === target
        if (!sameTerminal) {
            typing.target = target
            typing.ctrl = CtrlKey.Off
        }
        if (prose != writesProse) {
            // Autocorrection and capitals depend on this, and the keyboard only asks when input restarts.
            writesProse = prose
            content.clear()
            Selection.setSelection(content, 0)
            typing.forget()
            inputMethods?.restartInput(this)
        } else if (!sameTerminal) {
            dropLine()
        }
    }

    /** Shows the keyboard. Right after taking the focus Android is not ready for it, hence the second try. */
    fun openKeyboard() {
        requestFocus()
        // A question on top has the focus until it is gone.
        opensWithWindow = !hasWindowFocus()
        if (opensWithWindow) return
        if (inputMethods?.showSoftInput(this, 0) != true) post { inputMethods?.showSoftInput(this, 0) }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && opensWithWindow) openKeyboard()
    }

    fun closeKeyboard() {
        opensWithWindow = false
        inputMethods?.hideSoftInputFromWindow(windowToken, 0)
    }

    /** What is on the line in the terminal is no longer known. */
    fun forget() = dropLine()

    // Keys from the key row and from real keyboards

    var ctrl: CtrlKey
        get() = typing.ctrl
        set(value) { typing.ctrl = value }

    fun press(key: Key, modifiers: Modifiers = Modifiers.None) {
        // A keyboard may press Enter before it has finished an edit. The edit comes first.
        sync()
        val plain = !modifiers.any && typing.ctrl == CtrlKey.Off
        when {
            plain && key == Key.Backspace -> backspace()
            plain && key == Key.Left && moveInLine(-1) -> Unit
            plain && key == Key.Right && moveInLine(1) -> Unit
            else -> apply(typing.key(key, modifiers))
        }
    }

    fun press(character: Char, modifiers: Modifiers) = press(character.code, modifiers)

    private fun press(codePoint: Int, modifiers: Modifiers) {
        sync()
        apply(typing.character(codePoint, modifiers))
    }

    /** Types [text] as if it came from the keyboard, so that the keyboard knows about it too. */
    fun type(text: String) {
        BaseInputConnection.removeComposingSpans(content)
        content.replace(selectionStart(), selectionEnd(), text)
        sync()
    }

    fun paste(text: String) = if (typing.needsAnswer(text)) typing.hold(text) else pasteNow(text)

    fun answerPaste(yes: Boolean) {
        val held = typing.held ?: return
        typing.dropHeld()
        if (yes) pasteNow(held.text)
    }

    fun dropPaste() = typing.dropHeld()

    private fun pasteNow(text: String) {
        BaseInputConnection.removeComposingSpans(content)
        content.delete(selectionStart(), selectionEnd())
        sync()
        apply(typing.paste(text, confirmed = true))
    }

    private fun backspace() {
        val cursor = selectionEnd()
        if (cursor == 0) {
            onUsed()
            return typing.backspaceBeyond(1)
        }
        BaseInputConnection.removeComposingSpans(content)
        val unit = typing.target?.deleteUnit ?: DeleteUnit.WithMarks
        val from = if (selectionStart() < cursor) selectionStart() else unit.starts(content.substring(0, cursor)).last()
        content.delete(from, cursor)
        sync()
    }

    /** Moves inside the known text. False when that would leave it, so nobody knows what is there. */
    private fun moveInLine(direction: Int): Boolean {
        val cursor = selectionEnd()
        val unit = typing.target?.deleteUnit ?: DeleteUnit.WithMarks
        val target = when {
            direction < 0 && cursor > 0 -> unit.starts(content.substring(0, cursor)).last()
            direction > 0 && cursor < content.length -> {
                val rest = content.substring(cursor)
                cursor + (unit.starts(rest).getOrNull(1) ?: rest.length)
            }
            else -> return false
        }
        BaseInputConnection.removeComposingSpans(content)
        Selection.setSelection(content, target)
        sync()
        return true
    }

    // Keeping the keyboard, our line and the terminal the same

    private fun selectionStart() = minOf(rawSelectionStart(), rawSelectionEnd())
    private fun selectionEnd() = maxOf(rawSelectionStart(), rawSelectionEnd())
    private fun rawSelectionStart() = Selection.getSelectionStart(content).let { if (it < 0) content.length else it }
    private fun rawSelectionEnd() = Selection.getSelectionEnd(content).let { if (it < 0) content.length else it }

    private fun sync() = apply(typing.edited(content.toString(), selectionEnd()))

    private fun apply(fate: LineFate) {
        onUsed()
        when (fate) {
            LineFate.Keep -> tellKeyboard()
            LineFate.Forget -> dropLine()
        }
    }

    private fun dropLine() {
        val composing = BaseInputConnection.getComposingSpanStart(content) >= 0
        val changed = content.isNotEmpty()
        // A line that came and went within one edit would leave the keyboard with its own guess of where the cursor
        // is. Android only passes on what differs from last time, so it has to hear of both.
        if (changed && !composing) tellKeyboard()
        content.clear()
        Selection.setSelection(content, 0)
        typing.forget()
        when {
            // The keyboard is in the middle of a word that no longer exists. Only a restart makes it let go for sure;
            // it keeps its layout, because the kind of field is the same.
            composing -> inputMethods?.restartInput(this)
            changed -> tellKeyboard()
        }
    }

    private fun tellKeyboard() {
        inputMethods?.updateSelection(
            this,
            rawSelectionStart(),
            rawSelectionEnd(),
            BaseInputConnection.getComposingSpanStart(content),
            BaseInputConnection.getComposingSpanEnd(content),
        )
    }

    private fun refuse() {
        performHapticFeedback(
            if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS,
        )
    }

    // The keyboard's side

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or
            if (writesProse) InputType.TYPE_TEXT_FLAG_AUTO_CORRECT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES else 0
        outAttrs.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_ENTER_ACTION or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            // A shell may ask for a password at any time and nothing tells us, so its words are never learned.
            if (writesProse) 0 else EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        outAttrs.initialSelStart = rawSelectionStart()
        outAttrs.initialSelEnd = rawSelectionEnd()
        val connection = LineConnection()
        outAttrs.initialCapsMode = connection.getCursorCapsMode(outAttrs.inputType)
        EditorInfoCompat.setInitialSurroundingText(outAttrs, content)
        return connection
    }

    private inner class LineConnection : BaseInputConnection(this@TerminalInputView, true) {
        private var depth = 0

        override fun getEditable() = content

        override fun beginBatchEdit(): Boolean {
            depth++
            return true
        }

        override fun endBatchEdit(): Boolean {
            if (depth > 0 && --depth == 0) sync()
            return depth > 0
        }

        private inline fun edit(action: () -> Boolean): Boolean {
            beginBatchEdit()
            return try { action() } finally { endBatchEdit() }
        }

        override fun setSelection(start: Int, end: Int) = edit { super.setSelection(start, end) }

        override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
            val plain = text.toString().replace("\r\n", "\n").replace('\r', '\n')
            // Words come through composing, and Enter comes alone. Text with a line break or a Tab in it is from the
            // keyboard's clipboard: it must not run anything by itself.
            val clip = plain.length > 1 && plain.any { it == '\n' || it == '\t' } && getComposingSpanStart(content) < 0
            if (clip) paste(plain) else edit { super.commitText(plain, newCursorPosition) }
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            val missing = if (seesPastLine()) beforeLength - knownBefore() else 0
            edit { super.deleteSurroundingText(beforeLength, afterLength) }
            typing.backspaceBeyond(missing.coerceIn(0, MAX_BLIND_DELETE))
            return true
        }

        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
            val known = knownBefore()
            val missing = if (seesPastLine()) beforeLength - Character.codePointCount(content, 0, known) else 0
            val here = Character.codePointCount(content, 0, known).coerceAtMost(beforeLength)
            edit { super.deleteSurroundingTextInCodePoints(here, afterLength) }
            typing.backspaceBeyond(missing.coerceIn(0, MAX_BLIND_DELETE))
            return true
        }

        /** Whether deleting can go on in front of our line. Not with a word or a selection in between, which stays. */
        private fun seesPastLine() = knownBefore() == selectionEnd()

        /** Text in front of the cursor that these calls may delete; they skip the word being composed. */
        private fun knownBefore(): Int {
            val composing = getComposingSpanStart(content)
            return if (composing in 0 until selectionStart()) composing else selectionStart()
        }

        // The framework would queue these behind later edits and mix up the order.
        override fun sendKeyEvent(event: KeyEvent): Boolean {
            handleKey(event)
            return true
        }

        override fun performEditorAction(actionCode: Int): Boolean {
            press(Key.Enter)
            return true
        }

        override fun performContextMenuAction(id: Int): Boolean = when (id) {
            android.R.id.paste, android.R.id.pasteAsPlainText -> {
                onPaste()
                true
            }
            android.R.id.copy -> {
                onCopy()
                true
            }
            else -> false
        }

        override fun getExtractedText(
            request: android.view.inputmethod.ExtractedTextRequest?,
            flags: Int,
        ) = android.view.inputmethod.ExtractedText().apply {
            text = content.toString()
            selectionStart = rawSelectionStart()
            selectionEnd = rawSelectionEnd()
            partialStartOffset = -1
            partialEndOffset = -1
        }

        override fun closeConnection() {
            depth = 0
            super.closeConnection()
        }
    }

    // Real keyboards

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = handleKey(event) || super.onKeyDown(keyCode, event)

    override fun onKeyMultiple(keyCode: Int, repeatCount: Int, event: KeyEvent): Boolean =
        handleKey(event) || super.onKeyMultiple(keyCode, repeatCount, event)

    private fun handleKey(event: KeyEvent): Boolean {
        @Suppress("DEPRECATION") // Some keyboards still deliver characters outside their layout this way.
        if (event.action == KeyEvent.ACTION_MULTIPLE && event.keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            type(event.characters ?: return false)
            return true
        }
        if (event.action != KeyEvent.ACTION_DOWN) return false
        // The right Alt key writes characters on many layouts; only the left one is Alt for the terminal.
        val alt = event.metaState and KeyEvent.META_ALT_LEFT_ON != 0
        val modifiers = Modifiers(shift = event.isShiftPressed, alt = alt, ctrl = event.isCtrlPressed)

        if (modifiers.ctrl && event.keyCode == KeyEvent.KEYCODE_TAB) {
            onSwitchTerminal(if (modifiers.shift) -1 else 1)
            return true
        }
        if (modifiers.ctrl && modifiers.shift) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_V -> { onPaste(); return true }
                KeyEvent.KEYCODE_C -> { onCopy(); return true }
            }
        }
        keyOf(event.keyCode)?.let {
            val waiting = accent
            accent = 0
            // An accent that is not on the line yet: Backspace takes it back, Escape drops it on the way.
            if (waiting != 0 && it == Key.Backspace) return true
            if (waiting != 0 && it != Key.Escape) type(spacing(waiting))
            press(it, modifiers)
            return true
        }
        return character(event, modifiers)
    }

    private fun character(event: KeyEvent, modifiers: Modifiers): Boolean {
        val ignored = KeyEvent.META_CTRL_MASK or KeyEvent.META_ALT_LEFT_ON or
            (if (event.metaState and KeyEvent.META_ALT_RIGHT_ON == 0) KeyEvent.META_ALT_ON else 0)
        val typed = event.getUnicodeChar(event.metaState and ignored.inv())
        if (typed == 0) return false
        typed(typed, modifiers)
        return true
    }

    /** One character as Android's key tables give it, which may be an accent that waits for its letter. */
    internal fun typed(typed: Int, modifiers: Modifiers) {
        val waiting = accent
        accent = 0
        if (typed and KeyCharacterMap.COMBINING_ACCENT != 0) {
            val next = typed and KeyCharacterMap.COMBINING_ACCENT_MASK
            // Twice the same one writes it; another one leaves the first as it is.
            if (waiting != 0) type(spacing(waiting))
            if (waiting != next) accent = next
            return
        }
        val joined = if (waiting == 0) 0 else KeyCharacterMap.getDeadChar(waiting, typed)
        when {
            modifiers.ctrl || modifiers.alt -> press(typed, modifiers)
            waiting != 0 && (typed == ' '.code || joined == waiting) -> type(spacing(waiting))
            joined != 0 -> type(String(Character.toChars(joined)))
            else -> {
                // "~" and "/" make no letter together; losing the "~" would turn ~/x into /x.
                if (waiting != 0) type(spacing(waiting))
                type(String(Character.toChars(typed)))
            }
        }
    }

    private companion object {
        /** A keyboard may ask to delete "everything"; what we cannot see is deleted a few characters at most. */
        const val MAX_BLIND_DELETE = 32

        /** Android's accents as the characters that programs know. */
        fun spacing(accent: Int): String = when (accent) {
            0x02DC -> "~"
            0x02C6 -> "^"
            0x02CB -> "`"
            0x00B4 -> "'"
            else -> String(Character.toChars(accent))
        }

        fun keyOf(keyCode: Int): Key? = when (keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_DPAD_CENTER -> Key.Enter
            KeyEvent.KEYCODE_TAB -> Key.Tab
            KeyEvent.KEYCODE_ESCAPE -> Key.Escape
            KeyEvent.KEYCODE_DEL -> Key.Backspace
            KeyEvent.KEYCODE_FORWARD_DEL -> Key.Delete
            KeyEvent.KEYCODE_INSERT -> Key.Insert
            KeyEvent.KEYCODE_DPAD_UP -> Key.Up
            KeyEvent.KEYCODE_DPAD_DOWN -> Key.Down
            KeyEvent.KEYCODE_DPAD_LEFT -> Key.Left
            KeyEvent.KEYCODE_DPAD_RIGHT -> Key.Right
            KeyEvent.KEYCODE_MOVE_HOME -> Key.Home
            KeyEvent.KEYCODE_MOVE_END -> Key.End
            KeyEvent.KEYCODE_PAGE_UP -> Key.PageUp
            KeyEvent.KEYCODE_PAGE_DOWN -> Key.PageDown
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> Key.valueOf("F${keyCode - KeyEvent.KEYCODE_F1 + 1}")
            else -> null
        }
    }
}
