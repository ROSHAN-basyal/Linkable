package dev.linkable.core.api

import dev.linkable.core.protocol.AgentQuestion
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow

/** Everything the screens need. All functions return at once and never throw; results show up in the flows. */
interface Linkable {
    val state: StateFlow<LinkableState>
    /** One-time messages for a snackbar. */
    val events: Flow<UiEvent>

    fun setAppVisible(visible: Boolean)
    fun reconnect()

    fun startPairingSearch(); fun stopPairingSearch()
    fun pair(pc: FoundPc); fun pairByAddress(address: String)
    fun confirmPairing(); fun cancelPairing()
    fun unpair(pcId: String); fun selectPc(pcId: String)

    /** Opens a live view; closing it detaches. The terminal itself keeps running. */
    fun openTerminal(id: String): TerminalLink
    fun endTerminal(id: String)
    fun answerAgent(prompt: AgentPrompt, choice: String? = null, text: String? = null)

    fun sendFiles(uris: List<String>)
    fun cancelTransfer(id: String); fun retryTransfer(id: String); fun clearFinishedTransfers()
    fun openTransfer(id: String)

    fun setNotificationsOn(on: Boolean)
    fun setAppAllowed(packageName: String, allowed: Boolean)
    fun setTerminalAlertsOn(on: Boolean)
    /** Re-read notification access, battery and permission status after returning from system settings. */
    fun refreshPhoneStatus()
}

data class LinkableState(
    val loaded: Boolean, val pcs: List<PairedPc>, val currentPcId: String?,
    val connection: Connection, val pairing: PairingState,
    val terminals: List<TerminalInfo>, val transfers: List<TransferInfo>,
    val notifications: NotificationSettings, val phone: PhoneStatus,
    val agentPrompt: AgentPrompt? = null,
)

/** A question belonging to the current control connection. */
class AgentPrompt(val pcId: String, val question: AgentQuestion)

const val MAX_AGENT_ANSWER_BYTES = 2_000
data class PairedPc(val id: String, val name: String, val lastConnected: Long?)
sealed interface Connection {
    data object NoPc : Connection
    data object Connecting : Connection
    data class Connected(val since: Long, val allowed: Allowed) : Connection
    data class Offline(val reason: OfflineReason, val nextTryAt: Long?) : Connection
}
data class Allowed(val notifications: Boolean, val files: Boolean, val terminals: Boolean)
enum class OfflineReason { NoWifi, PcNotFound, NotTrusted, WrongVersion, Failed }
data class FoundPc(val name: String, val address: String, val port: Int, val ready: Boolean, val idHint: String?)
sealed interface PairingState {
    data object Idle : PairingState
    data class Searching(val found: List<FoundPc>) : PairingState
    data class Working(val pcName: String) : PairingState
    data class Compare(val pcName: String, val code: String, val confirmed: Boolean) : PairingState
    data class Done(val pcName: String) : PairingState
    data class Failed(val reason: PairingError) : PairingState
}
enum class PairingError { NotOpenOnPc, Busy, Declined, TimedOut, Unreachable, WrongVersion, Failed }
enum class TerminalKind { Shell, Ai, Program }
data class TerminalInfo(val id: String, val title: String, val folder: String, val program: String, val kind: TerminalKind,
    val busy: Boolean, val attention: Boolean, val openOnPc: Boolean, val created: Long,
    /** Whether the PC terminal has a dark background; null when unknown. */
    val dark: Boolean? = null)
interface TerminalLink : AutoCloseable {
    val status: StateFlow<TerminalStatus>
    /** In order. A Snapshot means: reset the emulator to this size, then feed the bytes. */
    val screen: Flow<ScreenEvent>
    /** All of it or nothing. False if it was not taken: the terminal is not live, or too much is still waiting. */
    fun send(bytes: ByteArray): Boolean
    /** True while this page is the settled, visible one, so it does not send alerts. */
    fun setActive(active: Boolean)
}
sealed interface ScreenEvent {
    class Snapshot(val columns: Int, val rows: Int, val bytes: ByteArray) : ScreenEvent
    class Output(val bytes: ByteArray) : ScreenEvent
}
data class TerminalStatus(val phase: Phase, val columns: Int, val rows: Int, val exitCode: Int?, val pcInput: Long? = null) {
    enum class Phase { Connecting, Live, Reconnecting, Ended, NotAllowed }
}
enum class TransferDirection { ToPc, ToPhone }
enum class TransferState { Waiting, Active, Done, Failed, Cancelled }
data class TransferInfo(val id: String, val name: String, val direction: TransferDirection, val size: Long?, val done: Long,
    val bytesPerSecond: Long?, val state: TransferState, val error: String?, val canOpen: Boolean, val time: Long)
data class NotificationSettings(val on: Boolean, val terminalAlertsOn: Boolean, val apps: List<NotifyingApp>)
/** Apps that have posted something we could forward, newest first. */
data class NotifyingApp(val packageName: String, val label: String, val allowed: Boolean)
data class PhoneStatus(val notificationAccess: Boolean, val canPostNotifications: Boolean)
sealed interface UiEvent { data class Message(val text: String) : UiEvent; data class OpenTerminal(val id: String) : UiEvent }
