package dev.linkable.app.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.theme.DarkSlab
import dev.linkable.app.ui.theme.Linkable
import kotlinx.coroutines.delay

/** Lines are readable up to here; wider windows only get more margin. */
val ContentWidth = 600.dp
val Margin = 16.dp

@Composable
fun PrimaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) = Button(
    onClick = onClick,
    modifier = modifier.heightIn(min = 48.dp),
    enabled = enabled,
    shape = Linkable.control,
    colors = ButtonDefaults.buttonColors(disabledContainerColor = Linkable.colors.sunk, disabledContentColor = Linkable.colors.ink2),
    contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
) { Text(text, textAlign = TextAlign.Center) }

@Composable
fun SecondaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier) = OutlinedButton(
    onClick = onClick,
    modifier = modifier.heightIn(min = 48.dp),
    shape = Linkable.control,
    border = BorderStroke(1.dp, Linkable.colors.ink2),
    colors = ButtonDefaults.outlinedButtonColors(contentColor = Linkable.colors.ink),
    contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
) { Text(text, textAlign = TextAlign.Center) }

@Composable
fun QuietButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    color: Color = Linkable.colors.petrol,
) = TextButton(
    onClick = onClick,
    // Naming a width also turns off the button's own wider one, which would push short words to the right.
    modifier = modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
    shape = Linkable.control,
    colors = ButtonDefaults.textButtonColors(contentColor = color),
    contentPadding = PaddingValues(horizontal = 12.dp),
) { Text(text) }

@Composable
fun IconAction(@DrawableRes icon: Int, label: String, onClick: () -> Unit, modifier: Modifier = Modifier) =
    IconButton(onClick = onClick, modifier = modifier.size(48.dp)) {
        Icon(painterResource(icon), contentDescription = label, tint = Linkable.colors.ink2)
    }

@Composable
fun Hairline(modifier: Modifier = Modifier) = HorizontalDivider(modifier, 1.dp, Linkable.colors.line)

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) = Text(
    text,
    modifier.padding(horizontal = Margin, vertical = 8.dp).semantics { heading() },
    style = Linkable.label,
    color = Linkable.colors.ink2,
)

/** "Your turn." In light mode it needs an outline to be seen at all. */
@Composable
fun SignalDot(modifier: Modifier = Modifier, onSlab: Boolean = false) {
    val colors = Linkable.colors
    val outline = if (colors.dark || onSlab) Modifier else Modifier.border(1.5.dp, colors.signalInk, CircleShape)
    Box(modifier.size(10.dp).background(colors.signal, CircleShape).then(outline))
}

