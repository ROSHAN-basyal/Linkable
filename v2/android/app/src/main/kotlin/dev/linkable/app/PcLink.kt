package dev.linkable.app

import dev.linkable.app.notifications.PhoneNotifications
import dev.linkable.core.api.AgentPrompt
import dev.linkable.core.api.MAX_AGENT_ANSWER_BYTES
import dev.linkable.core.api.TerminalInfo
import dev.linkable.core.api.TerminalKind
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.files.IncomingOffer
import dev.linkable.core.protocol.AgentAnswer
import dev.linkable.core.protocol.AgentNotice
import dev.linkable.core.protocol.AgentQuestion
import dev.linkable.core.protocol.AgentQuestionClear
import dev.linkable.core.protocol.AgentReady
import dev.linkable.core.protocol.FileCancel
import dev.linkable.core.protocol.FileOffer
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Perms
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.TermAlert
import dev.linkable.core.protocol.TermAlertAck
import dev.linkable.core.protocol.TermAlertClear
import dev.linkable.core.protocol.TermInfo
import dev.linkable.core.protocol.Terms
import dev.linkable.core.protocol.Unpair
import dev.linkable.core.session.ControlListener
import dev.linkable.core.session.ControlSender
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.NoLanRoute
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerConnector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** What the PC in use says over the control connection, and the way to its files and terminals. */
internal class PcLink(
    private val connector: PeerConnector,
    private val notifications: PhoneNotifications,
    private val alerts: TerminalAlerts,
    private val alertsWanted: () -> Boolean,
    private val events: Events,
) : ControlListener {
    interface Events {
        fun met(pcId: String, name: String, endpoint: Endpoint)
        fun offered(pcId: String, offer: IncomingOffer)
        fun cancelled(pcId: String, transferId: String)
        fun unpaired(pcId: String)
    }

    /** Stays the same object while the PC stays the same, so that running transfers and terminals go on. */
    private class Pc(val saved: SavedPc, private val connector: PeerConnector) {
        @Volatile var endpoint: Endpoint? = saved.endpoint
        var sender: ControlSender? = null
        val open: suspend (Role) -> PeerConnection = { role ->
            connector.open(endpoint ?: throw NoLanRoute(), role, saved.pin)
        }
    }

    private var pc: Pc? = null
    private val currentRoute = MutableStateFlow<FeatureRoute?>(null)
    private val currentTerminals = MutableStateFlow<List<TerminalInfo>>(emptyList())
    private val currentPrompt = MutableStateFlow<AgentPrompt?>(null)

    /** Null until the PC has said what this phone may do. */
    val route: StateFlow<FeatureRoute?> = currentRoute.asStateFlow()

    /** The last known list; it stays while the connection comes back. */
    val terminals: StateFlow<List<TerminalInfo>> = currentTerminals.asStateFlow()
    val agentPrompt: StateFlow<AgentPrompt?> = currentPrompt.asStateFlow()

    /** Another PC was selected, or this one was paired again. Ends everything that ran with the one before. */
    fun use(saved: SavedPc?) {
        pc = saved?.let { Pc(it, connector) }
        currentRoute.value = null
        currentTerminals.value = emptyList()
        currentPrompt.value = null
        alerts.clearAll()
    }

    override suspend fun connected(pcId: String, pcName: String, endpoint: Endpoint, sender: ControlSender) {
        val pc = pc?.takeIf { it.saved.info.id == pcId } ?: return
        pc.endpoint = endpoint
        pc.sender = sender
        sender.send(AgentReady)
        notifications.connected(pcId, sender)
        events.met(pcId, pcName, endpoint)
    }

    override suspend fun disconnected(pcId: String) {
        notifications.disconnected()
        if (pc?.saved?.info?.id != pcId) return
        pc?.sender = null
        currentRoute.update { it?.copy(online = false) }
        clearQuestion()
    }

    suspend fun answerAgent(prompt: AgentPrompt, choice: String?, text: String?) {
        val sender = pc?.takeIf { it.saved.info.id == prompt.pcId }?.sender ?: return
        val question = prompt.question
        val valid = when {
            choice != null -> text == null && question.choices.any { it.id == choice }
            text != null -> question.allowText && text.isNotBlank() &&
                text.encodeToByteArray().size <= MAX_AGENT_ANSWER_BYTES
            else -> true
        }
        if (!valid) return
        sender.sendNext {
            val route = currentRoute.value
            if (currentPrompt.value !== prompt || route == null || route.pcId != prompt.pcId || !route.terminals || !route.online) {
                return@sendNext null
            }
            clearQuestion()
            AgentAnswer(question.id, choice, text)
        }
    }

    private fun clearQuestion() {
        val prompt = currentPrompt.value ?: return
        currentPrompt.value = null
        alerts.clearQuestion(prompt.pcId, prompt.question.id)
    }

    override suspend fun received(pcId: String, message: Message) {
        val pc = pc?.takeIf { it.saved.info.id == pcId && it.sender != null } ?: return
        notifications.received(message)
        val route = currentRoute.value
        when (message) {
            is Perms -> {
                currentRoute.value = FeatureRoute(pcId, message.files, message.terminals, online = true, pc.open)
                if (!message.terminals) {
                    currentTerminals.value = emptyList()
                    clearQuestion()
                    alerts.clearAll()
                }
            }
            is Terms -> if (route?.terminals == true) {
                val list = message.list.filter { validTerminalId(it.id) }.distinctBy { it.id }.take(MAX_TERMINALS)
                currentTerminals.value = list.map(::terminal)
                alerts.keepOnly(pcId, list.mapTo(HashSet()) { it.id })
            }
            is TermAlert -> if (route?.terminals == true) {
                if (alertsWanted()) alerts.post(pcId, message)
                pc.sender?.send(TermAlertAck(message.id))
            }
            is TermAlertClear -> alerts.clear(pcId, message.term)
            is AgentNotice -> if (route?.terminals == true && alertsWanted()) {
                alerts.postAgent(pcId, message.id, message.term, message.title, message.body)
            }
            is AgentQuestion -> if (route?.terminals == true && validQuestion(message)) {
                val old = currentPrompt.value
                if (old?.question != message) {
                    clearQuestion()
                    currentPrompt.value = AgentPrompt(pcId, message)
                    if (alertsWanted()) alerts.postQuestion(pcId, message)
                }
            }
            is AgentQuestionClear -> if (currentPrompt.value?.question?.id == message.id) {
                clearQuestion()
            }
            is FileOffer -> if (route?.files == true) {
                events.offered(pcId, IncomingOffer(message.id, message.name, message.size, message.mime, message.mtime))
            }
            is FileCancel -> events.cancelled(pcId, message.id)
            Unpair -> events.unpaired(pcId)
            else -> return
        }
    }

    private fun validQuestion(question: AgentQuestion): Boolean =
        validTerminalId(question.id) &&
            question.term?.let(::validTerminalId) != false &&
            question.prompt.isNotBlank() && question.prompt.encodeToByteArray().size <= MAX_PROMPT_BYTES &&
            question.choices.size <= MAX_CHOICES &&
            (question.allowText || question.choices.isNotEmpty()) &&
            question.choices.distinctBy { it.id }.size == question.choices.size &&
            question.choices.all { it.id.isNotBlank() && it.label.isNotBlank() && it.label.encodeToByteArray().size <= MAX_LABEL_BYTES }

    private fun terminal(info: TermInfo) = TerminalInfo(
        id = info.id,
        title = info.title.take(512),
        folder = info.cwd.take(4096),
        program = info.program.take(256),
        kind = when (info.kind) {
            "shell" -> TerminalKind.Shell
            "ai" -> TerminalKind.Ai
            else -> TerminalKind.Program
        },
        busy = info.busy,
        attention = info.attention,
        openOnPc = info.pcOpen,
        created = info.created,
        dark = info.dark,
    )

    private companion object {
        const val MAX_TERMINALS = 256
        const val MAX_PROMPT_BYTES = 2_000
        const val MAX_CHOICES = 8
        const val MAX_LABEL_BYTES = 120
    }
}
