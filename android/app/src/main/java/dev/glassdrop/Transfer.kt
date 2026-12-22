package dev.glassdrop

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import java.net.Inet4Address
import java.net.NetworkInterface

data class ReceivedFile(val uri: Uri, val name: String, val size: Long, val addedAt: Long, val mime: String?)

sealed interface Island {
    data object Stopped : Island
    data object Ready : Island
    data class Asking(val from: String, val phone: Boolean, val summary: String) : Island
    data class Waiting(val to: String) : Island
    data class Receiving(val name: String, val received: Long, val size: Long, val from: String, val index: Int = 0, val total: Int = 1) : Island
    data class Sending(val name: String, val sent: Long, val size: Long, val to: String, val index: Int = 0, val total: Int = 1) : Island
    /** incoming : fichier reçu (sinon envoi) ; uri : dernier fichier reçu, pour "Ouvrir". */
    data class Done(val name: String, val ok: Boolean, val message: String, val incoming: Boolean = false, val uri: Uri? = null) : Island
}

/** État partagé entre le service (réception) et l'écran. */
object Hub {
    val island = MutableStateFlow<Island>(Island.Stopped)
    val history = MutableStateFlow<List<ReceivedFile>>(emptyList())
    /** Incrémenté à chaque début de réception : déclenche l'onde à l'écran. */
    val pulse = MutableStateFlow(0)
    /** Appareil auquel on est en train d'envoyer (pour l'anneau de progression). */
    val sendTarget = MutableStateFlow<String?>(null)
    /** L'écran principal est visible : pas besoin de popup par-dessus. */
    val foreground = MutableStateFlow(false)

    fun deviceName(ctx: Context): String =
        Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL

    fun localIp(): String? = runCatching {
        NetworkInterface.getNetworkInterfaces().toList()
            .filter { it.isUp && !it.isLoopback }
            .flatMap { it.inetAddresses.toList() }
            .filterIsInstance<Inet4Address>()
            .firstOrNull { it.isSiteLocalAddress }?.hostAddress
    }.getOrNull()

    fun refreshHistory(ctx: Context) {
        val out = mutableListOf<ReceivedFile>()
        val proj = arrayOf(
            MediaStore.Downloads._ID, MediaStore.Downloads.DISPLAY_NAME, MediaStore.Downloads.SIZE,
            MediaStore.Downloads.DATE_ADDED, MediaStore.Downloads.MIME_TYPE,
        )
        runCatching {
            ctx.contentResolver.query(
                MediaStore.Downloads.EXTERNAL_CONTENT_URI, proj,
                "${MediaStore.Downloads.RELATIVE_PATH} LIKE ? AND ${MediaStore.Downloads.IS_PENDING} = 0",
                arrayOf("${Environment.DIRECTORY_DOWNLOADS}/GlassDrop%"),
                "${MediaStore.Downloads.DATE_ADDED} DESC",
            )?.use { c ->
                while (c.moveToNext()) {
                    val id = c.getLong(0)
                    out += ReceivedFile(
                        Uri.withAppendedPath(MediaStore.Downloads.EXTERNAL_CONTENT_URI, id.toString()),
                        c.getString(1) ?: "fichier", c.getLong(2), c.getLong(3) * 1000, c.getString(4),
                    )
                }
            }
        }
        history.value = out
    }
}
