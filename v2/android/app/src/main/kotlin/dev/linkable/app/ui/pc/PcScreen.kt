package dev.linkable.app.ui.pc

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.Asks
import dev.linkable.app.ui.ConfirmDialog
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.NeedRow
import dev.linkable.app.ui.PageFrame
import dev.linkable.app.ui.QuietButton
import dev.linkable.app.ui.SectionTitle
import dev.linkable.app.ui.SmallIcon
import dev.linkable.app.ui.listPadding
import dev.linkable.app.ui.offlineAction
import dev.linkable.app.ui.offlineText
import dev.linkable.app.ui.rowAction
import dev.linkable.app.ui.shortState
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.PairedPc

@Composable
fun PcScreen(
    state: LinkableState,
    linkable: dev.linkable.core.api.Linkable,
    asks: Asks,
    onPair: () -> Unit,
    onLicences: () -> Unit,
    onBack: () -> Unit,
    bottom: Dp,
    modifier: Modifier = Modifier,
) {
    var forgetting by remember { mutableStateOf<PairedPc?>(null) }
    PageFrame(stringResource(R.string.pc_and_settings), modifier, onBack = onBack) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = listPadding(bottom)) {
            items(state.pcs, key = { "pc/" + it.id }) { pc ->
                PcRow(
                    pc = pc,
                    current = pc.id == state.currentPcId,
                    connection = state.connection,
                    onUse = { linkable.selectPc(pc.id) },
                    onReconnect = linkable::reconnect,
                    onPair = onPair,
                    onForget = { forgetting = pc },
                )
            }
            item(key = "pair") { PlainRow(R.drawable.ic_plus, stringResource(R.string.pair_another), onPair) }

            item(key = "phone") {
                Hairline(Modifier.padding(vertical = 8.dp))
                SectionTitle(stringResource(R.string.this_phone))
                val phone = state.phone
                if (!phone.notificationAccess) {
                    NeedRow(stringResource(R.string.ask_access_short), asks.notificationAccess)
                }
                if (!phone.canPostNotifications) {
                    NeedRow(stringResource(R.string.tell_me_terminal), asks.postNotifications)
                }
                if (phone.notificationAccess && phone.canPostNotifications) {
                    Text(
                        stringResource(R.string.all_allowed),
                        Modifier.padding(horizontal = Margin, vertical = 12.dp),
                        style = Linkable.row,
                        color = Linkable.colors.ink,
                    )
                }
            }

            item(key = "about") {
                Hairline(Modifier.padding(vertical = 8.dp))
                Row(
                    Modifier.fillMaxWidth().rowAction(null, onLicences).padding(horizontal = Margin),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                        Text(stringResource(R.string.licences), style = Linkable.row, color = Linkable.colors.ink)
                        Text(
                            stringResource(R.string.version, versionName()),
                            style = Linkable.support,
                            color = Linkable.colors.ink2,
                        )
                    }
                    SmallIcon(R.drawable.ic_chevron, size = 20.dp)
                }
            }
        }
    }
    forgetting?.let { pc ->
        ConfirmDialog(
            title = stringResource(R.string.forget_title, pc.name),
            text = stringResource(R.string.forget_text),
            confirm = stringResource(R.string.forget),
            onConfirm = { linkable.unpair(pc.id) },
            onDismiss = { forgetting = null },
        )
    }
}

@Composable
private fun PcRow(
    pc: PairedPc,
    current: Boolean,
    connection: Connection,
    onUse: () -> Unit,
    onReconnect: () -> Unit,
    onPair: () -> Unit,
    onForget: () -> Unit,
) {
    Column(Modifier.fillMaxWidth().padding(start = Margin, end = 4.dp, top = 4.dp, bottom = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            SmallIcon(R.drawable.ic_pc, tint = if (current) Linkable.colors.petrol else Linkable.colors.ink2)
            Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                Text(pc.name, style = Linkable.row, color = Linkable.colors.ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val offline = connection as? Connection.Offline
                Text(
                    when {
                        !current -> stringResource(R.string.not_in_use)
                        offline != null -> offlineText(offline.reason, pc.name)
                        else -> shortState(connection)
                    },
                    style = Linkable.support,
                    color = Linkable.colors.ink2,
                )
            }
        }
        androidx.compose.foundation.layout.FlowRow(Modifier.padding(start = 28.dp)) {
            if (!current) {
                QuietButton(stringResource(R.string.use), onUse)
            } else if (connection is Connection.Offline) {
                val (action, run) = offlineAction(connection.reason, onReconnect, onPair)
                QuietButton(action, run)
            }
            val forget = stringResource(R.string.forget_title, pc.name)
            QuietButton(
                stringResource(R.string.forget),
                onForget,
                Modifier.semantics { contentDescription = forget },
                // Quiet here; the question that follows is where it gets serious.
                color = Linkable.colors.ink2,
            )
        }
    }
}

@Composable
private fun PlainRow(icon: Int, text: String, onClick: () -> Unit) = Row(
    Modifier.fillMaxWidth().rowAction(null, onClick).padding(horizontal = Margin),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(16.dp),
) {
    SmallIcon(icon, tint = Linkable.colors.petrol)
    Text(text, style = Linkable.row, color = Linkable.colors.ink)
}

@Composable
private fun versionName(): String {
    val context = LocalContext.current
    return remember(context) {
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty()
    }
}
