package dev.linkable.app.ui

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import dev.linkable.app.terminal.DEFAULT_FONT_SP
import dev.linkable.app.terminal.snapFont

/** The one thing about the screens worth remembering. */
class Preferences(context: Context) {
    private val stored = context.applicationContext.getSharedPreferences("ui", Context.MODE_PRIVATE)

    private var size by mutableFloatStateOf(snapFont(stored.getFloat(FONT, DEFAULT_FONT_SP)))

    var fontSp: Float
        get() = size
        set(value) {
            size = snapFont(value)
            stored.edit { putFloat(FONT, size) }
        }

    private companion object {
        const val FONT = "terminal_font_sp"
    }
}
