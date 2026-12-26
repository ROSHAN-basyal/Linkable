package dev.linkable.app.files

import android.content.ContentProvider
import android.content.ContentUris
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.MediaStore.MediaColumns
import java.io.File
import java.io.FileNotFoundException

/** As much of Android's MediaStore as downloads need: rows with a name and a pending flag, and a file for each. */
internal class FakeMediaStore : ContentProvider() {
    class Row(var name: String, var pending: Boolean, val file: File)

    val rows = sortedMapOf<Long, Row>()
    private var last = 0L

    override fun onCreate() = true
    override fun getType(uri: Uri) = "application/octet-stream"

    override fun insert(uri: Uri, values: ContentValues?): Uri {
        val id = ++last
        val file = File.createTempFile("media", null).apply { deleteOnExit() }
        rows[id] = Row(values?.getAsString(MediaColumns.DISPLAY_NAME).orEmpty(), values?.getAsInteger(MediaColumns.IS_PENDING) == 1, file)
        return ContentUris.withAppendedId(uri, id)
    }

    override fun query(uri: Uri, columns: Array<String>?, where: String?, args: Array<String>?, order: String?): Cursor {
        val names = columns ?: arrayOf(MediaColumns._ID)
        val found = uri.lastPathSegment?.toLongOrNull()?.let { id -> rows.filterKeys { it == id } }
            // Like the real one, a search leaves out unfinished files.
            ?: rows.filterValues { !it.pending && it.name == args?.last() }
        return MatrixCursor(names).apply {
            for ((id, row) in found) addRow(names.map {
                when (it) {
                    MediaColumns._ID -> id
                    MediaColumns.DISPLAY_NAME -> row.name
                    else -> if (row.pending) 1 else 0
                }
            })
        }
    }

    override fun update(uri: Uri, values: ContentValues?, where: String?, args: Array<String>?): Int {
        val row = rows[ContentUris.parseId(uri)] ?: return 0
        values?.getAsString(MediaColumns.DISPLAY_NAME)?.let { row.name = it }
        values?.getAsInteger(MediaColumns.IS_PENDING)?.let { row.pending = it == 1 }
        return 1
    }

    override fun delete(uri: Uri, where: String?, args: Array<String>?): Int =
        if (rows.remove(ContentUris.parseId(uri)) != null) 1 else 0

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val row = rows[ContentUris.parseId(uri)] ?: throw FileNotFoundException()
        return ParcelFileDescriptor.open(row.file, ParcelFileDescriptor.parseMode(mode))
    }
}
