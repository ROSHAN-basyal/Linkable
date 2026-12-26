package dev.linkable.app.terminal

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.terminal.input.CtrlKey
import dev.linkable.app.terminal.input.Key
import dev.linkable.app.terminal.input.Modifiers
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.theme.Linkable

interface KeyRowActions {
    fun press(key: Key, modifiers: Modifiers = Modifiers.None)
    fun press(character: Char, modifiers: Modifiers)
    fun type(text: String)
    fun paste()
    fun ctrl(next: CtrlKey)
}

/** What the phone's keyboard lacks. Taps never take the focus, so the keyboard stays open. */
@Composable
fun KeyRow(
    ctrl: CtrlKey,
    keyboardOpen: Boolean,
    enabled: Boolean,
    compact: Boolean,
    actions: KeyRowActions,
    modifier: Modifier = Modifier,
) {
    val scroll = rememberScrollState()
    val ground = Linkable.colors.sunk
    androidx.compose.foundation.layout.Column(modifier.fillMaxWidth().background(Linkable.colors.sunk)) {
        Hairline()
        Row(
            Modifier.fillMaxWidth().height(keyRowHeight(compact)).alpha(if (enabled) 1f else .4f),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                Modifier
                    .weight(1f)
                    .drawWithContent {
                        drawContent()
                        // Fading keys say that there is more this way.
                        val edge = 28.dp.toPx()
                        if (scroll.canScrollForward) {
                            drawRect(Brush.horizontalGradient(listOf(Color.Transparent, ground), size.width - edge, size.width))
                        }
                        if (scroll.canScrollBackward) {
                            drawRect(Brush.horizontalGradient(listOf(ground, Color.Transparent), 0f, edge))
                        }
                    }
                    .horizontalScroll(scroll)
                    .padding(horizontal = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                WordKey("Esc", R.string.key_escape, enabled) { actions.press(Key.Escape) }
                WordKey("Tab", R.string.key_tab, enabled) { actions.press(Key.Tab) }
                CtrlKeyCap(ctrl, enabled, actions::ctrl)
                IconKey(R.drawable.ic_left, R.string.key_left, enabled, repeats = true) { actions.press(Key.Left) }
                IconKey(R.drawable.ic_up, R.string.key_up, enabled, repeats = true) { actions.press(Key.Up) }
                IconKey(R.drawable.ic_down, R.string.key_down, enabled, repeats = true) { actions.press(Key.Down) }
                IconKey(R.drawable.ic_right, R.string.key_right, enabled, repeats = true) { actions.press(Key.Right) }
                WordKey("Ctrl C", R.string.key_interrupt, enabled) { actions.press('c', Modifiers.Ctrl) }
                WordKey("Shift Tab", R.string.key_shift_tab, enabled) { actions.press(Key.Tab, Modifiers.Shift) }
                IconKey(R.drawable.ic_paste, R.string.key_paste, enabled) { actions.paste() }
                for ((symbol, name) in symbols) {
                    WordKey(symbol, name, enabled, mono = true) { actions.type(symbol) }
                }
            }
            if (!keyboardOpen) {
                // Without a keyboard there is no Enter, and a question can be answered with the arrows alone.
                Box(Modifier.width(1.dp).fillMaxHeight().background(Linkable.colors.line))
                IconKey(R.drawable.ic_enter, R.string.key_enter, enabled, wide = true) { actions.press(Key.Enter) }
            }
        }
    }
}

fun keyRowHeight(compact: Boolean) = if (compact) 42.dp else 48.dp

private val symbols = listOf(
    "|" to R.string.key_pipe,
    "~" to R.string.key_tilde,
    "/" to R.string.key_slash,
    "-" to R.string.key_dash,
)

@Composable
private fun WordKey(word: String, @StringRes name: Int, enabled: Boolean, mono: Boolean = false, onPress: () -> Unit) =
    KeyCap(stringResource(name), enabled, onPress = onPress) { colour ->
        Text(
            word,
            Modifier.padding(horizontal = 5.dp),
            style = if (mono) Linkable.command else Linkable.label,
            color = colour,
            maxLines = 1,
            softWrap = false,
        )
    }

