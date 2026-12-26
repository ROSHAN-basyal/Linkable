package dev.linkable.app.ui.files

import android.text.format.DateUtils
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.Formats
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.IconAction
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.Message
import dev.linkable.app.ui.PageFrame
import dev.linkable.app.ui.PcButton
import dev.linkable.app.ui.PrimaryButton
import dev.linkable.app.ui.QuietButton
import dev.linkable.app.ui.SmallIcon
import dev.linkable.app.ui.offlineAction
import dev.linkable.app.ui.offlineText
import dev.linkable.app.ui.pcName
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.TransferDirection
import dev.linkable.core.api.TransferInfo
import dev.linkable.core.api.TransferState

@Composable
fun FilesScreen(
    state: LinkableState,
    linkable: dev.linkable.core.api.Linkable,
    onOpenPc: () -> Unit,
    onPair: () -> Unit,
    bottom: Dp,
    modifier: Modifier = Modifier,
) {
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) linkable.sendFiles(uris.map { it.toString() })
    }
    val pc = state.pcName()
    val allowed = (state.connection as? Connection.Connected)?.allowed?.files != false
    val transfers = state.transfers.sortedWith(compareBy<TransferInfo> { !it.state.running }.thenByDescending { it.time })

    PageFrame(
        title = stringResource(R.string.files),
        modifier = modifier,
        trailing = { PcButton(pc, state.connection, onOpenPc) },
    ) {
        Column(Modifier.fillMaxSize()) {
            (state.connection as? Connection.Offline)?.let { offline ->
                val (action, run) = offlineAction(offline.reason, linkable::reconnect, onPair)
                Row(
                    Modifier.fillMaxWidth().padding(start = Margin, end = 4.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(offlineText(offline.reason, pc), Modifier.weight(1f), style = Linkable.support, color = Linkable.colors.ink2)
                    QuietButton(action, run)
                }
                Hairline()
            }
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                when {
                    !allowed -> Message(stringResource(R.string.files_off), stringResource(R.string.files_off_help, pc))
                    transfers.isEmpty() -> Message(null, stringResource(R.string.files_empty))
                    else -> TransferList(transfers, state.connection is Connection.Connected, pc, linkable)
                }
            }
            if (allowed) {
                PrimaryButton(
                    stringResource(R.string.send_files),
                    onClick = { picker.launch(arrayOf("*/*")) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = Margin, end = Margin, top = 8.dp, bottom = bottom + 12.dp),
                )
            }
        }
    }
}

@Composable
private fun TransferList(
    transfers: List<TransferInfo>,
    connected: Boolean,
    pc: String,
    linkable: dev.linkable.core.api.Linkable,
) = LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 8.dp)) {
    items(transfers, key = { it.id }) { transfer ->
        Column(Modifier.animateItem()) {
            TransferRow(transfer, connected, pc, linkable)
            Hairline(Modifier.padding(start = 56.dp))
        }
    }
    if (transfers.any { !it.state.running }) {
        item(key = "clear") {
            QuietButton(
                stringResource(R.string.clear_finished),
                linkable::clearFinishedTransfers,
                Modifier.padding(start = 44.dp),
            )
        }
    }
}

