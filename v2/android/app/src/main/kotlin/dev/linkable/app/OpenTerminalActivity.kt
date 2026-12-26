package dev.linkable.app

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * Where the notifications of terminals lead. It is a door of its own because the main activity has to be open to all
 * apps, and only Linkable itself may say which terminal to show.
 */
class OpenTerminalActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pcId = intent.getStringExtra(PC)
        val terminal = intent.getStringExtra(TERMINAL)
        if (pcId != null && terminal != null) appGraph.openAlert(pcId, terminal)
        startActivity(
            Intent(this, MainActivity::class.java).addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP,
            ),
        )
        finish()
    }

    internal companion object {
        const val PC = "pc"
        const val TERMINAL = "terminal"
    }
}
