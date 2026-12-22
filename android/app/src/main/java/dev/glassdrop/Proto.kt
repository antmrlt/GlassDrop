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
    /** Réseau temporaire plausible (SSID court, mot de passe WPA2, port GlassDrop, adresse locale). */
    fun valid(): Boolean =
        ssid.isNotEmpty() && ssid.toByteArray().size <= 32 && ssid.none { it.isISOControl() } &&
            pass.length in 8..63 && pass.all { it.code in 0x20..0x7e } &&
            port == PORT && (ip.isEmpty() || isLocalPeer(ip))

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

const val MAX_FILES = 1000

/** Rejette les demandes malformées ou abusives. */
fun Request.valid(): Boolean =
    token.length in 16..64 && token.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' } &&
        files.size <= MAX_FILES && (files.isNotEmpty() || text != null) &&
        files.all { it.first.length <= 1024 && it.second >= 0 } &&
        name.length <= 64 && (text?.length ?: 0) <= 4096 && lan.size <= 8 &&
        (host?.valid() ?: true)

/** Adresse d'un pair acceptable : réseau privé ou lien local, jamais Internet ni la boucle locale. */
fun isLocalPeer(ip: String): Boolean {
    val p = ip.removePrefix("::ffff:").split('.')
    if (p.size != 4) return ip.lowercase().startsWith("fe80:")
    val b = p.map { it.toIntOrNull() ?: return false }
    if (b.any { it !in 0..255 }) return false
    return b[0] == 10 || (b[0] == 172 && b[1] in 16..31) || (b[0] == 192 && b[1] == 168) || (b[0] == 169 && b[1] == 254)
}

/** Nom affiché venant d'un autre appareil : sans caractères de contrôle, 40 caractères. */
fun cleanName(n: String): String = n.filter { !it.isISOControl() && it != '\u202E' }.take(40).ifBlank { "Appareil" }

/** Nom de fichier sûr : pas de dossier, pas de nom caché, longueur bornée. */
fun safeFileName(n: String): String =
    n.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}\u202E]"), "_").take(200).trim().trimStart('.').trimEnd('.', ' ').ifBlank { "fichier" }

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