@Composable
private fun IconKey(
    @DrawableRes icon: Int,
    @StringRes name: Int,
    enabled: Boolean,
    repeats: Boolean = false,
    wide: Boolean = false,
    onPress: () -> Unit,
) = KeyCap(stringResource(name), enabled, repeats = repeats, onPress = onPress) { colour ->
    Box(Modifier.padding(horizontal = if (wide) 13.dp else 8.dp)) {
        Icon(painterResource(icon), contentDescription = null, Modifier.size(22.dp), tint = colour)
    }
}

@Composable
private fun CtrlKeyCap(ctrl: CtrlKey, enabled: Boolean, onChange: (CtrlKey) -> Unit) {
    var lastTap by remember { mutableLongStateOf(0L) }
    val state = stringResource(
        when (ctrl) {
            CtrlKey.Off -> R.string.ctrl_off
            CtrlKey.Once -> R.string.ctrl_once
            CtrlKey.Locked -> R.string.ctrl_locked
        },
    )
    KeyCap(
        name = stringResource(R.string.key_ctrl),
        enabled = enabled,
        state = state,
        onHold = { onChange(ctrl.held()) },
        fill = when (ctrl) {
            CtrlKey.Off -> null
            CtrlKey.Once -> Linkable.colors.petrolSoft to Linkable.colors.onPetrolSoft
            CtrlKey.Locked -> Linkable.colors.petrol to Linkable.colors.onPetrol
        },
        onPress = {
            val now = System.nanoTime() / 1_000_000
            onChange(ctrl.tapped(quickly = now - lastTap < DOUBLE_TAP_MS))
            lastTap = now
        },
    ) { colour ->
        Box(contentAlignment = Alignment.Center) {
            Text("Ctrl", Modifier.padding(horizontal = 5.dp), style = Linkable.label, color = colour, maxLines = 1)
            if (ctrl == CtrlKey.Locked) {
                Box(Modifier.offset(y = 11.dp).size(18.dp, 2.dp).background(colour))
            }
        }
    }
}

@Composable
private fun KeyCap(
    name: String,
    enabled: Boolean,
    state: String? = null,
    repeats: Boolean = false,
    fill: Pair<Color, Color>? = null,
    onHold: (() -> Unit)? = null,
    onPress: () -> Unit,
    content: @Composable (Color) -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    val press by rememberUpdatedState(onPress)
    val hold by rememberUpdatedState(onHold)
    var pressed by remember { mutableStateOf(false) }
    val background = if (pressed) Linkable.colors.petrolSoft else fill?.first ?: Color.Transparent
    val foreground = if (pressed) Linkable.colors.onPetrolSoft else fill?.second ?: Linkable.colors.ink
    Box(
        Modifier
            .fillMaxHeight()
            .defaultMinSize(minWidth = 40.dp)
            .clearAndSetSemantics {
                contentDescription = name
                role = Role.Button
                state?.let { stateDescription = it }
                if (enabled) {
                    onClick { press(); true }
                    hold?.let { action -> onLongClick { action(); true } }
                }
            }
            .pointerInput(enabled, repeats) {
                if (!enabled) return@pointerInput
                awaitEachGesture {
                    awaitFirstDown()
                    pressed = true
                    try {
                        val early = withTimeoutOrNull(HOLD_MS) { waitForUpOrCancellation() ?: Cancelled }
                        when {
                            early === Cancelled -> Unit
                            early != null -> {
                                haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                                press()
                            }
                            repeats -> {
                                haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                                do press() while (withTimeoutOrNull(REPEAT_MS) { waitForUpOrCancellation(); true } == null)
                            }
                            else -> {
                                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                (hold ?: press)()
                                waitForUpOrCancellation()
                            }
                        }
                    } finally {
                        pressed = false
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier
                .padding(horizontal = 1.dp, vertical = 5.dp)
                .fillMaxHeight()
                .defaultMinSize(minWidth = 38.dp)
                .clip(Linkable.key)
                .background(background),
            contentAlignment = Alignment.Center,
        ) { content(foreground) }
    }
}

private object Cancelled

private const val HOLD_MS = 380L
private const val REPEAT_MS = 55L
private const val DOUBLE_TAP_MS = 350L
