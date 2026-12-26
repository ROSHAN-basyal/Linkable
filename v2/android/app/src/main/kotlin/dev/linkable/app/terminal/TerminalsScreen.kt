package dev.linkable.app.terminal

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.linkable.app.R
import dev.linkable.app.terminal.input.CtrlKey
import dev.linkable.app.terminal.input.Key
import dev.linkable.app.terminal.input.Modifiers
import dev.linkable.app.terminal.input.TerminalInputView
import dev.linkable.app.ui.CommandSlab
import dev.linkable.app.ui.Message
import dev.linkable.app.ui.PageFrame
import dev.linkable.app.ui.PcButton
import dev.linkable.app.ui.PrimaryButton
import dev.linkable.app.ui.offlineAction
import dev.linkable.app.ui.offlineHelp
import dev.linkable.app.ui.offlineText
import dev.linkable.app.ui.offlineTitle
import dev.linkable.app.ui.pcName
import dev.linkable.app.ui.readClipboard
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.app.ui.theme.slabFor
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.TerminalStatus.Phase
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** What the terminals need from the app around them. */
class TerminalsEnvironment(
    val linkable: dev.linkable.core.api.Linkable,
    val fontSp: Float,
    val onFontSize: (Float) -> Unit,
    val onOpenPc: () -> Unit,
    val onPair: () -> Unit,
    /** Space at the bottom that belongs to the app's bar and the system's. */
    val bottom: Dp,
    /** A window that is not high, such as a phone on its side. */
    val low: Boolean,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalsScreen(state: LinkableState, holder: TerminalsHolder, active: Boolean, env: TerminalsEnvironment) {
    val typing = WindowInsets.isImeVisible
    LaunchedEffect(state.terminals, state.connection, state.currentPcId) { holder.update(state, typing) }

    val terminals = holder.terminals
    val refused = (state.connection as? Connection.Connected)?.allowed?.terminals == false
    if (terminals.isEmpty() || refused) {
        NoTerminals(state, refused, env)
        return
    }

    // Terminals run left to right in every language.
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        val pager = rememberPagerState(
            initialPage = terminals.indexOfFirst { it.id == (holder.wanted ?: holder.currentId) }.coerceAtLeast(0),
        ) { holder.terminals.size }
        OpenTerminals(state, holder, pager, active, typing, env)
    }
}

