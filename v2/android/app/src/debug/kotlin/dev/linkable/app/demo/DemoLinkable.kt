package dev.linkable.app.demo

import dev.linkable.app.terminal.input.DeleteUnit
import dev.linkable.core.api.AgentPrompt
import dev.linkable.core.api.Allowed
import dev.linkable.core.api.Connection
import dev.linkable.core.api.FoundPc
import dev.linkable.core.api.Linkable
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.NotificationSettings
import dev.linkable.core.api.NotifyingApp
import dev.linkable.core.api.PairedPc
import dev.linkable.core.api.PairingState
import dev.linkable.core.api.PhoneStatus
import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.api.TerminalInfo
import dev.linkable.core.api.TerminalKind
import dev.linkable.core.api.TerminalLink
import dev.linkable.core.api.TerminalStatus
import dev.linkable.core.api.TransferDirection
import dev.linkable.core.api.TransferInfo
import dev.linkable.core.api.TransferState
import dev.linkable.core.api.UiEvent
import dev.linkable.core.protocol.AgentAnswer
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.consumeAsFlow
import kotlinx.coroutines.flow.update

/** A PC that only exists in memory. It drives every state of the screens, for the demo activity and the tests. */
class DemoLinkable(initial: LinkableState = Demo.connected) : Linkable {
    override val state = MutableStateFlow(initial)
    override val events = MutableSharedFlow<UiEvent>(extraBufferCapacity = 8)
    val calls = mutableListOf<String>()
    val agentAnswers = mutableListOf<AgentAnswer>()
    val links = mutableMapOf<String, DemoLink>()

    /** Changes how a terminal answers before it is opened. */
    var prepare: (TerminalInfo) -> DemoLink = { DemoLink(it) }

    override fun setAppVisible(visible: Boolean) { calls += "visible $visible" }
    override fun reconnect() {
        calls += "reconnect"
        state.update { it.copy(connection = Connection.Connected(0, Demo.all)) }
    }
    override fun startPairingSearch() {
        calls += "search"
        state.update { if (it.pairing == PairingState.Idle) it.copy(pairing = PairingState.Searching(Demo.found)) else it }
    }
    override fun stopPairingSearch() {
        calls += "stop search"
        state.update { if (it.pairing is PairingState.Searching) it.copy(pairing = PairingState.Idle) else it }
    }
    override fun pair(pc: FoundPc) = state.update { it.copy(pairing = PairingState.Compare(pc.name, "047291", false)) }
    override fun pairByAddress(address: String) = state.update { it.copy(pairing = PairingState.Compare(address, "047291", false)) }
    override fun confirmPairing() = state.update {
        val name = (it.pairing as? PairingState.Compare)?.pcName ?: "my-laptop"
        it.copy(
            pairing = PairingState.Done(name),
            pcs = listOf(PairedPc("pc", name, null)),
            currentPcId = "pc",
            connection = Connection.Connected(0, Demo.all),
        )
    }
    override fun cancelPairing() {
        calls += "cancel pairing"
        state.update { it.copy(pairing = PairingState.Idle) }
    }
    override fun unpair(pcId: String) = state.update { it.copy(pcs = it.pcs.filter { pc -> pc.id != pcId }) }
    override fun selectPc(pcId: String) = state.update { it.copy(currentPcId = pcId) }

    override fun openTerminal(id: String): TerminalLink {
        calls += "open $id"
        val info = state.value.terminals.first { it.id == id }
        return prepare(info).also { links[id] = it }
    }
    override fun endTerminal(id: String) {
        calls += "end $id"
        state.update { it.copy(terminals = it.terminals.filter { terminal -> terminal.id != id }) }
    }
    override fun answerAgent(prompt: AgentPrompt, choice: String?, text: String?) {
        if (state.value.agentPrompt !== prompt) return
        agentAnswers += AgentAnswer(prompt.question.id, choice, text)
        state.update { it.copy(agentPrompt = null) }
    }
    override fun sendFiles(uris: List<String>) { calls += "send $uris" }
    override fun cancelTransfer(id: String) = change(id) { it.copy(state = TransferState.Cancelled) }
    override fun retryTransfer(id: String) = change(id) { it.copy(state = TransferState.Waiting, error = null) }
    override fun clearFinishedTransfers() = state.update {
        it.copy(transfers = it.transfers.filter { t -> t.state == TransferState.Active || t.state == TransferState.Waiting })
    }
    override fun openTransfer(id: String) { calls += "open file $id" }
    override fun setNotificationsOn(on: Boolean) = state.update { it.copy(notifications = it.notifications.copy(on = on)) }
    override fun setAppAllowed(packageName: String, allowed: Boolean) = state.update {
        it.copy(
            notifications = it.notifications.copy(
                apps = it.notifications.apps.map { app -> if (app.packageName == packageName) app.copy(allowed = allowed) else app },
            ),
        )
    }
    override fun setTerminalAlertsOn(on: Boolean) =
        state.update { it.copy(notifications = it.notifications.copy(terminalAlertsOn = on)) }
    override fun refreshPhoneStatus() { calls += "refresh" }

    private fun change(id: String, action: (TransferInfo) -> TransferInfo) =
        state.update { it.copy(transfers = it.transfers.map { t -> if (t.id == id) action(t) else t }) }
}

