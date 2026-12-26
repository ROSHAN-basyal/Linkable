package dev.linkable.app.ui

import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.linkable.app.R
import dev.linkable.app.terminal.TerminalScreens
import dev.linkable.app.terminal.TerminalsEnvironment
import dev.linkable.app.terminal.TerminalsScreen
import dev.linkable.app.terminal.rememberTerminals
import dev.linkable.app.ui.files.FilesScreen
import dev.linkable.app.ui.notifications.NotificationsScreen
import dev.linkable.app.ui.pairing.PairingScreen
import dev.linkable.app.ui.pc.LicencesScreen
import dev.linkable.app.ui.pc.PcScreen
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.UiEvent
import kotlinx.coroutines.launch

enum class Place(@DrawableRes val icon: Int, @StringRes val label: Int) {
    Terminals(R.drawable.ic_terminal, R.string.terminals),
    Files(R.drawable.ic_files, R.string.files),
    Notifications(R.drawable.ic_bell, R.string.notifications),
}

/** Pages that lie on top of a place and go away with Back. */
enum class Above { Pc, Licences }

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LinkableApp(
    linkable: dev.linkable.core.api.Linkable,
    preferences: Preferences,
    screens: TerminalScreens,
    openTerminal: String? = null,
    onTerminalOpened: () -> Unit = {},
) {
    val state by linkable.state.collectAsStateWithLifecycle()
    val asks = rememberAsks(linkable)
    val messages = remember { SnackbarHostState() }
    var place by rememberSaveable { mutableStateOf(Place.Terminals) }
    var above by rememberSaveable { mutableStateOf<Above?>(null) }
    var pairing by rememberSaveable { mutableStateOf(false) }
    var started by remember { mutableStateOf(false) }

    LifecycleStartEffect(linkable) {
        started = true
        linkable.setAppVisible(true)
        onStopOrDispose {
            started = false
            linkable.setAppVisible(false)
        }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { linkable.refreshPhoneStatus() }

    val terminalsVisible = started && !pairing && above == null && place == Place.Terminals
    val terminals = rememberTerminals(linkable, screens, terminalsVisible)

    fun show(terminal: String) {
        terminals.wanted = terminal
        place = Place.Terminals
        above = null
    }
    LaunchedEffect(openTerminal) {
        if (openTerminal != null) {
            show(openTerminal)
            onTerminalOpened()
        }
    }
    LaunchedEffect(linkable) {
        linkable.events.collect { event ->
            when (event) {
                is UiEvent.OpenTerminal -> show(event.id)
                is UiEvent.Message -> {
                    messages.currentSnackbarData?.dismiss()
                    // Showing waits until it is gone again; the next event must not wait with it.
                    launch { messages.showSnackbar(event.text) }
                }
            }
        }
    }
    LaunchedEffect(state.loaded, state.pcs.isEmpty()) { if (state.loaded && state.pcs.isEmpty()) pairing = true }

    BackHandler(enabled = !pairing && (above != null || place != Place.Terminals)) {
        when (above) {
            Above.Licences -> above = Above.Pc
            Above.Pc -> above = null
            null -> place = Place.Terminals
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize().background(Linkable.colors.ground)) {
        val low = maxHeight < 480.dp
        val rail = maxWidth >= 600.dp || maxWidth > maxHeight
        // On a low window the keyboard would cut the rail in half, and typing needs all the room there is.
        val showRail = rail && !(low && WindowInsets.isImeVisible)
        val system = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
        val barHeight = with(LocalDensity.current) { maxOf(60.dp, 34.dp + 22.dp * minOf(fontScale, MAX_BAR_SCALE)) }
        when {
            !state.loaded -> Unit
            pairing -> PairingScreen(
                pairing = state.pairing,
                phone = state.phone,
                linkable = linkable,
                asks = asks,
                canLeave = state.pcs.isNotEmpty(),
                onDone = {
                    pairing = false
                    above = null
                    place = Place.Terminals
                },
            )
            else -> {
                val bottom = if (rail) system else system + barHeight
                Row(Modifier.fillMaxSize()) {
                    if (showRail) Rail(place.takeIf { above == null }, state) { place = it; above = null }
                    Box(Modifier.weight(1f).fillMaxHeight()) {
                        val openPc = { above = Above.Pc }
                        when (above) {
                            Above.Pc -> PcScreen(
                                state, linkable, asks,
                                onPair = { pairing = true },
                                onLicences = { above = Above.Licences },
                                onBack = { above = null },
                                bottom = bottom,
                            )
                            Above.Licences -> LicencesScreen({ above = Above.Pc }, bottom)
                            null -> when (place) {
                                Place.Terminals -> TerminalsScreen(
                                    state,
                                    terminals,
                                    active = terminalsVisible,
                                    TerminalsEnvironment(
                                        linkable = linkable,
                                        fontSp = preferences.fontSp,
                                        onFontSize = { preferences.fontSp = it },
                                        onOpenPc = openPc,
                                        onPair = { pairing = true },
                                        bottom = bottom,
                                        low = low,
                                    ),
                                )
                                Place.Files -> FilesScreen(state, linkable, openPc, onPair = { pairing = true }, bottom)
                                Place.Notifications -> NotificationsScreen(state, linkable, asks, openPc, bottom)
                            }
                        }
                    }
                }
                if (!rail) {
                    BottomBar(place.takeIf { above == null }, state, barHeight, Modifier.align(Alignment.BottomCenter)) {
                        place = it
                        above = null
                    }
                }
            }
        }
        SnackbarHost(
            messages,
            Modifier
                .align(Alignment.BottomCenter)
                .windowInsetsPadding(WindowInsets.safeDrawing.union(WindowInsets(bottom = if (rail || pairing) 0.dp else system + barHeight))),
        ) { Snackbar(it, shape = Linkable.control) }
    }
    state.agentPrompt?.let { prompt ->
        AgentQuestionDialog(prompt) { choice, text -> linkable.answerAgent(prompt, choice, text) }
    }
}

private const val MAX_BAR_SCALE = 1.35f

@Composable
private fun BottomBar(
    current: Place?,
    state: LinkableState,
    height: androidx.compose.ui.unit.Dp,
    modifier: Modifier,
    onGo: (Place) -> Unit,
) = Column(modifier.fillMaxWidth().background(Linkable.colors.sunk)) {
    Hairline()
    Row(
        Modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.navigationBars)
            .height(height)
            .selectableGroup(),
    ) {
        Place.entries.forEach { BarItem(it, it == current, state, Modifier.weight(1f).fillMaxHeight()) { onGo(it) } }
    }
}

@Composable
private fun Rail(current: Place?, state: LinkableState, onGo: (Place) -> Unit) {
    val line = Linkable.colors.line
    Column(
        Modifier
            .fillMaxHeight()
            .background(Linkable.colors.sunk)
            .drawBehind { drawLine(line, Offset(size.width, 0f), Offset(size.width, size.height), 1.dp.toPx()) }
            // The keyboard covers the rail, as it covers the bar; moving it out of the way would only distract.
            .windowInsetsPadding(WindowInsets.systemBars.union(WindowInsets.displayCutout).only(WindowInsetsSides.Start + WindowInsetsSides.Vertical))
            .width(84.dp)
            .selectableGroup(),
        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    ) {
        Place.entries.forEach { BarItem(it, it == current, state, Modifier.fillMaxWidth().height(68.dp)) { onGo(it) } }
    }
}

@Composable
private fun BarItem(place: Place, selected: Boolean, state: LinkableState, modifier: Modifier, onClick: () -> Unit) {
    val colors = Linkable.colors
    val refused = (state.connection as? Connection.Connected)?.allowed?.terminals == false
    // On the page itself the tabs already say it.
    val waiting = if (place == Place.Terminals && !selected && !refused) state.terminals.count { it.attention } else 0
    val waitingText = if (waiting > 0) pluralStringResource(R.plurals.terminals_need_you, waiting, waiting) else null
    val tint = if (selected) colors.petrol else colors.ink2
    val scale = minOf(1f, MAX_BAR_SCALE / LocalDensity.current.fontScale)
    Column(
        modifier
            .selectable(selected, role = Role.Tab, onClick = onClick)
            .semantics { waitingText?.let { stateDescription = it } }
            .padding(vertical = 6.dp, horizontal = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
    ) {
        Box {
            SmallIcon(place.icon, tint = tint)
            if (waiting > 0) SignalDot(Modifier.align(Alignment.TopEnd).offset(x = 5.dp, y = (-2).dp))
        }
        Text(
            stringResource(place.label),
            // The same size for all three, so it stops growing where the longest word would no longer fit.
            style = Linkable.label.copy(fontSize = Linkable.label.fontSize * scale),
            color = tint,
            maxLines = 1,
            softWrap = false,
        )
    }
}
