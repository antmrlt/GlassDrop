package dev.glassdrop

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.security.SecureRandom
import java.util.UUID

/** Protocole v2, identique à l'app Windows (voir PROTOCOLE.md). */
const val PORT = 53317
const val DISCOVERY_PORT = 53318
const val KIND_PC = 1
const val KIND_PHONE = 2
const val COMPANY_ID = 0xFFFF

val SERVICE_UUID: UUID = UUID.fromString("6f1d0001-5a1e-4c1a-9d2b-676c61737364")
val CH_REQUEST: UUID = UUID.fromString("6f1d0002-5a1e-4c1a-9d2b-676c61737364")
val CH_REPLY: UUID = UUID.fromString("6f1d0003-5a1e-4c1a-9d2b-676c61737364")
val CH_INFO: UUID = UUID.fromString("6f1d0004-5a1e-4c1a-9d2b-676c61737364")

data class HostInfo(val ssid: String, val pass: String, val ip: String, val port: Int) {
    fun json() = JSONObject().put("ssid", ssid).put("pass", pass).put("ip", ip).put("port", port)

    companion object {
        fun of(o: JSONObject?): HostInfo? = o?.let { HostInfo(it.optString("ssid"), it.optString("pass"), it.optString("ip"), it.optInt("port", PORT)) }
    }
}

data class Request(
    val token: String,
    val id: String,
    val name: String,
    val kind: String,
    val files: List<Pair<String, Long>>,
    val text: String? = null,
    val host: HostInfo? = null,
    val lan: List<String> = emptyList(),
) {
    fun json(): String = JSONObject()
        .put("v", 2).put("token", token).put("id", id).put("name", name).put("kind", kind)
        .put("files", JSONArray().apply { files.forEach { put(JSONArray().put(it.first).put(it.second)) } })
        .put("text", text ?: JSONObject.NULL)
        .put("host", host?.json() ?: JSONObject.NULL)
        .put("lan", JSONArray(lan))
        .toString()

    companion object {
        fun parse(s: String): Request? = runCatching {
            val o = JSONObject(s)
            val fa = o.getJSONArray("files")
            Request(
                o.getString("token"), o.optString("id"), o.optString("name", "?"), o.optString("kind", "pc"),
                (0 until fa.length()).map { fa.getJSONArray(it).let { f -> f.getString(0) to f.getLong(1) } },
                o.optString("text").takeIf { o.has("text") && !o.isNull("text") },
                if (o.isNull("host")) null else HostInfo.of(o.optJSONObject("host")),
                o.optJSONArray("lan")?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList(),
            )
        }.getOrNull()
    }
}

data class Reply(val token: String, val ok: Boolean, val host: HostInfo? = null, val lan: List<String> = emptyList()) {
    fun json(): String = JSONObject().put("token", token).put("ok", ok)
        .put("host", host?.json() ?: JSONObject.NULL).put("lan", JSONArray(lan)).toString()

    companion object {
        fun parse(s: String): Reply? = runCatching {
            val o = JSONObject(s)
            Reply(
                o.getString("token"), o.getBoolean("ok"),
                if (o.isNull("host")) null else HostInfo.of(o.optJSONObject("host")),
                o.optJSONArray("lan")?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList(),
            )
        }.getOrNull()
    }
}

/** Appareil vu à proximité (Bluetooth et/ou même réseau). */
data class Device(
    val id: String,
    val name: String,
    val kind: Int,
    val bleAddress: String? = null,
    val lan: String? = null, // "ip:port"
    val rssi: Int = -100,
    val seen: Long = System.currentTimeMillis(),
) {
    val isPhone get() = kind == KIND_PHONE
}

fun randomHex(bytes: Int): String {
    val b = ByteArray(bytes).also { SecureRandom().nextBytes(it) }
    return b.joinToString("") { "%02x".format(it) }
}

/** Identité stable de ce téléphone. */
object Identity {
    @Volatile private var cached: String? = null

    fun id(ctx: Context): String = cached ?: run {
        val p = ctx.getSharedPreferences("glassdrop", Context.MODE_PRIVATE)
        val id = p.getString("id", null) ?: randomHex(4).also { p.edit().putString("id", it).apply() }
        cached = id
        id
    }

    fun idBytes(ctx: Context): ByteArray = id(ctx).chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    /** Données d'annonce : "GD", version, type, id (4 octets), nom (14 octets max). */
    fun payload(ctx: Context): ByteArray {
        var name = Hub.deviceName(ctx)
        while (name.toByteArray().size > 14) name = name.dropLast(1)
        return byteArrayOf(0x47, 0x44, 2, KIND_PHONE.toByte()) + idBytes(ctx) + name.toByteArray()
    }

    fun parse(d: ByteArray?): Triple<Int, String, String>? {
        if (d == null || d.size < 8 || d[0] != 0x47.toByte() || d[1] != 0x44.toByte() || d[2] < 2) return null
        val id = d.copyOfRange(4, 8).joinToString("") { "%02x".format(it) }
        return Triple(d[3].toInt(), id, String(d, 8, d.size - 8))
    }
}
