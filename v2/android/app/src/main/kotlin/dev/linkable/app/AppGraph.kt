package dev.linkable.app

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.widget.Toast
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import dev.linkable.app.files.ContentUpload
import dev.linkable.app.files.FileNotices
import dev.linkable.app.files.MAX_SHARED_FILES
import dev.linkable.app.files.MediaDownloads
import dev.linkable.app.files.UploadPermissions
import dev.linkable.app.files.sendable
import dev.linkable.app.files.viewIntent
import dev.linkable.app.identity.PhoneIdentity
import dev.linkable.app.lan.LanNetworks
import dev.linkable.app.lan.NsdDiscovery
import dev.linkable.app.lan.parseEndpoint
import dev.linkable.app.notifications.NotificationPreferences
import dev.linkable.app.notifications.PhoneNotifications
import dev.linkable.core.api.AgentPrompt
import dev.linkable.core.api.Connection
import dev.linkable.core.api.FoundPc
import dev.linkable.core.api.Linkable
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.api.PairingState
import dev.linkable.core.api.PhoneStatus
import dev.linkable.core.api.TerminalLink
import dev.linkable.core.api.TransferDirection
import dev.linkable.core.api.TransferState
import dev.linkable.core.api.UiEvent
import dev.linkable.core.files.FileTransfers
import dev.linkable.core.files.IncomingOffer
import dev.linkable.core.files.TransferProblem
import dev.linkable.core.pairing.PairClient
import dev.linkable.core.pairing.PairResult
import dev.linkable.core.pairing.deviceId
import dev.linkable.core.protocol.FileCancel
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.TermEnd
import dev.linkable.core.session.ControlSession
import dev.linkable.core.terminal.TerminalClient
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.TlsConnector
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The one instance behind the screens, the service and the notification listener. Its own state lives on the main thread. */
internal class AppGraph(private val context: Context) : Linkable, PcLink.Events {
    private val main = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** Terminal output and file progress must not compete with drawing. */
    private val work = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    // Who wants a connection
    private val visible = MutableStateFlow(false)
    private val serviceRunning = MutableStateFlow(false)
    private val listenerAttached = MutableStateFlow(false)

    private val messages = Channel<UiEvent>(32, BufferOverflow.DROP_OLDEST)
    override val events: Flow<UiEvent> = messages.receiveAsFlow()

    private val preferences = NotificationPreferences(context)
    val notifications = PhoneNotifications(context, preferences)
    private val alerts = TerminalAlerts(context)
    private val pcs = PairedPcs(main, PcStore(context))
    private val networks = LanNetworks(context)
    private val discovery = NsdDiscovery(context, main)

    private val identity = main.async(Dispatchers.IO) { runCatching { PhoneIdentity.load() }.getOrNull() }
    private val tls = main.async {
        identity.await()?.let { TlsConnector(it, networks::route, Build.MODEL ?: "Android", BuildInfo.versionName(context)) }
    }
    private val connector = object : PeerConnector {
        private suspend fun tls() = tls.await() ?: throw IOException("This phone has no identity")
        override suspend fun open(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?) = tls().open(endpoint, role, pinnedSpki)
        override suspend fun prepare(endpoint: Endpoint, role: Role, pinnedSpki: ByteArray?) = tls().prepare(endpoint, role, pinnedSpki)
    }

    private val link = PcLink(connector, notifications, alerts, { preferences.settings.value.terminalAlertsOn }, this)
    private val control = ControlSession(
        scope = main,
        connector = connector,
        networkAvailable = networks::available,
        discovered = discovery.found.map { hits -> hits.map { it.peer } }.stateIn(main, SharingStarted.Eagerly, emptyList()),
        listener = link,
        monotonicMillis = SystemClock::elapsedRealtime,
    )
    private val uploadPermissions = UploadPermissions(context.contentResolver)
    private val transfers = FileTransfers(
        scope = work,
        route = link.route,
        storage = MediaDownloads(context),
        sendCancel = { pcId, id -> control.sendTo(pcId, FileCancel(id)) },
        describe = ::describe,
        monotonicMillis = SystemClock::elapsedRealtime,
    )
    private val terminals = TerminalClient(work, link.route)
    private val pairing = PairingController(
        main, discovery.found, { identity.await()?.let { PairClient(connector, it.spki) } }, ::paired,
    )
    private val fileNotices = FileNotices(context, transfers::openUri)
    private val phone = MutableStateFlow(readPhoneStatus())

