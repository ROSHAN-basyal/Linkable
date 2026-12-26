package dev.linkable.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import dev.linkable.app.terminal.TerminalScreens
import dev.linkable.app.terminal.TermlibScreen
import dev.linkable.app.ui.LinkableApp
import dev.linkable.app.ui.Preferences
import dev.linkable.app.ui.theme.LinkableTheme

class MainActivity : ComponentActivity() {
    private var terminalToOpen by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val linkable = (application as LinkableHost).linkable
        // After a rotation the intent is still there, but it has already been followed.
        if (savedInstanceState == null) terminalToOpen = terminalIn(intent)
        setContent {
            LinkableTheme {
                val preferences = remember { Preferences(this) }
                LinkableApp(
                    linkable = linkable,
                    preferences = preferences,
                    screens = remember { TerminalScreens(::TermlibScreen) },
                    openTerminal = terminalToOpen,
                    onTerminalOpened = { terminalToOpen = null },
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        terminalIn(intent)?.let { terminalToOpen = it }
    }

    companion object {
        /** Opens one terminal. Its id is the last part of the intent's address: `linkable-terminal://view/<pc>/<terminal>`. */
        const val OPEN_TERMINAL = "dev.linkable.app.OPEN_TERMINAL"

        internal fun terminalIn(intent: Intent?): String? =
            if (intent?.action == OPEN_TERMINAL) intent.data?.lastPathSegment?.takeIf { it.length in 1..128 } else null
    }
}
