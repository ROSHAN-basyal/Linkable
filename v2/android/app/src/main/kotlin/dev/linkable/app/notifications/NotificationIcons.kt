package dev.linkable.app.notifications

import android.content.Context
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import dev.linkable.core.pairing.hex
import dev.linkable.core.pairing.sha256
import java.io.ByteArrayOutputStream

/** App icons as small PNGs, within the limits of docs/PROTOCOL.md 3.3. */
internal class NotificationIcons(private val context: Context) {
    private val cache = LinkedHashMap<String, AppIcon>(16, 0.75f, true)

    /** [info] comes from the notification itself and helps when Android hides the app from us. */
    fun get(packageName: String, info: ApplicationInfo?): AppIcon? {
        cache[packageName]?.let { return it }
        val icon = draw(packageName, info) ?: return null
        cache[packageName] = icon
        if (cache.size > MAX_ICONS) cache.remove(cache.keys.first())
        return icon
    }

    /** Icons change with updates and themes. */
    fun clear() = cache.clear()

    private fun draw(packageName: String, info: ApplicationInfo?): AppIcon? = try {
        val packages = context.packageManager
        val drawable = try {
            packages.getApplicationIcon(packageName)
        } catch (_: Exception) {
            info?.let(packages::getApplicationIcon) ?: packages.defaultActivityIcon
        }
        SIZES.asSequence().firstNotNullOfOrNull { encode(drawable, it) }
    } catch (_: Exception) {
        // The PC shows its own symbol then.
        null
    }

    private fun encode(drawable: Drawable, size: Int): AppIcon? {
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        try {
            val own = drawable.constantState?.newDrawable(context.resources) ?: drawable
            own.setBounds(0, 0, size, size)
            own.draw(Canvas(bitmap))
            val output = ByteArrayOutputStream()
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, output) || output.size() > MAX_BYTES) return null
            val png = output.toByteArray()
            return AppIcon(sha256(png).hex(), png)
        } finally {
            bitmap.recycle()
        }
    }

    private companion object {
        val SIZES = intArrayOf(96, 64, 48)
        const val MAX_BYTES = 65_536
        const val MAX_ICONS = 64
    }
}

internal class AppIcon(val hash: String, val png: ByteArray)
