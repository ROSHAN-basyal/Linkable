package dev.linkable.app.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import dev.linkable.app.R
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.OfflineReason

val LinkableState.currentPc get() = pcs.firstOrNull { it.id == currentPcId } ?: pcs.firstOrNull()

@Composable
fun LinkableState.pcName(): String = currentPc?.name?.ifBlank { null } ?: stringResource(R.string.your_pc)

/** One or two words, for places that only have room for the state. */
@Composable
fun shortState(connection: Connection): String = stringResource(
    when (connection) {
        is Connection.Connected -> R.string.state_connected
        Connection.Connecting -> R.string.state_connecting
        is Connection.Offline -> if (connection.reason == OfflineReason.NoWifi) R.string.state_no_wifi else R.string.state_offline
        Connection.NoPc -> R.string.state_no_pc
    },
)

/** What is wrong, as a heading. */
@Composable
fun offlineTitle(reason: OfflineReason, pc: String): String = stringResource(
    when (reason) {
        OfflineReason.NoWifi -> R.string.offline_no_wifi_title
        OfflineReason.PcNotFound -> R.string.offline_not_found_title
        OfflineReason.NotTrusted -> R.string.offline_not_trusted_title
        OfflineReason.WrongVersion -> R.string.offline_version_title
        OfflineReason.Failed -> R.string.offline_failed_title
    },
    pc,
)

/** What to do about it, unless the button below already says so. */
@Composable
fun offlineHelp(reason: OfflineReason, pc: String): String? = when (reason) {
    OfflineReason.NoWifi -> R.string.offline_no_wifi_help
    OfflineReason.PcNotFound -> R.string.offline_not_found_help
    OfflineReason.WrongVersion -> R.string.offline_version_help
    OfflineReason.NotTrusted, OfflineReason.Failed -> null
}?.let { stringResource(it, pc) }

/** The one thing to do about it. */
@Composable
fun offlineAction(reason: OfflineReason, onReconnect: () -> Unit, onPair: () -> Unit): Pair<String, () -> Unit> {
    val context = LocalContext.current
    return when (reason) {
        OfflineReason.NoWifi -> stringResource(R.string.wifi_settings) to { context.openWifiSettings() }
        OfflineReason.NotTrusted -> stringResource(R.string.pair_again) to onPair
        else -> stringResource(R.string.try_again) to onReconnect
    }
}

/** Both in one line or two, for places without room for a heading. */
@Composable
fun offlineText(reason: OfflineReason, pc: String): String = stringResource(
    when (reason) {
        OfflineReason.NoWifi -> R.string.offline_no_wifi
        OfflineReason.PcNotFound -> R.string.offline_not_found
        OfflineReason.NotTrusted -> R.string.offline_not_trusted
        OfflineReason.WrongVersion -> R.string.offline_version
        OfflineReason.Failed -> R.string.offline_failed
    },
    pc,
)