/** One terminal with a line editor behind it, so that typing in the demo looks and behaves like a shell. */
class DemoLink(
    private val info: TerminalInfo,
    private val content: (Int, Int) -> List<String> = { _, _ -> Demo.contentOf(info) },
    phase: TerminalStatus.Phase = TerminalStatus.Phase.Live,
    private val pcSize: Pair<Int, Int> = 80 to 32,
    exitCode: Int? = null,
    /** Whether the program tells pasted text from typed text. */
    private val bracketedPaste: Boolean = true,
) : TerminalLink {
    override val status = MutableStateFlow(TerminalStatus(phase, pcSize.first, pcSize.second, exitCode))
    private val events = Channel<ScreenEvent>(Channel.UNLIMITED)
    override val screen: Flow<ScreenEvent> = events.consumeAsFlow()
    val editor = LineEditor(DeleteUnit.of(info.kind, info.program))
    val sent = mutableListOf<ByteArray>()
    var isActive = false
        private set
    var isClosed = false
        private set
    private val history = mutableListOf<String>()

    init {
        if (phase == TerminalStatus.Phase.Live) show(pcSize)
    }

    override fun send(bytes: ByteArray): Boolean {
        sent += bytes
        val before = editor.entered.size
        editor.feed(bytes)
        editor.entered.drop(before).forEach { line ->
            history += prompt() + line
            if (line.isNotBlank() && info.kind == TerminalKind.Shell) history += "bash: ${line.trim().substringBefore(' ')}: only a demo"
        }
        val current = if (before != editor.entered.size) "\r\n" + history.takeLast(2).drop(1).joinToString("") { "$it\r\n" } else ""
        val back = editor.line.length - editor.cursor
        val line = "$current\r\u001b[K${prompt()}${editor.line}" + if (back > 0) "\u001b[${back}D" else ""
        events.trySend(ScreenEvent.Output(line.toByteArray()))
        return true
    }

    override fun setActive(active: Boolean) { isActive = active }

    override fun close() {
        isClosed = true
        events.close()
    }

    private fun prompt() = if (info.kind == TerminalKind.Ai) "\u001b[2m❯\u001b[0m " else DemoScreens.shell.single()

    private fun show(size: Pair<Int, Int>) {
        val (columns, rows) = size
        val lines = content(columns, rows) + history.map { it } + if (history.isEmpty()) emptyList() else listOf(prompt() + editor.line)
        events.trySend(ScreenEvent.Snapshot(columns, rows, (if (bracketedPaste) "\u001b[?2004h" else "").toByteArray() + lines.toScreen()))
    }
}

object Demo {
    val all = Allowed(notifications = true, files = true, terminals = true)
    private const val NOW = 1_767_000_000_000

    val claude = TerminalInfo("a1", "Linkable-v2 · claude", "/home/me/Linkable-v2", "claude", TerminalKind.Ai, busy = false, attention = true, openOnPc = true, created = 1)
    val cargo = TerminalInfo("b2", "api · cargo", "/home/me/api", "cargo", TerminalKind.Program, busy = true, attention = false, openOnPc = true, created = 2)
    val shell = TerminalInfo("c3", "notes · bash", "/home/me/notes", "bash", TerminalKind.Shell, busy = false, attention = false, openOnPc = false, created = 3)

    fun contentOf(info: TerminalInfo) = when (info.id) {
        claude.id -> DemoScreens.claude
        cargo.id -> DemoScreens.cargo
        else -> DemoScreens.shell
    }

    val found = listOf(
        FoundPc("my-laptop", "192.168.1.5", 47820, ready = true, idHint = null),
        FoundPc("office-desktop", "192.168.1.9", 47820, ready = false, idHint = null),
    )

    val transfers = listOf(
        TransferInfo("t1", "Holiday in Pokhara.mp4", TransferDirection.ToPc, 48_200_000, 12_400_000, 11_300_000, TransferState.Active, null, false, NOW),
        TransferInfo("t2", "IMG_2041.jpg", TransferDirection.ToPc, 3_100_000, 0, null, TransferState.Waiting, null, false, NOW - 1),
        TransferInfo("t3", "report-2026-final-version-with-comments.pdf", TransferDirection.ToPhone, 820_000, 820_000, null, TransferState.Done, null, true, NOW - 600_000),
        TransferInfo("t4", "backup.zip", TransferDirection.ToPc, 9_800_000_000, 1_000_000, null, TransferState.Failed, "Not enough space on my-laptop", false, NOW - 700_000),
        TransferInfo("t5", "notes.txt", TransferDirection.ToPc, 1_200, 1_200, null, TransferState.Done, null, false, NOW - 90_000_000),
        TransferInfo("t6", "old.iso", TransferDirection.ToPhone, 700_000_000, 1_000, null, TransferState.Cancelled, null, false, NOW - 91_000_000),
    )

    val apps = listOf("WhatsApp", "Gmail", "Signal", "Messages", "Calendar", "Slack", "Bank", "Maps").mapIndexed { index, name ->
        NotifyingApp("com.example.${name.lowercase()}", name, allowed = index != 6)
    }

    val connected = LinkableState(
        loaded = true,
        pcs = listOf(PairedPc("pc", "my-laptop", NOW)),
        currentPcId = "pc",
        connection = Connection.Connected(NOW, all),
        pairing = PairingState.Idle,
        terminals = listOf(claude, cargo, shell),
        transfers = transfers,
        notifications = NotificationSettings(on = true, terminalAlertsOn = true, apps = apps),
        phone = PhoneStatus(notificationAccess = true, canPostNotifications = true),
    )
}
