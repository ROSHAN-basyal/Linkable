package dev.linkable.app.ui.pairing

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.Asks
import dev.linkable.app.ui.CommandSlab
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.IconAction
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.NeedRow
import dev.linkable.app.ui.PrimaryButton
import dev.linkable.app.ui.QuietButton
import dev.linkable.app.ui.SecondaryButton
import dev.linkable.app.ui.Slab
import dev.linkable.app.ui.SmallIcon
import dev.linkable.app.ui.rowAction
import dev.linkable.app.ui.theme.DarkSlab
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.FoundPc
import dev.linkable.core.api.PairingError
import dev.linkable.core.api.PairingState
import dev.linkable.core.api.PhoneStatus
import kotlinx.coroutines.delay

/** From nothing to a connected PC, on as few pages as that takes. */
@Composable
fun PairingScreen(
    pairing: PairingState,
    phone: PhoneStatus,
    linkable: dev.linkable.core.api.Linkable,
    asks: Asks,
    canLeave: Boolean,
    onDone: () -> Unit,
) {
    DisposableEffect(linkable) {
        linkable.startPairingSearch()
        onDispose { linkable.stopPairingSearch() }
    }
    val leave = {
        linkable.cancelPairing()
        onDone()
    }
    val restart = {
        linkable.cancelPairing()
        linkable.startPairingSearch()
    }
    var typing by rememberSaveable { mutableStateOf(false) }
    var address by rememberSaveable { mutableStateOf("") }
    val searching = pairing == PairingState.Idle || pairing is PairingState.Searching
    val back: (() -> Unit)? = when {
        pairing is PairingState.Done -> null
        !searching -> restart
        typing -> ({ typing = false })
        canLeave -> leave
        else -> null
    }
    BackHandler(enabled = back != null) { back?.invoke() }

    when (pairing) {
        PairingState.Idle, is PairingState.Searching -> if (typing) {
            val connect = { if (address.isNotBlank()) linkable.pairByAddress(address.trim()) }
            Page(back, bottom = {
                PrimaryButton(stringResource(R.string.connect), connect, Modifier.fillMaxWidth(), enabled = address.isNotBlank())
            }) { Address(address, { address = it }, connect) }
        } else {
            Page(back) {
                Search((pairing as? PairingState.Searching)?.found.orEmpty(), linkable::pair, onAddress = { typing = true })
            }
        }
        is PairingState.Working -> Page(back) { Working(pairing.pcName) }
        is PairingState.Compare -> Page(back) { Compare(pairing, linkable) }
        is PairingState.Done -> {
            val ready = phone.notificationAccess && phone.canPostNotifications
            Page(back, bottom = {
                if (ready) {
                    PrimaryButton(stringResource(R.string.continue_), leave, Modifier.fillMaxWidth())
                } else {
                    SecondaryButton(stringResource(R.string.later), leave, Modifier.fillMaxWidth())
                }
            }) { Done(pairing.pcName, phone, asks) }
        }
        is PairingState.Failed -> Page(back) { Failed(pairing.reason, restart) }
    }
}

/** What matters most stays at the bottom edge, however long the page and however low the window. */
@Composable
private fun Page(onBack: (() -> Unit)?, bottom: (@Composable () -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) = Box(
    Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing),
    contentAlignment = Alignment.TopCenter,
) {
    Column(Modifier.widthIn(max = 480.dp).fillMaxSize()) {
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) {
            if (onBack != null) {
                IconAction(R.drawable.ic_back, stringResource(R.string.back), onBack, Modifier.padding(4.dp))
            } else {
                Spacer(Modifier.height(56.dp))
            }
            content()
        }
        bottom?.let { Box(Modifier.padding(horizontal = Margin, vertical = 12.dp)) { it() } }
    }
}

@Composable
private fun Title(text: String) = Text(
    text,
    Modifier.fillMaxWidth().padding(horizontal = Margin, vertical = 8.dp).semantics { heading() },
    style = Linkable.title,
    color = Linkable.colors.ink,
)

@Composable
private fun Line(text: String, modifier: Modifier = Modifier) = Text(
    text,
    modifier.fillMaxWidth().padding(horizontal = Margin),
    style = Linkable.row,
    color = Linkable.colors.ink2,
)

@Composable
private fun ColumnScope.PairCommand() =
    CommandSlab("linkable pair", Modifier.align(Alignment.CenterHorizontally).padding(horizontal = Margin, vertical = 24.dp))

@Composable
private fun ColumnScope.Search(found: List<FoundPc>, onPick: (FoundPc) -> Unit, onAddress: () -> Unit) {
    val ready = found.any { it.ready }
    if (ready) {
        // The command has been typed; now only the choice is left.
        Title(stringResource(R.string.choose_pc))
        Spacer(Modifier.height(8.dp))
    } else {
        Title(stringResource(R.string.pair_title))
        Line(stringResource(R.string.pair_intro))
        PairCommand()
        Line(stringResource(R.string.pair_alternative))
        Spacer(Modifier.height(24.dp))
    }
    Hairline()
    for (pc in found.sortedByDescending { it.ready }) FoundRow(pc) { onPick(pc) }
    if (!ready) Looking(nothingYet = found.isEmpty())
    Hairline()
    QuietButton(stringResource(R.string.enter_address), onAddress, Modifier.padding(4.dp))
}

