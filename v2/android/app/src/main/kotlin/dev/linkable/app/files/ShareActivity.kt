package dev.linkable.app.files

import android.app.Activity
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.core.content.IntentCompat
import dev.linkable.app.R
import dev.linkable.app.appGraph

/**
 * Linkable in the share sheet. Choosing it there is the decision to send, so there is no second question; what is sent
 * where is shown by the toast and by a notification with "Cancel".
 */
class ShareActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // After a rotation the files are already on their way.
        if (savedInstanceState == null) {
            val files = sendable(sharedUris(intent))
            if (files.isEmpty()) Toast.makeText(applicationContext, R.string.core_only_files, Toast.LENGTH_LONG).show()
            else appGraph.sendShared(files)
        }
        finish()
    }
}

internal const val MAX_SHARED_FILES = 200

internal fun sharedUris(intent: Intent): List<Uri> = try {
    val streams = when (intent.action) {
        Intent.ACTION_SEND -> listOf(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
        Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        else -> emptyList()
    }.filterIsInstance<Uri>()
    // Android copies the streams into the clip. Apps that fill only the clip exist as well.
    streams.ifEmpty { clipUris(intent.clipData) }.distinct()
} catch (_: RuntimeException) {
    // Extras of other apps can contain anything.
    emptyList()
}

internal fun clipUris(clip: ClipData?): List<Uri> =
    if (clip == null) emptyList() else (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }

/** Permission to read shared files travels with the clip of an intent, and lasts as long as its receiver. */
internal fun clipOf(uris: List<Uri>): ClipData? = uris.firstOrNull()?.let { first ->
    ClipData.newRawUri("Linkable", first).apply { uris.drop(1).forEach { addItem(ClipData.Item(it)) } }
}
