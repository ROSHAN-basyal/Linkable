package dev.linkable.app.ui.notifications

import android.content.pm.PackageManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toBitmap
import dev.linkable.app.R
import dev.linkable.app.ui.Asks
import dev.linkable.app.ui.Hairline
import dev.linkable.app.ui.IconAction
import dev.linkable.app.ui.Margin
import dev.linkable.app.ui.NeedRow
import dev.linkable.app.ui.PageFrame
import dev.linkable.app.ui.PcButton
import dev.linkable.app.ui.SectionTitle
import dev.linkable.app.ui.SmallIcon
import dev.linkable.app.ui.SwitchRow
import dev.linkable.app.ui.listPadding
import dev.linkable.app.ui.pcName
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.NotifyingApp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun NotificationsScreen(
    state: LinkableState,
    linkable: dev.linkable.core.api.Linkable,
    asks: Asks,
    onOpenPc: () -> Unit,
    bottom: Dp,
    modifier: Modifier = Modifier,
) {
    val settings = state.notifications
    val pc = state.pcName()
    var search by rememberSaveable { mutableStateOf("") }
    val access = state.phone.notificationAccess
    val shown = matching(settings.apps, search)

    PageFrame(
        title = stringResource(R.string.notifications),
        modifier = modifier,
        trailing = { PcButton(pc, state.connection, onOpenPc) },
    ) {
        LazyColumn(Modifier.fillMaxSize().imePadding(), contentPadding = listPadding(bottom)) {
            item(key = "main") {
                if (access) {
                    SwitchRow(stringResource(R.string.show_on_pc, pc), settings.on, linkable::setNotificationsOn)
                } else {
                    NeedRow(stringResource(R.string.ask_access, pc), asks.notificationAccess)
                }
            }
            item(key = "terminals") {
                if (state.phone.canPostNotifications || !settings.terminalAlertsOn) {
                    SwitchRow(
                        stringResource(R.string.tell_me_terminal),
                        settings.terminalAlertsOn,
                        onChange = { on ->
                            linkable.setTerminalAlertsOn(on)
                            if (on && !state.phone.canPostNotifications) asks.postNotifications()
                        },
                    )
                } else {
                    NeedRow(stringResource(R.string.tell_me_terminal), asks.postNotifications)
                }
            }
            if (access) {
                item(key = "apps") {
                    Hairline(Modifier.padding(vertical = 8.dp))
                    SectionTitle(stringResource(R.string.apps))
                }
                if (settings.apps.isEmpty()) {
                    item(key = "none") {
                        Text(
                            stringResource(R.string.apps_empty),
                            Modifier.padding(horizontal = Margin, vertical = 8.dp),
                            style = Linkable.support,
                            color = Linkable.colors.ink2,
                        )
                    }
                }
                // A handful of apps is quicker to read than to search.
                if (settings.apps.size > SEARCH_FROM) {
                    item(key = "search") { SearchField(search) { search = it } }
                }
                items(shown, key = { "app/" + it.packageName }) { app ->
                    SwitchRow(
                        title = app.label.ifBlank { app.packageName },
                        checked = app.allowed,
                        onChange = { linkable.setAppAllowed(app.packageName, it) },
                        enabled = settings.on,
                        leading = { AppIcon(app) },
                    )
                }
                if (shown.isEmpty() && search.isNotBlank()) {
                    item(key = "nothing") {
                        Text(
                            stringResource(R.string.no_app_found, search.trim()),
                            Modifier.padding(horizontal = Margin, vertical = 16.dp),
                            style = Linkable.support,
                            color = Linkable.colors.ink2,
                        )
                    }
                }
            }
        }
    }
}

fun matching(apps: List<NotifyingApp>, search: String): List<NotifyingApp> {
    val words = search.trim().split(' ').filter { it.isNotEmpty() }
    return apps.filter { app -> words.all { app.label.contains(it, ignoreCase = true) } }
}

@Composable
private fun SearchField(value: String, onChange: (String) -> Unit) = OutlinedTextField(
    value = value,
    onValueChange = onChange,
    modifier = Modifier.fillMaxWidth().padding(horizontal = Margin, vertical = 4.dp),
    placeholder = { Text(stringResource(R.string.search_apps), style = Linkable.row) },
    leadingIcon = { SmallIcon(R.drawable.ic_search) },
    trailingIcon = if (value.isEmpty()) null else {
        { IconAction(R.drawable.ic_close, stringResource(R.string.clear_search), { onChange("") }) }
    },
    singleLine = true,
    textStyle = Linkable.row,
    shape = Linkable.control,
    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
    colors = OutlinedTextFieldDefaults.colors(
        focusedContainerColor = Linkable.colors.raised,
        unfocusedContainerColor = Linkable.colors.raised,
        unfocusedBorderColor = Linkable.colors.line,
    ),
)

@Composable
private fun AppIcon(app: NotifyingApp) {
    val context = LocalContext.current
    val size = with(LocalDensity.current) { ICON.roundToPx() }
    val icon by produceState<ImageBitmap?>(null, app.packageName, size) {
        value = withContext(Dispatchers.IO) {
            try {
                context.packageManager.getApplicationIcon(app.packageName).toBitmap(size, size).asImageBitmap()
            } catch (_: PackageManager.NameNotFoundException) {
                null
            }
        }
    }
    val image = icon
    if (image != null) {
        Image(image, contentDescription = null, Modifier.size(ICON))
    } else {
        Box(Modifier.size(ICON).clip(Linkable.key).background(Linkable.colors.petrolSoft), contentAlignment = Alignment.Center) {
            Text(app.label.trim().take(1).uppercase(), style = Linkable.button, color = Linkable.colors.onPetrolSoft)
        }
    }
}

private val ICON = 36.dp
private const val SEARCH_FROM = 6
