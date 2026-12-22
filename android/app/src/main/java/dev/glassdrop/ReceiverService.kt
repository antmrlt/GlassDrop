package dev.glassdrop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/** Service au premier plan : garde le serveur actif même écran éteint. */
class ReceiverService : Service() {
    private var started = false
    private var multicast: WifiManager.MulticastLock? = null
    private val main = Handler(Looper.getMainLooper())
    private var scope: CoroutineScope? = null
    private var overlay: Overlay? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (started) return START_STICKY
        started = true
        createChannels()
        startForeground(NOTIF_ID, ongoing(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)

        // Sans ce verrou, beaucoup de téléphones ignorent les diffusions Wi-Fi.
        multicast = (applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
            .createMulticastLock("glassdrop").apply { setReferenceCounted(false); acquire() }

        Engine.onReceived = { file ->
            notifyReceived(file)
            main.post { Hub.refreshHistory(applicationContext) }
        }
        Hub.island.value = Island.Ready
        Engine.start(applicationContext)

        // Popup par-dessus les autres apps pour les réceptions.
        val o = Overlay(applicationContext).also { overlay = it }
        scope = CoroutineScope(SupervisorJob() + Dispatchers.Main).apply {
            launch { combine(Hub.island, Hub.foreground) { i, f -> i to f }.collect { (i, f) -> o.update(i, f) } }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope?.cancel()
        overlay?.update(Island.Stopped, true)
        Engine.stop()
        multicast?.release()
        started = false
        Hub.island.value = Island.Stopped
        super.onDestroy()
    }

    private fun createChannels() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CH_SERVICE, "Réception active", NotificationManager.IMPORTANCE_MIN))
        nm.createNotificationChannel(NotificationChannel(CH_FILES, "Fichiers reçus", NotificationManager.IMPORTANCE_DEFAULT))
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
    )

    private fun ongoing(): Notification = Notification.Builder(this, CH_SERVICE)
        .setSmallIcon(android.R.drawable.stat_sys_download_done)
        .setContentTitle("GlassDrop est prêt")
        .setContentText("Visible des appareils à proximité")
        .setContentIntent(openApp())
        .setOngoing(true)
        .build()

    private fun notifyReceived(file: ReceivedFile) {
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(file.uri, file.mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        val pi = PendingIntent.getActivity(this, file.name.hashCode(), view, PendingIntent.FLAG_IMMUTABLE)
        val n = Notification.Builder(this, CH_FILES)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("Fichier reçu")
            .setContentText(file.name)
            .setContentIntent(pi)
            .setAutoCancel(true)
            .build()
        runCatching { getSystemService(NotificationManager::class.java).notify(file.name.hashCode(), n) }
    }

    companion object {
        const val ACTION_STOP = "dev.glassdrop.STOP"
        private const val NOTIF_ID = 1
        private const val CH_SERVICE = "service"
        private const val CH_FILES = "files"

        fun start(ctx: Context) = ctx.startForegroundService(Intent(ctx, ReceiverService::class.java))
        fun stop(ctx: Context) = ctx.startService(Intent(ctx, ReceiverService::class.java).setAction(ACTION_STOP))
    }
}
