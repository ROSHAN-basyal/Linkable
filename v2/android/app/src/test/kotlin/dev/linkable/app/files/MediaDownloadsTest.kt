package dev.linkable.app.files

import android.app.Application
import android.content.pm.ProviderInfo
import android.provider.MediaStore
import androidx.test.core.app.ApplicationProvider
import dev.linkable.core.files.IncomingOffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class MediaDownloadsTest {
    private val context = ApplicationProvider.getApplicationContext<Application>()
    private val media = Robolectric.buildContentProvider(FakeMediaStore::class.java)
        .create(ProviderInfo().apply { authority = MediaStore.AUTHORITY }).get()
    private var now = 1_000_000L
    private val downloads get() = MediaDownloads(context, { now }, { 1L })

    private fun offer(id: String, name: String = "photo.jpg") = IncomingOffer(id, name, 3, "image/jpeg", 0)

    @Test fun aPartialSurvivesARestartAndIsHiddenUntilItIsComplete() {
        downloads.open("pc", offer("a")).use { partial -> partial.append().use { it.write(byteArrayOf(1, 2)) } }
        assertTrue(media.rows.values.single().pending)
        downloads.open("pc", offer("a")).use { partial ->
            assertEquals(2, partial.length())
            partial.append().use { it.write(3) }
            assertArrayEquals(byteArrayOf(1, 2, 3), partial.input().use { it.readBytes() })
            val published = partial.publish("ab".repeat(32))
            assertEquals("photo.jpg", published.name)
        }
        assertFalse(media.rows.values.single().pending)
        assertEquals("ab".repeat(32), downloads.published("pc", "a")?.sha256)
        assertNull(downloads.published("other", "a"))
        // What the user has is never deleted by a late cancel.
        downloads.discard("pc", "a")
        assertEquals(1, media.rows.size)
    }

    @Test fun clearingStartsAtZero() {
        downloads.open("pc", offer("a")).use { partial ->
            partial.append().use { it.write(byteArrayOf(1, 2)) }
            partial.clear()
            assertEquals(0, partial.length())
            partial.append().use { it.write(9) }
            assertEquals(1, partial.length())
        }
    }

    @Test fun nothingIsOverwritten() {
        val names = listOf("photo.jpg", "photo.jpg", "photo.jpg", "../../etc/passwd", "a".repeat(300) + ".txt", "a".repeat(300) + ".txt")
        val saved = names.mapIndexed { index, name -> downloads.open("pc", offer("$index", name)).use { it.publish("ab".repeat(32)).name } }
        assertEquals(listOf("photo.jpg", "photo (2).jpg", "photo (3).jpg", "passwd"), saved.take(4))
        assertTrue(saved.drop(4).all { it.length == 200 && it.endsWith(".txt") })
        assertEquals(6, saved.toSet().size)
    }

    @Test fun onlyTwentyPartialsPerPcAreKeptAndNeverTheOneInUse() {
        val busy = downloads
        val oldest = busy.open("pc", offer("busy"))
        repeat(25) {
            now++
            busy.open("pc", offer("id$it")).close()
        }
        now++
        busy.open("other-pc", offer("x")).close()
        assertEquals(21, media.rows.size)
        assertEquals(0, oldest.length())
        busy.discardAll("pc")
        assertEquals(1, media.rows.size)
        assertNotNull(busy.open("other-pc", offer("x")))
        assertEquals(1, media.rows.size)
    }
}