    override val state: StateFlow<LinkableState> = combine(
        combine(pcs.state, control.state, pairing.state, ::Triple),
        combine(link.terminals, transfers.state, preferences.settings, ::Triple),
        phone,
    ) { (saved, connection, pairing), (terminals, transfers, settings), phone ->
        LinkableState(
            loaded = saved != null, pcs = saved?.pcs.orEmpty().map { it.info }, currentPcId = saved?.selected,
            connection = connection, pairing = pairing, terminals = terminals, transfers = transfers,
            notifications = settings, phone = phone,
        )
    }.combine(link.agentPrompt) { state, prompt ->
        state.copy(agentPrompt = prompt?.takeIf { it.pcId == state.currentPcId && state.connection is Connection.Connected })
    }.stateIn(
        main, SharingStarted.Eagerly,
        LinkableState(false, emptyList(), null, Connection.NoPc, PairingState.Idle, emptyList(), emptyList(), preferences.settings.value, phone.value),
    )

    private val lookout = Lookout(main, discovery, networks.paths, need())
    private var usedPc: SavedPc? = null
    private var lastScreenOn = 0L

    init {
        val wanted = combine(visible, serviceRunning, listenerAttached) { a, b, c -> a || b || c }.distinctUntilChanged()
        main.launch {
            combine(pcs.state, wanted) { saved, wanted -> saved?.current().takeIf { wanted } }.collect(::use)
        }
        main.launch {
            // The first value is the state from before anything was known.
            networks.paths.drop(1).collect { control.retryNow() }
        }
        main.launch {
            combine(pcs.state, wanted) { saved, wanted -> wanted && !saved?.pcs.isNullOrEmpty() }.distinctUntilChanged()
                .collect { if (it) startService() }
        }
        main.launch {
            preferences.settings.map { it.terminalAlertsOn }.distinctUntilChanged().collect { if (!it) alerts.clearAll() }
        }
        main.launch {
            state.map { Triple(it.transfers, it.connection is Connection.Connected, pcName()) }.distinctUntilChanged()
                .collect { (list, online, name) -> fileNotices.update(list, name, online, visible.value) }
        }
        val screen = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = screenOn()
        }
        ContextCompat.registerReceiver(context, screen, IntentFilter(Intent.ACTION_SCREEN_ON), ContextCompat.RECEIVER_NOT_EXPORTED)
    }

    private fun need(): Flow<Lookout.Need> = combine(pairing.state, control.state, visible) { pairing, connection, visible ->
        val searching = when (connection) {
            is Connection.Connecting -> true
            is Connection.Offline -> connection.reason !in setOf(OfflineReason.NotTrusted, OfflineReason.WrongVersion)
            is Connection.Connected, Connection.NoPc -> false
        }
        when {
            pairing is PairingState.Searching || searching && visible -> Lookout.Need.Always
            searching -> Lookout.Need.Rarely
            else -> Lookout.Need.None
        }
    }

    /** Selects the PC to connect to. Its address and name may change without starting over; its pin may not. */
    private fun use(pc: SavedPc?) {
        val before = usedPc
        if (pc?.info?.id == before?.info?.id && pc?.pairing === before?.pairing) return
        usedPc = pc
        link.use(pc)
        control.select(pc?.target())
    }

    /** The user has picked up the phone, so this is when a lost connection is noticed. */
    private fun screenOn() {
        val now = SystemClock.elapsedRealtime()
        if (now - lastScreenOn < SCREEN_ON_PAUSE) return
        lastScreenOn = now
        if (usedPc == null) return
        control.retryNow()
        lookout.again()
    }

    private fun startService() {
        if (!serviceRunning.value) LinkableService.start(context)
    }

    // From the service and the notification listener

    fun setServiceRunning(running: Boolean) {
        serviceRunning.value = running
    }

    fun setListenerAttached(attached: Boolean) {
        listenerAttached.value = attached
    }

    // From the screens

    override fun setAppVisible(visible: Boolean) {
        this.visible.value = visible
        control.setVisible(visible)
        // It may have been refused in the background.
        if (visible && !state.value.pcs.isEmpty()) startService()
    }

    override fun reconnect() {
        control.retryNow()
        lookout.again()
    }

    override fun startPairingSearch() = pairing.start()
    override fun stopPairingSearch() = pairing.stop()
    override fun pair(pc: FoundPc) = pairing.pair(parseEndpoint(pc.address, pc.port), pc.name)
    override fun pairByAddress(address: String) = pairing.pair(parseEndpoint(address), address.trim())
    override fun confirmPairing() = pairing.confirm()
    override fun cancelPairing() = pairing.cancel()

    private suspend fun paired(result: PairResult, endpoint: Endpoint): Boolean {
        val room = pcs.loaded().pcs.size < PcStore.LIMIT
        // What is on the phone now is old for this PC, as after every first pairing. This comes first, because the new
        // entry starts a connection.
        notifications.forget(deviceId(result.spki))
        val pc = pcs.add(result, endpoint)
        if (pc == null) {
            say(context.getString(if (room) R.string.core_cant_save else R.string.core_too_many_pcs))
            return false
        }
        return true
    }

    override fun selectPc(pcId: String) = act { if (!pcs.select(pcId)) say(context.getString(R.string.core_cant_save)) }

    override fun unpair(pcId: String) = act {
        val told = control.unpair(pcId)
        val removed = forget(pcId) ?: return@act
        if (!told) say(context.getString(R.string.core_remove_there, removed.info.name))
    }

    private suspend fun forget(pcId: String): SavedPc? {
        val removed = pcs.remove(pcId)
        if (removed == null) {
            // Still paired as far as the disk knows, so keep using it instead of pretending.
            if (usedPc?.info?.id == pcId) control.select(usedPc?.target())
            say(context.getString(R.string.core_cant_save))
            return null
        }
        transfers.forget(pcId)
        notifications.forget(pcId)
        return removed
    }

    override fun openTerminal(id: String): TerminalLink = terminals.open(id, pcs.selected()?.info?.id)

    override fun answerAgent(prompt: AgentPrompt, choice: String?, text: String?) = act {
        link.answerAgent(prompt, choice, text)
    }

    override fun endTerminal(id: String) = act {
        val pc = pcs.selected() ?: return@act
        val allowed = link.route.value?.terminals == true
        if (!allowed || !control.sendTo(pc.info.id, TermEnd(id))) say(context.getString(R.string.core_not_connected, pc.info.name))
    }

    override fun sendFiles(uris: List<String>) = sendShared(context.sendable(uris.map(String::toUri)))

    /** Call it while the activity that got the files is still there: the service then keeps the permission to read them. */
    fun sendShared(uris: List<Uri>) {
        val files = uris.take(MAX_SHARED_FILES)
        if (files.isEmpty()) return
        val cut = uris.size > files.size
        if (!LinkableService.start(context, files, cut)) enqueue(files, cut)
    }

    fun enqueue(uris: List<Uri>, cut: Boolean) = act {
        val pc = pcs.loaded().current()
        if (pc == null) {
            say(context.getString(R.string.core_pair_first))
            return@act
        }
        val sent = mutableListOf<String>()
        for (uri in uris) {
            val queuedName = withContext(Dispatchers.IO) {
                val source = runCatching {
                    ContentUpload.read(context.contentResolver, uri, uploadPermissions)
                }.getOrNull() ?: return@withContext null
                source.name.takeIf { transfers.enqueue(pc.info.id, source) != null }
            }
            if (queuedName != null) sent += queuedName
            else say(context.getString(R.string.core_cant_read, uri.lastPathSegment.orEmpty()))
        }
        val name = pc.info.name
        when {
            sent.isEmpty() -> return@act
            cut -> say(context.resources.getQuantityString(R.plurals.core_sending_first, sent.size, sent.size, name))
            sent.size == 1 -> say(context.getString(R.string.core_sending_one, sent.first(), name))
            else -> say(context.resources.getQuantityString(R.plurals.core_sending, sent.size, sent.size, name))
        }
    }

    fun cancelSending() = state.value.transfers
        .filter { it.direction == TransferDirection.ToPc && it.state in setOf(TransferState.Waiting, TransferState.Active) }
        .forEach { transfers.cancel(it.id) }

    override fun cancelTransfer(id: String) = transfers.cancel(id)
    override fun retryTransfer(id: String) = transfers.retry(id)
    override fun clearFinishedTransfers() = transfers.clearFinished()
    override fun openTransfer(id: String) = act {
        val uri = transfers.openUri(id) ?: return@act
        try {
            context.startActivity(viewIntent(context, uri.toUri()))
        } catch (_: RuntimeException) {
            // No app for it, or the file was deleted.
            say(context.getString(R.string.core_cant_open))
        }
    }

    override fun setNotificationsOn(on: Boolean) = policy { preferences.setOn(on) }
    override fun setAppAllowed(packageName: String, allowed: Boolean) = policy { preferences.setAllowed(packageName, allowed) }
    override fun setTerminalAlertsOn(on: Boolean) = preferences.setTerminalAlertsOn(on)

    private fun policy(change: () -> Unit) {
        change()
        notifications.policyChanged()
    }

    override fun refreshPhoneStatus() {
        phone.value = readPhoneStatus()
    }

    /** Only shows the terminal. The PC in use, and with it the target of shared files, stays what the user chose. */
    fun openAlert(pcId: String, terminal: String) = act {
        val list = pcs.loaded()
        if (list.selected == pcId) {
            if (validTerminalId(terminal)) messages.trySend(UiEvent.OpenTerminal(terminal))
        } else {
            val other = list.pcs.firstOrNull { it.info.id == pcId } ?: return@act
            messages.trySend(UiEvent.Message(context.getString(R.string.core_alert_other_pc, other.info.name)))
        }
    }

    // From the PC

    override fun met(pcId: String, name: String, endpoint: Endpoint) {
        main.launch { pcs.met(pcId, name, endpoint, System.currentTimeMillis()) }
    }

    override fun offered(pcId: String, offer: IncomingOffer) = transfers.offer(pcId, offer)
    override fun cancelled(pcId: String, transferId: String) = transfers.remoteCancel(pcId, transferId)
    override fun unpaired(pcId: String) = act {
        val removed = forget(pcId) ?: return@act
        say(context.getString(R.string.core_removed_by_pc, removed.info.name))
    }

    // Helpers

    private fun pcName(): String = pcs.selected()?.info?.name ?: context.getString(R.string.core_your_pc)

    private fun describe(pcId: String, problem: TransferProblem): String {
        val name = pcs.state.value?.pcs?.firstOrNull { it.info.id == pcId }?.info?.name ?: context.getString(R.string.core_your_pc)
        return when (problem) {
            TransferProblem.Damaged -> context.getString(R.string.core_problem_damaged)
            TransferProblem.SizeChanged -> context.getString(R.string.core_problem_size)
            TransferProblem.PhoneFull -> context.getString(R.string.core_problem_phone_full)
            TransferProblem.PhoneDisk -> context.getString(R.string.core_problem_phone_disk)
            TransferProblem.PcDisk -> context.getString(R.string.core_problem_pc_disk, name)
            TransferProblem.SourceUnreadable -> context.getString(R.string.core_problem_source)
            TransferProblem.Refused -> context.getString(R.string.core_problem_refused, name)
            TransferProblem.NoLongerOffered -> context.getString(R.string.core_problem_gone, name)
            TransferProblem.BadAnswer -> context.getString(R.string.core_problem_answer, name)
        }
    }

    private fun readPhoneStatus() = PhoneStatus(
        notificationAccess = context.packageName in NotificationManagerCompat.getEnabledListenerPackages(context),
        canPostNotifications = context.getSystemService(NotificationManager::class.java).areNotificationsEnabled(),
    )

    /** In the app as a snackbar, otherwise as a toast: a share from another app never opens Linkable. */
    private fun say(text: String) {
        if (visible.value) messages.trySend(UiEvent.Message(text)) else Toast.makeText(context, text, Toast.LENGTH_LONG).show()
    }

    private fun act(block: suspend () -> Unit) {
        main.launch { block() }
    }

    private companion object {
        const val SCREEN_ON_PAUSE = 10_000L
    }
}

private object BuildInfo {
    fun versionName(context: Context): String =
        context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: "2.0.0"
}