@Composable
private fun TransferRow(
    transfer: TransferInfo,
    connected: Boolean,
    pc: String,
    linkable: dev.linkable.core.api.Linkable,
) {
    val sending = transfer.direction == TransferDirection.ToPc
    val hasAction = transfer.state.running || transfer.state == TransferState.Failed
    val opens = transfer.state == TransferState.Done && transfer.canOpen
    val direction = stringResource(if (sending) R.string.to_pc else R.string.from_pc, pc)
    Row(
        Modifier
            .fillMaxWidth()
            .then(
                if (opens) {
                    Modifier.clickable(role = Role.Button, onClickLabel = stringResource(R.string.open)) {
                        linkable.openTransfer(transfer.id)
                    }
                } else {
                    Modifier
                },
            )
            .heightIn(min = 64.dp)
            .padding(start = Margin, end = if (hasAction) 4.dp else Margin, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        SmallIcon(
            if (sending) R.drawable.ic_up else R.drawable.ic_down,
            Modifier.semantics { contentDescription = direction },
            tint = if (transfer.state.running) Linkable.colors.petrol else Linkable.colors.ink2,
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                transfer.name,
                style = Linkable.row,
                color = Linkable.colors.ink,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
            )
            Text(
                statusText(transfer, connected, pc),
                style = Linkable.support,
                color = if (transfer.state == TransferState.Failed) Linkable.colors.brick else Linkable.colors.ink2,
            )
            if (transfer.state.running) TransferProgress(transfer, connected)
        }
        when {
            transfer.state.running -> IconAction(
                R.drawable.ic_close,
                stringResource(R.string.cancel_file, transfer.name),
                { linkable.cancelTransfer(transfer.id) },
            )
            // The whole row opens it; the word only says so.
            opens -> Text(
                stringResource(R.string.open),
                Modifier.clearAndSetSemantics {},
                style = Linkable.button,
                color = Linkable.colors.petrol,
            )
            transfer.state == TransferState.Failed ->
                QuietButton(stringResource(R.string.retry), { linkable.retryTransfer(transfer.id) })
        }
    }
}

@Composable
private fun TransferProgress(transfer: TransferInfo, connected: Boolean) {
    val percent = Formats.percent(transfer.done, transfer.size)
    val modifier = Modifier.fillMaxWidth().padding(top = 6.dp, end = 12.dp)
    val track = Linkable.colors.line
    if (percent == null && transfer.state == TransferState.Active && connected) {
        LinearProgressIndicator(modifier, trackColor = track, strokeCap = StrokeCap.Butt, gapSize = 0.dp)
    } else {
        LinearProgressIndicator(
            progress = { percent ?: 0f },
            modifier = modifier,
            trackColor = track,
            strokeCap = StrokeCap.Butt,
            gapSize = 0.dp,
            drawStopIndicator = {},
        )
    }
}

@Composable
private fun statusText(transfer: TransferInfo, connected: Boolean, pc: String): String {
    val locale = LocalConfiguration.current.locales[0]
    val context = LocalContext.current
    val size = transfer.size
    return when (transfer.state) {
        TransferState.Waiting, TransferState.Active -> when {
            !connected -> stringResource(R.string.continues_when_connected)
            transfer.state == TransferState.Waiting -> stringResource(R.string.waiting)
            else -> {
                val amount = if (size == null) {
                    Formats.size(transfer.done, locale)
                } else {
                    val pattern = stringResource(R.string.amount_of)
                    Formats.progress(transfer.done, size, locale) { done, all -> String.format(locale, pattern, done, all) }
                }
                val speed = transfer.bytesPerSecond?.takeIf { it > 0 }?.let {
                    stringResource(R.string.per_second, Formats.size(it, locale))
                }
                val left = Formats.secondsLeft(transfer.done, size, transfer.bytesPerSecond)?.let { timeLeft(it) }
                listOfNotNull(amount, speed, left).joinToString(" · ")
            }
        }
        TransferState.Done -> {
            val time = DateUtils.formatDateTime(
                context,
                transfer.time,
                if (DateUtils.isToday(transfer.time)) DateUtils.FORMAT_SHOW_TIME else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_ALL,
            )
            val where = stringResource(
                if (transfer.direction == TransferDirection.ToPc) R.string.sent_to_pc else R.string.from_pc,
                pc,
            )
            "$where · $time"
        }
        TransferState.Failed -> transfer.error?.ifBlank { null } ?: stringResource(R.string.transfer_failed)
        TransferState.Cancelled -> stringResource(R.string.cancelled)
    }
}

@Composable
private fun timeLeft(seconds: Long): String = when {
    seconds < 60 -> pluralStringResource(R.plurals.seconds_left, seconds.toInt(), seconds.toInt())
    seconds < 3600 -> ((seconds + 59) / 60).toInt().let { pluralStringResource(R.plurals.minutes_left, it, it) }
    else -> stringResource(R.string.over_an_hour_left)
}

private val TransferState.running get() = this == TransferState.Waiting || this == TransferState.Active
