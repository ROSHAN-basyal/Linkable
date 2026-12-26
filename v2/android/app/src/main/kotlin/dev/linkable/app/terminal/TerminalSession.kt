package dev.linkable.app.terminal

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.linkable.app.terminal.input.DeleteUnit
import dev.linkable.app.terminal.input.TerminalModes
import dev.linkable.app.terminal.input.TypingTarget
import dev.linkable.app.ui.theme.slabFor
import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.api.TerminalInfo
import dev.linkable.core.api.TerminalKind
import dev.linkable.core.api.TerminalLink
import dev.linkable.core.api.TerminalStatus.Phase
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.plus

/** One terminal that is attached right now: the connection, the emulator, and what the keys need to know. */
@Stable
class TerminalSession(info: TerminalInfo, private val link: TerminalLink, screens: TerminalScreens, scope: CoroutineScope) :
    TypingTarget {

    val id = info.id
    val status = link.status
    override val modes = TerminalModes()

    var info by mutableStateOf(info)
        private set
    var grid by mutableStateOf<GridSize?>(null)
        private set
    var cursor by mutableStateOf(CursorPosition(0, 0))
        private set
    var cursorFocus by mutableIntStateOf(0)
        private set
    var fitToPhone by mutableStateOf(false)
    var selection by mutableStateOf<Selection?>(null)

    override val kind: TerminalKind get() = info.kind
    override val deleteUnit: DeleteUnit get() = DeleteUnit.of(info.kind, info.program)

    val screen = screens.create(slabFor(info.dark)) { cursor = it }

    // One thread at a time touches the emulator, in the order things arrive.
    @OptIn(ExperimentalCoroutinesApi::class)
    private val lane = Dispatchers.Default.limitedParallelism(1)
    private val main = scope
    private val work = scope + SupervisorJob(scope.coroutineContext[Job])
    private val outputSeen = Channel<Unit>(Channel.CONFLATED)

    init {
        work.launch(lane) {
            screen.setColors(slabFor(info.dark))
            link.screen.collect(::show)
        }
        work.launch(lane) {
            for (output in outputSeen) {
                // Only once things calm down, and never inside a sequence that is still arriving.
                delay(CURSOR_DELAY_MS)
                if (modes.atRest) screen.askCursorPosition()
            }
        }
    }

    private fun show(event: ScreenEvent) {
        when (event) {
            is ScreenEvent.Snapshot -> {
                val size = GridSize(event.columns, event.rows)
                modes.reset()
                modes.feed(event.bytes)
                screen.reset(size, event.bytes)
                grid = size
            }
            is ScreenEvent.Output -> {
                modes.feed(event.bytes)
                screen.write(event.bytes)
            }
        }
        outputSeen.trySend(Unit)
    }

    fun update(info: TerminalInfo) {
        if (info == this.info) return
        val colorsChanged = info.dark != this.info.dark
        this.info = info
        if (colorsChanged) work.launch(lane) { screen.setColors(slabFor(info.dark)) }
    }

    override val live: Boolean get() = status.value.phase == Phase.Live

    override fun send(bytes: ByteArray): Boolean {
        if (!live || !link.send(bytes)) return false
        screen.showNewest()
        cursorFocus++
        return true
    }

    fun setActive(active: Boolean) = link.setActive(active)

    /** Detaches. The terminal on the PC goes on. */
    fun close() {
        link.setActive(false)
        link.close()
        main.launch(NonCancellable) {
            work.coroutineContext.job.cancelAndJoin()
            // The page that shows it leaves the screen in this frame or the next; the emulator has to outlive it.
            delay(CLOSE_DELAY_MS)
            screen.close()
        }
    }

    private companion object {
        const val CURSOR_DELAY_MS = 60L
        const val CLOSE_DELAY_MS = 500L
    }
}
