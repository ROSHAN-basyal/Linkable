package dev.linkable.app.ui.pc

import androidx.annotation.RawRes
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.linkable.app.R
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.PageFrame
import dev.linkable.app.ui.listPadding
import dev.linkable.app.ui.rowAction
import dev.linkable.app.ui.theme.Linkable
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private class Licence(val what: String, val name: String, @param:RawRes val text: Int)

private val licences = listOf(
    Licence("Adwaita Mono", "SIL Open Font License 1.1", R.raw.license_adwaita_mono),
    Licence("ConnectBot Terminal", "Apache License 2.0", R.raw.license_apache_2),
    Licence("libvterm", "MIT License", R.raw.license_libvterm),
    Licence("AndroidX, Jetpack Compose, Kotlin", "Apache License 2.0", R.raw.license_apache_2),
)

@Composable
fun LicencesScreen(onBack: () -> Unit, bottom: Dp, modifier: Modifier = Modifier) {
    val resources = LocalResources.current
    var open by rememberSaveable { mutableStateOf<Int?>(null) }
    PageFrame(stringResource(R.string.licences), modifier, onBack = onBack) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = listPadding(bottom)) {
            items(licences.size) { index ->
                val licence = licences[index]
                Column(Modifier.fillMaxWidth().rowAction(null) { open = if (open == index) null else index }) {
                    Column(Modifier.padding(horizontal = Margin, vertical = 10.dp)) {
                        Text(licence.what, style = Linkable.row, color = Linkable.colors.ink)
                        Text(licence.name, style = Linkable.support, color = Linkable.colors.ink2)
                    }
                    if (open == index) {
                        val text by produceState("", licence) {
                            value = withContext(Dispatchers.IO) {
                                resources.openRawResource(licence.text).bufferedReader().use { it.readText() }
                            }
                        }
                        Text(
                            text,
                            Modifier.padding(start = Margin, end = Margin, bottom = 16.dp),
                            style = Linkable.support,
                            color = Linkable.colors.ink2,
                        )
                    }
                    Hairline()
                }
            }
        }
    }
}
