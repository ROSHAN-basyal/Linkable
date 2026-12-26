package dev.linkable.app.notifications

import android.content.Context
import android.util.AtomicFile
import dev.linkable.core.notification.NotificationHistory
import dev.linkable.core.pairing.hex
import dev.linkable.core.pairing.sha256
import java.io.File
import java.io.IOException
import java.security.SecureRandom

/** What each PC has been told, as salted hashes. Lives outside of backups: on another phone it would mean nothing. */
internal class NotificationHistoryStore(context: Context) {
    private val directory = File(context.noBackupFilesDir, "notification-history")

    val salt: ByteArray by lazy {
        val file = AtomicFile(File(directory, "salt"))
        val existing = try { file.readFully() } catch (_: IOException) { null }
        existing?.takeIf { it.size == SALT_SIZE } ?: ByteArray(SALT_SIZE).also {
            SecureRandom().nextBytes(it)
            write(file, it)
        }
    }

    fun load(pcId: String): NotificationHistory = try {
        NotificationHistory.decode(file(pcId).readFully().decodeToString())
    } catch (_: IOException) {
        NotificationHistory()
    }

    fun save(pcId: String, history: NotificationHistory) = write(file(pcId), history.encode().encodeToByteArray())

    fun forget(pcId: String) = file(pcId).delete()

    private fun file(pcId: String) = AtomicFile(File(directory, sha256(salt, pcId.encodeToByteArray()).hex()))

    private fun write(file: AtomicFile, bytes: ByteArray) {
        val stream = try { file.startWrite() } catch (_: IOException) { return }
        try {
            stream.write(bytes)
            file.finishWrite(stream)
        } catch (_: IOException) {
            // With the older state the PC may get something twice, quietly.
            file.failWrite(stream)
        }
    }

    private companion object {
        const val SALT_SIZE = 32
    }
}