@Composable
fun SwitchRow(
    title: String,
    checked: Boolean,
    onChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    leading: (@Composable () -> Unit)? = null,
) = Row(
    modifier
        .fillMaxWidth()
        .toggleable(checked, enabled = enabled, role = Role.Switch, onValueChange = onChange)
        .heightIn(min = 56.dp)
        .padding(horizontal = Margin, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(16.dp),
) {
    val faded = if (enabled) 1f else .5f
    leading?.let { Box(Modifier.alpha(faded)) { it() } }
    Text(title, Modifier.weight(1f).alpha(faded), style = Linkable.row, color = Linkable.colors.ink)
    Switch(
        checked = checked,
        onCheckedChange = null,
        enabled = enabled,
        colors = SwitchDefaults.colors(
            uncheckedThumbColor = Linkable.colors.ink2,
            uncheckedTrackColor = Linkable.colors.ground,
            uncheckedBorderColor = Linkable.colors.ink2,
        ),
    )
}

/** Something Android has to allow, with one tap; or, once it is [allowed], the good news. */
@Composable
fun NeedRow(text: String, onAllow: () -> Unit, modifier: Modifier = Modifier, allowed: Boolean = false) = Row(
    modifier.fillMaxWidth().heightIn(min = 64.dp).padding(horizontal = Margin, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(12.dp),
) {
    Text(text, Modifier.weight(1f), style = Linkable.row, color = Linkable.colors.ink)
    if (allowed) {
        Icon(painterResource(R.drawable.ic_check), stringResource(R.string.allowed), Modifier.size(24.dp), Linkable.colors.petrol)
    } else {
        FilledTonalButton(
            onClick = onAllow,
            modifier = Modifier.heightIn(min = 48.dp),
            shape = Linkable.control,
            colors = ButtonDefaults.filledTonalButtonColors(Linkable.colors.petrolSoft, Linkable.colors.onPetrolSoft),
            contentPadding = PaddingValues(horizontal = 16.dp),
        ) { Text(stringResource(R.string.allow)) }
    }
}

/** The dark surface for what is copied by eye between the two devices: a command, or the pairing code. */
@Composable
fun Slab(modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) = Row(
    modifier
        .clip(Linkable.slab)
        .background(DarkSlab.ground)
        .then(if (Linkable.colors.dark) Modifier.border(1.dp, Linkable.colors.line, Linkable.slab) else Modifier)
        .padding(horizontal = 20.dp, vertical = 16.dp),
    horizontalArrangement = Arrangement.Center,
    verticalAlignment = Alignment.CenterVertically,
    content = content,
)

@Composable
fun CommandSlab(command: String, modifier: Modifier = Modifier) =
    Slab(modifier.clearAndSetSemantics { contentDescription = command }) {
        Text("$ ", style = Linkable.command, color = DarkSlab.dim)
        Text(command, style = Linkable.command, color = DarkSlab.text)
        Cursor(Linkable.command)
        Spacer(Modifier.weight(1f, fill = false))
    }

@Composable
fun Cursor(style: TextStyle, modifier: Modifier = Modifier, color: Color = DarkSlab.cursor) {
    val still = animationsOff()
    var on by remember { mutableStateOf(true) }
    if (!still) {
        LaunchedEffect(Unit) {
            while (true) {
                delay(530)
                on = !on
            }
        }
    }
    val (width, height) = with(LocalDensity.current) { (style.fontSize * .6f).toDp() to (style.fontSize * 1.2f).toDp() }
    Box(modifier.padding(start = 1.dp).size(width, height).alpha(if (on) 1f else 0f).background(color))
}

/** A centred message with at most one thing to do about it. */
@Composable
fun Message(
    title: String?,
    text: String?,
    modifier: Modifier = Modifier,
    picture: (@Composable () -> Unit)? = null,
    actions: (@Composable ColumnScope.() -> Unit)? = null,
) = Column(
    modifier.widthIn(max = 420.dp).padding(horizontal = 24.dp, vertical = 24.dp),
    horizontalAlignment = Alignment.CenterHorizontally,
    verticalArrangement = Arrangement.spacedBy(16.dp),
) {
    title?.let {
        Text(
            it,
            Modifier.semantics { heading() },
            style = Linkable.heading,
            color = Linkable.colors.ink,
            textAlign = TextAlign.Center,
        )
    }
    picture?.invoke()
    // Lines of about the same length; a single word on the last one looks forgotten.
    text?.let { Text(it, style = Linkable.support.copy(lineBreak = LineBreak.Heading), color = Linkable.colors.ink2, textAlign = TextAlign.Center) }
    actions?.invoke(this)
}

/** Asks before something that matters. [onDismiss] follows on every answer, after [onConfirm] if that was the answer. */
@Composable
fun ConfirmDialog(
    title: String,
    text: String,
    confirm: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    /** Brick for what cannot be taken back. */
    confirmColor: Color = Linkable.colors.brick,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Linkable.colors.raised,
        title = { Text(title, style = Linkable.heading) },
        text = { Text(text, style = Linkable.row, color = Linkable.colors.ink2) },
        confirmButton = {
            QuietButton(confirm, { onConfirm(); onDismiss() }, color = confirmColor)
        },
        dismissButton = { QuietButton(stringResource(R.string.cancel), onDismiss, color = Linkable.colors.ink) },
    )
}

@Composable
fun SmallIcon(@DrawableRes icon: Int, modifier: Modifier = Modifier, size: Dp = 24.dp, tint: Color = Linkable.colors.ink2) =
    Icon(painterResource(icon), contentDescription = null, modifier = modifier.size(size), tint = tint)

/** A row that opens something. */
@Composable
fun Modifier.rowAction(label: String?, onClick: () -> Unit): Modifier =
    clickable(onClickLabel = label, role = Role.Button, onClick = onClick).sizeIn(minHeight = 56.dp)
