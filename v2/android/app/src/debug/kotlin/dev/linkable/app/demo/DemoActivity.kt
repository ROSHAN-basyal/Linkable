package dev.linkable.app.demo

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.remember
import dev.linkable.app.terminal.TerminalScreens
import dev.linkable.app.terminal.TermlibScreen
import dev.linkable.app.ui.LinkableApp
import dev.linkable.app.ui.Preferences
import dev.linkable.app.ui.theme.LinkableTheme

/**
 * The whole app against a PC that exists only in memory: `adb shell am start -n dev.linkable.app/.demo.DemoActivity`.
 * For trying the real terminal and the real keyboard without a PC. Debug builds only.
 */
class DemoActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            LinkableTheme {
                LinkableApp(
                    linkable = remember {
                        DemoLinkable().apply {
                            prepare = { info ->
                                if (info.id == Demo.cargo.id) {
                                    DemoLink(info, content = { columns, rows -> if (columns > 100) DemoScreens.wide(columns, rows) else DemoScreens.cargo }, pcSize = 150 to 42)
                                } else {
                                    DemoLink(info)
                                }
                            }
                        }
                    },
                    preferences = remember { Preferences(this) },
                    screens = remember { TerminalScreens(::TermlibScreen) },
                )
            }
        }
    }
}
