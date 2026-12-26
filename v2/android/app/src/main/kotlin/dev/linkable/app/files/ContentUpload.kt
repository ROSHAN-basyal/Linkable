package dev.linkable.app.files

import android.content.ContentResolver
import android.content.Context
import android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import dev.linkable.core.files.UploadSource
import dev.linkable.core.protocol.safeFileName
import java.io.IOException
import java.io.InputStream

/** A file that the user has shared or picked. Other apps provide it, so nothing about it can be relied on. */
internal class ContentUpload private constructor(
    private val resolver: ContentResolver,
    private val uri: Uri,
    override val name: String,
    override val size: Long?,
    override val mime: String,
    override val mtime: Long,
    private val releasePermission: () -> Unit,
) : UploadSource {
    override fun open(): InputStream {
        // Parts of two versions of a file would only fail at the very end, when the checksum does not match.
        if (mtime != modified(resolver, uri)) throw IOException("The file has changed")
        return resolver.openInputStream(uri) ?: throw IOException("The file is not available")
    }

    override fun release() = releasePermission()

    companion object {
        fun read(resolver: ContentResolver, uri: Uri, permissions: UploadPermissions): ContentUpload {
            val (name, announced) = resolver.query(
                uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null,
            )?.use { cursor ->
                if (!cursor.moveToFirst()) return@use null
                val name = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val size = cursor.getColumnIndex(OpenableColumns.SIZE)
                Pair(
                    if (name >= 0) cursor.getString(name) else null,
                    if (size >= 0 && !cursor.isNull(size)) cursor.getLong(size) else null,
                )
            } ?: Pair(null, null)
            // Some apps announce a wrong size. When the file itself disagrees, the size is better left open.
            val actual = resolver.openAssetFileDescriptor(uri, "r")?.use { it.length } ?: throw IOException("Not available")
            val size = announced?.takeIf { it >= 0 && (actual < 0 || actual == it) }
            val mime = resolver.getType(uri)?.takeIf(MIME_TYPE::matches) ?: mimeOf(name.orEmpty())
            val mtime = modified(resolver, uri)
            return ContentUpload(
                resolver, uri, safeFileName(name ?: uri.lastPathSegment ?: "file"), size, mime, mtime, permissions.retain(uri),
            )
        }

        private fun modified(resolver: ContentResolver, uri: Uri): Long = try {
            resolver.query(uri, arrayOf(DocumentsContract.Document.COLUMN_LAST_MODIFIED), null, null, null)?.use {
                val column = it.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
                if (column >= 0 && it.moveToFirst()) it.getLong(column).coerceAtLeast(0) else 0
            } ?: 0
        } catch (_: RuntimeException) {
            // Many providers do not know the column.
            0
        }

        private val MIME_TYPE = Regex("[A-Za-z0-9][A-Za-z0-9.+_-]{0,126}/[A-Za-z0-9][A-Za-z0-9.+_-]{0,126}")
    }
}

/** Android grants are shared by URI, even when several transfers use the same document. */
internal class UploadPermissions(private val resolver: ContentResolver) {
    private val users = mutableMapOf<Uri, Int>()

    @Synchronized
    fun retain(uri: Uri): () -> Unit {
        val count = users[uri]
        if (count == null) {
            // A share may grant only temporary access through the service.
            try {
                resolver.takePersistableUriPermission(uri, FLAG_GRANT_READ_URI_PERMISSION)
            } catch (_: SecurityException) {
                return {}
            }
        }
        users[uri] = (count ?: 0) + 1
        return { release(uri) }
    }

    @Synchronized
    private fun release(uri: Uri) {
        val count = users.getValue(uri)
        if (count == 1) {
            users.remove(uri)
            resolver.releasePersistableUriPermission(uri, FLAG_GRANT_READ_URI_PERMISSION)
        } else {
            users[uri] = count - 1
        }
    }
}

/**
 * What another app may ask us to send. Never a file path, and never something that Linkable itself provides: that would
 * let any app send Linkable's private files.
 */
internal fun Context.sendable(uris: List<Uri>): List<Uri> {
    val own = packageManager.getPackageInfo(packageName, PackageManager.GET_PROVIDERS).providers.orEmpty()
        .flatMap { it.authority.orEmpty().split(';') }
    return uris.filter {
        // An authority can start with a user id: "10@com.example".
        val authority = it.authority?.substringAfterLast('@').orEmpty()
        it.scheme == ContentResolver.SCHEME_CONTENT && authority.isNotEmpty() && authority !in own
    }
}
