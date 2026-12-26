package dev.linkable.app.files

import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.provider.MediaStore
import android.provider.MediaStore.MediaColumns
import android.webkit.MimeTypeMap
import dev.linkable.core.files.DownloadPartial
import dev.linkable.core.files.DownloadStorage
import dev.linkable.core.files.IncomingOffer
import dev.linkable.core.files.PublishedDownload
import dev.linkable.core.pairing.hex
import dev.linkable.core.pairing.sha256
import dev.linkable.core.protocol.cutToUtf8
import dev.linkable.core.protocol.safeFileName
import dev.linkable.core.protocol.utf8Size
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONException
import org.json.JSONObject

/**
 * Received files in Download/Linkable. MediaStore keeps an unfinished file hidden from everybody else ("pending") and
 * deletes it after a week. The journal remembers which of its rows belongs to which transfer.
 */
internal class MediaDownloads(
    context: Context,
    private val clock: () -> Long = System::currentTimeMillis,
    private val volume: () -> Long = { StatFs(Environment.getExternalStorageDirectory().path).availableBytes },
) : DownloadStorage {
    private val resolver = context.contentResolver
    private val journal = context.getSharedPreferences("downloads", Context.MODE_PRIVATE)
    private val inUse = ConcurrentHashMap.newKeySet<String>()
    private val lock = Any()

    override fun freeBytes(): Long = volume()

    override fun open(pcId: String, offer: IncomingOffer): DownloadPartial = synchronized(lock) {
        val key = key(pcId, offer.id)
        val known = read(key)?.takeIf { row(it.uri)?.pending == true }
        val uri = if (known != null) known.uri else {
            limitPartials(pcId)
            resolver.insert(DOWNLOADS, ContentValues().apply {
                put(MediaColumns.DISPLAY_NAME, "Linkable-$key.part")
                put(MediaColumns.MIME_TYPE, mimeOf(offer.name))
                put(MediaColumns.RELATIVE_PATH, FOLDER)
                put(MediaColumns.IS_PENDING, 1)
            }) ?: throw IOException("Cannot create the file")
        }
        inUse += key
        try {
            write(key, Entry(uri, group(pcId), clock(), null))
        } catch (error: IOException) {
            inUse -= key
            if (known == null) delete(uri)
            throw error
        }
        Partial(key, pcId, uri, safeFileName(offer.name))
    }

    override fun published(pcId: String, id: String): PublishedDownload? {
        val entry = read(key(pcId, id)) ?: return null
        val hash = entry.sha256 ?: return null
        val row = row(entry.uri)?.takeUnless { it.pending } ?: return null
        return PublishedDownload(row.name, entry.uri.toString(), hash)
    }

    override fun discard(pcId: String, id: String) = synchronized(lock) { drop(key(pcId, id)) }

    override fun discardAll(pcId: String) = synchronized(lock) {
        val group = group(pcId)
        entries().filter { it.second.group == group }.forEach { (key, _) -> drop(key) }
    }

    /** The oldest ones that nobody works on go first (docs/PROTOCOL.md 5.3). */
    private fun limitPartials(pcId: String) {
        val group = group(pcId)
        val partials = entries().filter { (_, entry) -> entry.group == group && entry.sha256 == null }
        val idle = partials.filterNot { it.first in inUse }.sortedBy { it.second.time }
        idle.take((partials.size - MAX_PARTIALS + 1).coerceAtLeast(0)).forEach { (key, _) -> drop(key) }
    }

    private fun drop(key: String) {
        val entry = read(key) ?: return
        if (row(entry.uri)?.pending == true) delete(entry.uri)
        journal.edit().remove(key).apply()
    }

    private fun delete(uri: Uri) {
        // Zero rows means that somebody else was faster.
        resolver.delete(uri, null, null)
    }

    private inner class Partial(
        private val key: String,
        private val pcId: String,
        private val uri: Uri,
        private val name: String,
    ) : DownloadPartial {
        override fun length(): Long = descriptor("r").use { it.statSize }.also { if (it < 0) throw IOException("Unknown size") }
        override fun input(): InputStream = ParcelFileDescriptor.AutoCloseInputStream(descriptor("r"))
        override fun append(): OutputStream = ParcelFileDescriptor.AutoCloseOutputStream(descriptor("wa"))
        override fun clear() = descriptor("rwt").close()

        override fun publish(sha256: String): PublishedDownload = synchronized(lock) {
            // First the note, then the file: if the app dies in between, the PC still gets its answer after a restart.
            write(key, Entry(uri, group(pcId), clock(), sha256))
            val changed = resolver.update(uri, ContentValues().apply {
                put(MediaColumns.DISPLAY_NAME, freeName(name))
                put(MediaColumns.IS_PENDING, 0)
            }, null, null)
            if (changed != 1) throw IOException("Cannot finish the file")
            PublishedDownload(row(uri)?.name ?: name, uri.toString(), sha256)
        }

        override fun close() {
            inUse -= key
        }

        private fun descriptor(mode: String): ParcelFileDescriptor =
            resolver.openFileDescriptor(uri, mode) ?: throw IOException("The file is not available")
    }

    /** Never overwrites: "photo.jpg", "photo (2).jpg", and so on. */
    private fun freeName(name: String): String {
        val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        val extension = name.substring(dot)
        for (number in 1..MAX_COPIES) {
            val mark = if (number == 1) "" else " ($number)"
            val stem = name.substring(0, dot).cutToUtf8(MAX_NAME_BYTES - mark.utf8Size() - extension.utf8Size())
            val candidate = stem + mark + extension
            if (!exists(candidate)) return candidate
        }
        throw IOException("Too many files with the same name")
    }

    private fun exists(name: String): Boolean = resolver.query(
        DOWNLOADS, arrayOf(MediaColumns._ID), "${MediaColumns.RELATIVE_PATH} = ? AND ${MediaColumns.DISPLAY_NAME} = ?",
        arrayOf(FOLDER, name), null,
    )?.use { it.moveToFirst() } ?: throw IOException("Cannot look into the folder")

    private fun row(uri: Uri): Row? = resolver.query(
        uri, arrayOf(MediaColumns.DISPLAY_NAME, MediaColumns.IS_PENDING), null, null, null,
    )?.use { if (it.moveToFirst()) Row(it.getString(0).orEmpty(), it.getInt(1) != 0) else null }

    private fun entries(): List<Pair<String, Entry>> = journal.all.keys.mapNotNull { key -> read(key)?.let { key to it } }

    private fun read(key: String): Entry? = try {
        journal.getString(key, null)?.let(::JSONObject)?.let {
            Entry(
                ContentUris.withAppendedId(DOWNLOADS, it.getLong("row")), it.getString("pc"), it.getLong("time"),
                it.optString("sha256").ifEmpty { null },
            )
        }
    } catch (_: JSONException) {
        null
    }

    private fun write(key: String, entry: Entry) {
        val editor = journal.edit()
        // Rows of MediaStore are gone after a week too, and the PC does not ask again after that time.
        entries().filter { clock() - it.second.time > MAX_AGE }.forEach { editor.remove(it.first) }
        val json = JSONObject().put("row", ContentUris.parseId(entry.uri)).put("pc", entry.group).put("time", entry.time)
            .put("sha256", entry.sha256)
        if (!editor.putString(key, json.toString()).commit()) throw IOException("Cannot save the state")
    }

    private class Row(val name: String, val pending: Boolean)
    private class Entry(val uri: Uri, val group: String, val time: Long, val sha256: String?)

    private companion object {
        val DOWNLOADS: Uri = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val FOLDER = "${Environment.DIRECTORY_DOWNLOADS}/Linkable/"
        const val MAX_PARTIALS = 20
        const val MAX_COPIES = 10_000
        const val MAX_NAME_BYTES = 200
        const val MAX_AGE = 7L * 24 * 60 * 60 * 1000

        fun group(pcId: String) = pcId.take(16)
        fun key(pcId: String, id: String) = sha256(pcId.encodeToByteArray(), byteArrayOf(0), id.encodeToByteArray()).hex()
    }
}

/** By the extension, because MediaStore would add a second one to a file whose type does not fit its name. */
internal fun mimeOf(name: String): String =
    MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