@Composable
private fun Looking(nothingYet: Boolean) {
    var long by remember { mutableStateOf(false) }
    LaunchedEffect(nothingYet) {
        long = false
        if (nothingYet) {
            delay(PATIENCE_MS)
            long = true
        }
    }
    Row(
        Modifier.heightIn(min = 56.dp).padding(horizontal = Margin, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        CircularProgressIndicator(Modifier.padding(2.dp).size(20.dp), strokeWidth = 2.dp)
        Text(
            stringResource(if (long) R.string.looking_long else R.string.looking),
            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            style = Linkable.row,
            color = Linkable.colors.ink2,
        )
    }
}

@Composable
private fun FoundRow(pc: FoundPc, onPick: () -> Unit) = Row(
    Modifier
        .fillMaxWidth()
        .then(if (pc.ready) Modifier.rowAction(stringResource(R.string.pair), onPick) else Modifier.heightIn(min = 56.dp))
        .padding(horizontal = Margin, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(16.dp),
) {
    SmallIcon(R.drawable.ic_pc, tint = if (pc.ready) Linkable.colors.petrol else Linkable.colors.ink2)
    Column(Modifier.weight(1f)) {
        Text(pc.name.ifBlank { pc.address }, style = Linkable.row, color = if (pc.ready) Linkable.colors.ink else Linkable.colors.ink2)
        if (!pc.ready) Text(stringResource(R.string.not_open_for_pairing), style = Linkable.support, color = Linkable.colors.ink2)
    }
    if (pc.ready) SmallIcon(R.drawable.ic_chevron, size = 20.dp)
}

/** For networks where the search finds nothing. */
@Composable
private fun Address(address: String, onChange: (String) -> Unit, onConnect: () -> Unit) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Title(stringResource(R.string.address_title))
    Line(stringResource(R.string.address_help))
    OutlinedTextField(
        value = address,
        onValueChange = { onChange(it.take(MAX_ADDRESS)) },
        modifier = Modifier.fillMaxWidth().padding(horizontal = Margin, vertical = 16.dp).focusRequester(focus),
        singleLine = true,
        placeholder = { Text(stringResource(R.string.address_example), style = Linkable.row) },
        textStyle = Linkable.row,
        shape = Linkable.control,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
        keyboardActions = KeyboardActions(onGo = { onConnect() }),
    )
}

@Composable
private fun Working(pc: String) {
    Title(stringResource(R.string.pairing_with, pc))
    CircularProgressIndicator(Modifier.padding(Margin), strokeWidth = 3.dp)
}

@Composable
private fun ColumnScope.Compare(state: PairingState.Compare, linkable: dev.linkable.core.api.Linkable) {
    Title(stringResource(if (state.confirmed) R.string.confirm_on_pc else R.string.compare_title, state.pcName))
    val digits = state.code.filter { it.isDigit() }
    Slab(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = Margin, vertical = 24.dp)
            // Read digit by digit; "one hundred twenty-three thousand" cannot be compared.
            .clearAndSetSemantics { contentDescription = digits.toCharArray().joinToString(" ") },
    ) {
        Text(
            digits.chunked(3).joinToString(" "),
            style = Linkable.code,
            color = DarkSlab.text,
            maxLines = 1,
            softWrap = false,
        )
    }
    if (state.confirmed) {
        Line(stringResource(R.string.confirm_help), Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    } else {
        Row(
            Modifier.fillMaxWidth().height(IntrinsicSize.Max).padding(horizontal = Margin),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            SecondaryButton(stringResource(R.string.no), linkable::cancelPairing, Modifier.weight(1f).fillMaxHeight())
            PrimaryButton(stringResource(R.string.yes_same), linkable::confirmPairing, Modifier.weight(1f).fillMaxHeight())
        }
    }
}

@Composable
private fun Done(pc: String, phone: PhoneStatus, asks: Asks) {
    // What was missing at first stays in the list, with a tick once it is allowed.
    val first = remember { phone }
    Title(stringResource(R.string.connected_to, pc))
    if (first.notificationAccess && first.canPostNotifications) return
    Line(stringResource(R.string.optional_asks))
    Spacer(Modifier.height(16.dp))
    Hairline()
    if (!first.notificationAccess) {
        NeedRow(stringResource(R.string.ask_access, pc), asks.notificationAccess, allowed = phone.notificationAccess)
        Hairline()
    }
    if (!first.canPostNotifications) {
        NeedRow(stringResource(R.string.tell_me_terminal), asks.postNotifications, allowed = phone.canPostNotifications)
        Hairline()
    }
}

@Composable
private fun ColumnScope.Failed(reason: PairingError, onRetry: () -> Unit) {
    Title(stringResource(R.string.not_paired))
    Line(
        stringResource(
            when (reason) {
                PairingError.NotOpenOnPc -> R.string.pair_not_open
                PairingError.Busy -> R.string.pair_busy
                PairingError.Declined -> R.string.pair_declined
                PairingError.TimedOut -> R.string.pair_timed_out
                PairingError.Unreachable -> R.string.pair_unreachable
                PairingError.WrongVersion -> R.string.pair_version
                PairingError.Failed -> R.string.pair_failed
            },
        ),
    )
    if (reason == PairingError.NotOpenOnPc) PairCommand() else Spacer(Modifier.height(24.dp))
    PrimaryButton(stringResource(R.string.try_again), onRetry, Modifier.fillMaxWidth().padding(horizontal = Margin))
}

private const val MAX_ADDRESS = 100
private const val PATIENCE_MS = 10_000L
