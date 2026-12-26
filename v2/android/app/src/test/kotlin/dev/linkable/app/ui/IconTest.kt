package dev.linkable.app.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.drawable.AdaptiveIconDrawable
import android.graphics.drawable.Drawable
import androidx.test.core.app.ApplicationProvider
import com.github.takahirom.roborazzi.captureRoboImage
import dev.linkable.app.R
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode

/** The icons as a launcher and the status bar show them: masked, tinted by the user's theme, and very small. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class IconTest {
    @Test fun icons() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        fun drawable(id: Int) = checkNotNull(context.getDrawable(id)).mutate()
        val picture = Bitmap.createBitmap(1000, 260, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(picture).apply { drawColor(Color.LTGRAY) }
        fun Drawable.at(x: Int, size: Int) {
            setBounds(x, 20, x + size, 20 + size)
            draw(canvas)
        }
        drawable(R.mipmap.ic_launcher).at(20, 216)
        drawable(R.mipmap.ic_launcher).at(260, 48)
        val plain = checkNotNull((drawable(R.mipmap.ic_launcher) as AdaptiveIconDrawable).monochrome)
        plain.setTint(Color.rgb(0, 60, 50))
        plain.at(330, 216)
        canvas.drawRect(560f, 0f, 1000f, 260f, android.graphics.Paint().apply { color = Color.BLACK })
        drawable(R.drawable.ic_stat_linkable).at(580, 192)
        drawable(R.drawable.ic_stat_linkable).at(800, 48)
        drawable(R.drawable.ic_stat_linkable).at(870, 24)
        picture.captureRoboImage("src/test/screenshots/icons.png")
    }
}
