package dev.linkable.app.terminal.input

/** The sticky Ctrl key: once for the next key, or locked until it is tapped again. */
enum class CtrlKey {
    Off, Once, Locked;

    /** [quickly] = this tap follows the previous one like a double tap. */
    fun tapped(quickly: Boolean): CtrlKey = when (this) {
        Off -> Once
        Once -> if (quickly) Locked else Off
        Locked -> Off
    }

    fun held(): CtrlKey = if (this == Locked) Off else Locked

    fun used(): CtrlKey = if (this == Once) Off else this
}
