package dev.glassdrop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Notification "X veut vous envoyer…" avec Accepter / Refuser, même écran éteint. */
object Notifier {
    private const val CH_ASK = "ask"
    private const val ID_ASK = 7

    fun ask(ctx: Context, from: String, summary: String) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CH_ASK, "Demandes d'envoi", NotificationManager.IMPORTANCE_HIGH))
        fun action(accept: Boolean) = PendingIntent.getBroadcast(
            ctx, if (accept) 1 else 2,
            Intent(ctx, DecisionReceiver::class.java).putExtra("accept", accept),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val open = PendingIntent.getActivity(ctx, 0, Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE)
        val n = Notification.Builder(ctx, CH_ASK)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("$from veut vous envoyer")
            .setContentText(summary)
            .setContentIntent(open)
            .setCategory(Notification.CATEGORY_CALL)
            .setTimeoutAfter(60_000)
            .addAction(Notification.Action.Builder(null, "Refuser", action(false)).build())
            .addAction(Notification.Action.Builder(null, "Accepter", action(true)).build())
            .build()
        runCatching { nm.notify(ID_ASK, n) }
    }

    fun clearAsk(ctx: Context) = runCatching { ctx.getSystemService(NotificationManager::class.java).cancel(ID_ASK) }
}

class DecisionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Engine.decide(intent.getBooleanExtra("accept", false))
        Notifier.clearAsk(context)
    }
}
