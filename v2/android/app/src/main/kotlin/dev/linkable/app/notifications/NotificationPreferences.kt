package dev.linkable.app.notifications

import android.content.Context
import dev.linkable.core.api.NotificationSettings
import dev.linkable.core.api.NotifyingApp
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.updateAndGet
import org.json.JSONArray
import org.json.JSONException

/** The switches of the Notifications page and the apps it lists. */
internal class NotificationPreferences(context: Context) {
    private val preferences = context.getSharedPreferences("notification-settings", Context.MODE_PRIVATE)
    private val current = MutableStateFlow(load())
    val settings: StateFlow<NotificationSettings> = current.asStateFlow()

    fun setOn(on: Boolean) = change { it.copy(on = on) }
    fun setTerminalAlertsOn(on: Boolean) = change { it.copy(terminalAlertsOn = on) }
    fun setAllowed(packageName: String, allowed: Boolean) = change { settings ->
        settings.copy(apps = settings.apps.map { if (it.packageName == packageName) it.copy(allowed = allowed) else it })
    }

    fun blocked(): Set<String> = current.value.apps.filterNot { it.allowed }.map { it.packageName }.toSet()

    /** An app has posted something that could be shown on the PC. */
    fun remember(packageName: String, label: String) {
        if (current.value.apps.firstOrNull()?.let { it.packageName == packageName && it.label == label } == true) return
        change { settings ->
            val known = settings.apps.firstOrNull { it.packageName == packageName }
            val apps = listOf(NotifyingApp(packageName, label, known?.allowed ?: true)) +
                settings.apps.filterNot { it.packageName == packageName }
            // Never drop a "no" of the user.
            val dropped = if (apps.size > MAX_APPS) apps.indexOfLast(NotifyingApp::allowed) else -1
            settings.copy(apps = apps.filterIndexed { index, _ -> index != dropped })
        }
    }

    private fun change(update: (NotificationSettings) -> NotificationSettings) {
        val now = current.updateAndGet(update)
        val apps = JSONArray()
        for (app in now.apps) apps.put(JSONArray().put(app.packageName).put(app.label).put(app.allowed))
        preferences.edit().putBoolean("enabled", now.on).putBoolean("alerts", now.terminalAlertsOn)
            .putString("apps", apps.toString()).apply()
    }

    private fun load(): NotificationSettings {
        val apps = try {
            val rows = JSONArray(preferences.getString("apps", null) ?: "[]")
            (0 until rows.length()).mapNotNull { index ->
                val row = rows.optJSONArray(index) ?: return@mapNotNull null
                val name = row.optString(0).ifBlank { return@mapNotNull null }
                NotifyingApp(name, row.optString(1), row.optBoolean(2, true))
            }
        } catch (_: JSONException) {
            emptyList()
        }
        return NotificationSettings(preferences.getBoolean("enabled", true), preferences.getBoolean("alerts", true), apps)
    }

    private companion object {
        const val MAX_APPS = 256
    }
}
