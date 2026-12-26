package dev.linkable.app

import android.content.Context
import android.util.Base64
import dev.linkable.app.lan.parseEndpoint
import dev.linkable.core.api.PairedPc
import dev.linkable.core.pairing.deviceId
import dev.linkable.core.protocol.cleanDeviceName
import dev.linkable.core.session.ControlTarget
import dev.linkable.core.transport.Endpoint
import org.json.JSONArray
import org.json.JSONObject

internal class PcStore(context: Context) {
    private val preferences = context.getSharedPreferences("paired_devices", Context.MODE_PRIVATE)

    fun hasPairedPc(): Boolean = read().pcs.isNotEmpty()

    fun read(): SavedPcs = runCatching {
        val root = JSONObject(preferences.getString(STATE_KEY, "{}") ?: "{}")
        val saved = root.optJSONArray("pcs") ?: JSONArray()
        val pcs = (0 until minOf(saved.length(), LIMIT)).mapNotNull { index ->
            val item = saved.optJSONObject(index) ?: return@mapNotNull null
            val pin = runCatching { Base64.decode(item.getString("spki"), Base64.NO_WRAP) }.getOrNull()
                ?.takeIf { it.size in 1..512 } ?: return@mapNotNull null
            val id = deviceId(pin)
            val lastConnected = item.optLong("seen").takeIf { it > 0 }
            val endpoint = parseEndpoint(item.optString("address"), item.optInt("port"))
            SavedPc(PairedPc(id, cleanDeviceName(item.optString("name")), lastConnected), pin, endpoint)
        }.distinctBy { it.info.id }
        val selected = root.optString("selected").takeIf { id -> pcs.any { it.info.id == id } }
        SavedPcs(pcs, selected ?: pcs.firstOrNull()?.info?.id)
    }.getOrDefault(SavedPcs(emptyList(), null))

    fun write(state: SavedPcs): Boolean {
        val pcs = JSONArray()
        require(state.pcs.size <= LIMIT)
        state.pcs.forEach { pc ->
            pcs.put(JSONObject().apply {
                put("spki", Base64.encodeToString(pc.pin, Base64.NO_WRAP))
                put("name", pc.info.name)
                put("seen", pc.info.lastConnected)
                put("address", pc.endpoint?.address?.hostAddress)
                put("port", pc.endpoint?.port)
            })
        }
        val value = JSONObject().put("pcs", pcs).put("selected", state.selected).toString()
        return preferences.edit().putString(STATE_KEY, value).commit()
    }

    companion object {
        private const val STATE_KEY = "state"
        const val LIMIT = 64
    }
}

internal class SavedPc(val info: PairedPc, val pin: ByteArray, val endpoint: Endpoint?, val pairing: Any = Any()) {
    fun target() = ControlTarget(info.id, pin, endpoint)
}

internal data class SavedPcs(val pcs: List<SavedPc>, val selected: String?) {
    fun current(): SavedPc? = pcs.firstOrNull { it.info.id == selected }
}
