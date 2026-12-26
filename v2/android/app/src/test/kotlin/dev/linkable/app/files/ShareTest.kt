package dev.linkable.app.files

import android.content.ClipData
import android.content.Intent
import android.content.pm.ProviderInfo
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import dev.linkable.app.LinkableApplication
import dev.linkable.app.LinkableService
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowToast

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ShareTest {
    private val context = ApplicationProvider.getApplicationContext<LinkableApplication>()
    private fun uri(text: String): Uri = Uri.parse(text)

    private fun share(intent: Intent): Intent? {
        Robolectric.buildActivity(ShareActivity::class.java, intent).create().get().also { assertTrue(it.isFinishing) }
        return generateSequence { shadowOf(context).nextStartedService }.firstOrNull { it.clipData != null }
    }

    @Test fun aSharedFileGoesToTheServiceWithThePermissionToReadIt() {
        val started = share(Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uri("content://photos/1")))
        assertEquals(LinkableService::class.java.name, started?.component?.className)
        assertEquals(listOf(uri("content://photos/1")), clipUris(started?.clipData))
        assertTrue(requireNotNull(started).flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
    }

    @Test fun aDocumentGrantLastsUntilItsLastUploadReleasesIt() {
        val resolver = context.contentResolver
        val permissions = UploadPermissions(resolver)
        val document = uri("content://photos/picked")
        val first = permissions.retain(document)
        val second = permissions.retain(document)
        assertEquals(listOf(document), resolver.persistedUriPermissions.map { it.uri })
        first()
        assertEquals(listOf(document), resolver.persistedUriPermissions.map { it.uri })
        second()
        assertTrue(resolver.persistedUriPermissions.isEmpty())
    }

    @Test fun pathsAndLinkablesOwnFilesAreRefused() {
        shadowOf(context.packageManager).addOrUpdateProvider(ProviderInfo().apply {
            packageName = context.packageName
            name = "Own"
            authority = "dev.linkable.app.files;dev.linkable.app.other"
        })
        val bad = arrayListOf(
            uri("file:///data/data/dev.linkable.app/shared_prefs/paired_devices.xml"), uri("content://dev.linkable.app.files/x"),
            uri("content://0@dev.linkable.app.other/x"), uri("http://example.com/x"), uri("content:///x"), uri("/etc/hosts"),
        )
        assertNull(share(Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, bad)))
        assertEquals("Only files can be sent to the PC", ShadowToast.getTextOfLatestToast())
        bad += uri("content://photos/1")
        val started = share(Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, bad))
        assertEquals(listOf(uri("content://photos/1")), clipUris(started?.clipData))
    }

    @Test fun atMostTwoHundredFilesAtOnce() {
        val many = ArrayList(List(500) { uri("content://photos/$it") })
        val started = share(Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, many))
        assertEquals(200, started?.clipData?.itemCount)
        assertEquals(true, started?.getBooleanExtra("cut", false))
    }

    @Test fun strangeIntentsAreHarmless() {
        assertNull(share(Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, "just text")))
        assertNull(share(Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, "not an address")))
        assertNull(share(Intent(Intent.ACTION_VIEW, uri("content://photos/1"))))
        assertNull(share(Intent()))
        val clip = Intent(Intent.ACTION_SEND).apply { clipData = ClipData.newRawUri("", uri("content://photos/2")) }
        assertEquals(listOf(uri("content://photos/2")), clipUris(share(clip)?.clipData))
    }
}
