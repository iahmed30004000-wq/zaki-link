package io.zakiai.zakilink

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat

/**
 * The app was just replaced by a newer version (Android's installer finished): a notification says so and opens the app with one tap.
 * (Android does not let an app open its own window from the background, so this is the way «it comes back by itself» can honestly be
 * done.) Nothing is shown when the person never allowed notifications.
 */
class UpdatedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        try {
            val nm = context.getSystemService(NotificationManager::class.java)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && nm.getNotificationChannel(CHANNEL) == null) {
                nm.createNotificationChannel(NotificationChannel(CHANNEL, context.getString(R.string.updated_channel), NotificationManager.IMPORTANCE_DEFAULT))
            }
            val open = context.packageManager.getLaunchIntentForPackage(context.packageName)?.apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
            } ?: return
            val tap = PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
            nm.notify(
                ID,
                NotificationCompat.Builder(context, CHANNEL)
                    .setSmallIcon(R.mipmap.ic_launcher_monochrome)
                    .setContentTitle(context.getString(R.string.updated_title))
                    .setContentText(context.getString(R.string.updated_text))
                    .setAutoCancel(true)
                    .setContentIntent(tap)
                    .build()
            )
        } catch (_: Exception) {
            // no notification: the app opens from the launcher as always
        }
    }

    companion object {
        private const val CHANNEL = "updated"
        private const val ID = 44
    }
}