@Composable
private fun OpenTerminals(
    state: LinkableState,
    holder: TerminalsHolder,
    pager: PagerState,
    active: Boolean,
    typing: Boolean,
    env: TerminalsEnvironment,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val terminals = holder.terminals
    val input = remember(context) { TerminalInputView(context) }
    var ctrl by remember { mutableStateOf(CtrlKey.Off) }
    var ending by remember { mutableStateOf<String?>(null) }
    var link by remember { mutableStateOf<String?>(null) }
    var question by remember { mutableStateOf<PasteQuestion?>(null) }

    val front = remember(pager, holder) { FrontPage(pager, holder) }
    val inView = front.inView()
    // Typing goes to where the pages are heading, never to one that only passes by.
    val current = terminals.firstOrNull { it.id == front.heading } ?: inView
    val session = current?.let { holder.sessions[it.id] }
    val connected = state.connection is Connection.Connected

    LaunchedEffect(terminals, inView?.id, current?.id, active) {
        if (active) holder.sessions.show(terminals, setOfNotNull(inView?.id, current?.id))
    }
    LaunchedEffect(front) { front.settled.collect(holder::settledOn) }
    LaunchedEffect(holder.currentId, active, session) { if (active) holder.sessions.activate(holder.currentId) }
    LaunchedEffect(holder.wanted, terminals) {
        val wanted = holder.wanted?.takeIf { id -> terminals.any { it.id == id } } ?: return@LaunchedEffect
        holder.wanted = null
        // Not in this effect: it starts again, and stops what it was doing, now that nothing is wanted any more.
        scope.launch { front.turnTo(wanted) }
    }
    LaunchedEffect(session, session?.kind) { input.setTarget(session) }
    LaunchedEffect(session) {
        // Once the connection breaks or someone types on the PC, nobody here knows what is on the line.
        session?.status?.map { (it.phase == Phase.Live) to it.pcInput }?.distinctUntilChanged()?.drop(1)
            ?.collect { (live, pcInput) -> if (!live || pcInput != null) input.forget() }
    }

    val paste by rememberUpdatedState { context.readClipboard()?.let(input::paste); Unit }
    val turnTo: (Int) -> Unit = { page -> terminals.getOrNull(page)?.let { scope.launch { front.turnTo(it.id) } } }
    remember(input) {
        input.onCtrlChange = { ctrl = it }
        input.onPaste = { paste() }
        input.onUsed = holder::used
        true
    }
    input.onHeldPaste = { held -> question = held?.let { PasteQuestion(it.lines, keyboardOpen = typing) } }
    input.onCopy = { session?.selection?.copy() }
    input.onSwitchTerminal = { step -> turnTo(terminals.indexOf(current) + step) }
    val turner = remember(front, scope) { PageTurner(pager, scope, front::turnTo) }

    val phase = session?.status?.collectAsStateWithLifecycle()?.value?.phase
    val writable = connected && phase == Phase.Live
    // The answer would come for a terminal that is no longer the way it was when the text was pasted.
    LaunchedEffect(writable) { if (!writable) input.dropPaste() }
    val hideTabs = env.low && typing
    // What comes to the front now was not chosen, so the keyboard does not stay open on it.
    val close: (String) -> Unit = {
        holder.closed += it
        input.closeKeyboard()
    }

    val keyGround = Linkable.colors.sunk
    Column(
        Modifier
            .fillMaxSize()
            // The key row's colour goes on under the system's bar.
            .drawBehind { drawRect(keyGround, Offset(0f, size.height / 2)) }
            .windowInsetsPadding(WindowInsets.statusBars.union(WindowInsets.displayCutout).only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
            // Whichever is higher: the keyboard, or our own bar, which the keyboard simply covers. So nothing moves twice.
            .windowInsetsPadding(WindowInsets.ime.union(WindowInsets(bottom = env.bottom)).only(WindowInsetsSides.Bottom)),
    ) {
        if (!hideTabs) {
            Row(Modifier.fillMaxWidth().height(48.dp), verticalAlignment = Alignment.CenterVertically) {
                TerminalTabs(terminals, pager, turnTo, Modifier.weight(1f))
                TerminalMenu(
                    state = state,
                    env = env,
                    session = session,
                    onEnd = { if (phase == Phase.Ended) current?.let { close(it.id) } else ending = current?.id },
                )
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth().background(slabFor(current?.dark).ground)) {
            HorizontalPager(
                state = pager,
                key = { terminals.getOrNull(it)?.id ?: it },
                beyondViewportPageCount = 1,
                userScrollEnabled = false,
            ) { page ->
                val info = terminals.getOrNull(page) ?: return@HorizontalPager
                val shown = holder.sessions[info.id]
                if (shown == null) {
                    Opening(slabFor(info.dark))
                } else {
                    TerminalPage(
                        // A screen reader must not wander into the neighbours, which are only there to be ready.
                        modifier = if (info.id == current?.id) Modifier else Modifier.clearAndSetSemantics {},
                        session = shown,
                        turner = turner,
                        fontSp = env.fontSp,
                        dimmed = !connected || shown.status.collectAsStateWithLifecycle().value.phase.dims,
                        actions = PageActions(
                            onTap = {
                                if (shown.status.value.phase == Phase.Live) {
                                    input.openKeyboard()
                                }
                            },
                            onLink = { link = it },
                            onPaste = { paste() },
                            onArrows = input::forget,
                        ),
                    ) {
                        if (shown.grid == null) Opening(slabFor(info.dark))
                    }
                }
            }
            AndroidView(factory = { input }, Modifier.size(1.dp).align(Alignment.BottomStart))
        }
        val notice = lasting(session?.let { noticeFor(it, state, env, onClose = { close(it.id) }) })
        if (notice != null) {
            NoticeBar(notice, compact = env.low)
        } else {
            KeyRow(
                ctrl = ctrl,
                keyboardOpen = typing,
                enabled = writable,
                compact = env.low,
                actions = remember(input) { InputKeys(input) { paste() } },
            )
        }
    }

    ending?.let { id ->
        EndDialog(
            terminals.firstOrNull { it.id == id },
            onEnd = {
                holder.willEnd(id)
                input.closeKeyboard()
                env.linkable.endTerminal(id)
            },
            onDismiss = { ending = null },
        )
    }
    question?.let { asked ->
        PasteDialog(asked.lines) { yes ->
            input.answerPaste(yes)
            if (asked.keyboardOpen) input.openKeyboard()
        }
    }
    link?.let { LinkDialog(it, onDismiss = { link = null }) }
}

private class PasteQuestion(val lines: Int, val keyboardOpen: Boolean)

/** What is no longer true fades. What a finished program said last stays readable. */
private val Phase.dims get() = this == Phase.Reconnecting || this == Phase.NotAllowed

private class InputKeys(private val input: TerminalInputView, private val onPaste: () -> Unit) : KeyRowActions {
    override fun press(key: Key, modifiers: Modifiers) = input.press(key, modifiers)
    override fun press(character: Char, modifiers: Modifiers) = input.press(character, modifiers)
    override fun type(text: String) = input.type(text)
    override fun paste() = onPaste()
    override fun ctrl(next: CtrlKey) {
        input.ctrl = next
    }
}

/** Says why the screen is not simply live. */
@Composable
private fun noticeFor(session: TerminalSession, state: LinkableState, env: TerminalsEnvironment, onClose: () -> Unit): Notice? {
    val status by session.status.collectAsStateWithLifecycle()
    val connection = state.connection
    return when {
        status.phase == Phase.NotAllowed -> Notice(stringResource(R.string.terminal_not_allowed_short, state.pcName()))
        status.phase == Phase.Ended -> {
            val code = status.exitCode
            Notice(
                if (code == null || code == 0) stringResource(R.string.ended) else stringResource(R.string.ended_with, code),
                stringResource(R.string.close),
                run = onClose,
            )
        }
        connection is Connection.Offline -> {
            val (action, run) = offlineAction(connection.reason, env.linkable::reconnect, env.onPair)
            Notice(offlineText(connection.reason, state.pcName()), action, run = run)
        }
        connection !is Connection.Connected || status.phase == Phase.Reconnecting ->
            Notice(stringResource(R.string.state_connecting), after = NOTICE_DELAY_MS)
        else -> null
    }
}

@Composable
private fun NoTerminals(state: LinkableState, refused: Boolean, env: TerminalsEnvironment) {
    val pc = state.pcName()
    val connection = state.connection
    PageFrame(stringResource(R.string.terminals), trailing = { PcButton(pc, connection, env.onOpenPc) }) {
        Box(
            Modifier.fillMaxSize().padding(bottom = env.bottom).verticalScroll(rememberScrollState()),
            contentAlignment = Alignment.Center,
        ) {
            when {
                refused -> Message(stringResource(R.string.terminals_off), stringResource(R.string.terminals_off_help, pc))
                connection is Connection.Offline -> {
                    val (action, run) = offlineAction(connection.reason, env.linkable::reconnect, env.onPair)
                    Message(offlineTitle(connection.reason, pc), offlineHelp(connection.reason, pc)) { PrimaryButton(action, run) }
                }
                connection is Connection.Connected -> Message(
                    stringResource(R.string.no_terminals),
                    stringResource(R.string.no_terminals_help, pc),
                    picture = { CommandSlab("linkable") },
                )
                else -> LateMessage(stringResource(R.string.connecting_to, pc))
            }
        }
    }
}

/** Connecting usually takes less than a blink; saying so would only flicker. */
@Composable
private fun LateMessage(text: String) {
    var late by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(NOTICE_DELAY_MS)
        late = true
    }
    if (late) Message(null, text)
}

internal const val NOTICE_DELAY_MS = 300L
