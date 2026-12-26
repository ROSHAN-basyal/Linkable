package dev.linkable.app.terminal

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import dev.linkable.app.R
import dev.linkable.app.ui.ConfirmDialog
import dev.linkable.app.ui.Cursor
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.IconAction
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.QuietButton
import dev.linkable.app.ui.openFirst
import dev.linkable.app.ui.pcName
import dev.linkable.app.ui.shortState
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.app.ui.theme.SlabColors
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.TerminalInfo
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Why the terminal is not simply live, and what to do about it. [after] keeps short moments from flickering. */
class Notice(val text: String, val action: String? = null, val after: Long = 0, val run: () -> Unit = {})

/** Takes the place of the key row, whose keys would do nothing now. So it never covers what the terminal says. */
@Composable
fun NoticeBar(notice: Notice, compact: Boolean, modifier: Modifier = Modifier) {
    val stacked = LocalDensity.current.fontScale >= LARGE_TEXT && notice.action != null && !compact
    Column(modifier.fillMaxWidth().background(Linkable.colors.sunk).semantics { liveRegion = LiveRegionMode.Polite }) {
        Hairline()
        Row(
            Modifier.fillMaxWidth().heightIn(min = keyRowHeight(compact)).padding(start = Margin, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(notice.text, Modifier.weight(1f).padding(vertical = 6.dp), style = Linkable.support, color = Linkable.colors.ink)
            if (!stacked) notice.action?.let { QuietButton(it, notice.run) }
        }
        if (stacked) notice.action?.let { QuietButton(it, notice.run, Modifier.padding(start = 4.dp)) }
    }
}

/** The notice once it has lasted long enough to be worth reading. */
@Composable
fun lasting(notice: Notice?): Notice? {
    var shown by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(notice?.text) {
        shown = null
        if (notice != null) {
            delay(notice.after)
            shown = notice.text
        }
    }
    return notice?.takeIf { it.text == shown }
}

private const val LARGE_TEXT = 1.5f

@Composable
fun Opening(colors: SlabColors) {
    var late by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(NOTICE_DELAY_MS)
        late = true
    }
    // Where the first line of the terminal will be.
    Box(Modifier.fillMaxSize().background(colors.ground).padding(horizontal = 4.dp)) {
        if (late) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.opening) + " ", style = Linkable.mono, color = colors.dim)
                Cursor(Linkable.mono, color = colors.cursor)
            }
        }
    }
}

@Composable
fun TerminalMenu(
    state: LinkableState,
    env: TerminalsEnvironment,
    session: TerminalSession?,
    onEnd: () -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    // As low as the names on the tabs, which leave room for the round corners above them.
    Box(Modifier.padding(end = 4.dp).offset(y = 4.dp)) {
        IconAction(R.drawable.ic_more, stringResource(R.string.terminal_menu), { open = true })
        DropdownMenu(open, { open = false }, Modifier.widthIn(min = 240.dp), DpOffset((-4).dp, 0.dp), containerColor = Linkable.colors.raised) {
            // The menu's own items start here.
            TextSizeRow(env.fontSp) {
                session?.fitToPhone = false
                env.onFontSize(it)
            }
            if (session?.grid != null) {
                DropdownMenuItem(
                    text = {
                        Text(stringResource(if (session.fitToPhone) R.string.actual_size else R.string.fit_to_phone), style = Linkable.row)
                    },
                    onClick = {
                        session.fitToPhone = !session.fitToPhone
                        open = false
                    },
                    modifier = Modifier.heightIn(min = 48.dp),
                )
            }
            DropdownMenuItem(
                text = { Text(stringResource(R.string.end_terminal), style = Linkable.row, color = Linkable.colors.brick) },
                onClick = { open = false; onEnd() },
                modifier = Modifier.heightIn(min = 48.dp),
            )
            Hairline(Modifier.padding(vertical = 4.dp))
            DropdownMenuItem(
                text = {
                    Column(Modifier.padding(vertical = 4.dp)) {
                        Text(state.pcName(), style = Linkable.row, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(shortState(state.connection), style = Linkable.support, color = Linkable.colors.ink2)
                    }
                },
                onClick = { open = false; env.onOpenPc() },
            )
        }
    }
}

@Composable
private fun TextSizeRow(fontSp: Float, onFontSize: (Float) -> Unit) {
    val locale = LocalConfiguration.current.locales[0]
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 12.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.text_size), Modifier.weight(1f), style = Linkable.row, color = Linkable.colors.ink)
        IconAction(R.drawable.ic_minus, stringResource(R.string.smaller), { onFontSize(fontSp - 1f) })
        val shown = if (fontSp % 1f == 0f) fontSp.toInt().toString() else String.format(locale, "%.1f", fontSp)
        Text(shown, style = Linkable.support, color = Linkable.colors.ink)
        IconAction(R.drawable.ic_plus, stringResource(R.string.larger), { onFontSize(fontSp + 1f) })
    }
}

@Composable
fun EndDialog(terminal: TerminalInfo?, onEnd: () -> Unit, onDismiss: () -> Unit) {
    if (terminal == null) return
    val (folder, program) = tabName(terminal)
    ConfirmDialog(
        title = stringResource(R.string.end_title),
        text = if (program == null) stringResource(R.string.end_text_one, folder) else stringResource(R.string.end_text, program, folder),
        confirm = stringResource(R.string.end),
        onConfirm = onEnd,
        onDismiss = onDismiss,
    )
}

@Composable
fun PasteDialog(lines: Int, onAnswer: (Boolean) -> Unit) = ConfirmDialog(
    title = pluralStringResource(R.plurals.paste_lines, lines, lines),
    text = stringResource(R.string.paste_lines_text),
    confirm = stringResource(R.string.key_paste),
    confirmColor = Linkable.colors.petrol,
    onConfirm = { onAnswer(true) },
    onDismiss = { onAnswer(false) },
)

/** Shows where a link really goes first: a program can put any address behind any text. */
@Composable
fun LinkDialog(address: String, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val uri = remember(address) { webAddress(address) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Linkable.colors.raised,
        title = { Text(stringResource(R.string.link_title), style = Linkable.heading) },
        text = {
            Text(address, style = Linkable.mono, color = Linkable.colors.ink2, maxLines = 8, overflow = TextOverflow.Ellipsis)
        },
        confirmButton = {
            if (uri != null) {
                QuietButton(stringResource(R.string.open), {
                    onDismiss()
                    context.openFirst(Intent(Intent.ACTION_VIEW, uri))
                })
            }
        },
        dismissButton = {
            QuietButton(stringResource(R.string.copy), {
                scope.launch {
                    clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("link", address)))
                    onDismiss()
                }
            }, color = Linkable.colors.ink)
        },
    )
}

/** Only web pages: other schemes could make another app on the phone do something. */
internal fun webAddress(address: String): Uri? {
    val uri = address.trim().toUri()
    return uri.takeIf { it.scheme?.lowercase() in setOf("http", "https") && !it.host.isNullOrBlank() }
}
