package io.zakiai.zakilink

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat

/**
 * The foreground service that keeps the screen sharing alive while the app is not in front. It is also what makes the sharing VISIBLE: as
 * long as the phone can be looked at there is a notification with a stop button, and Android shows its own recording indicator.
 * It is started only after the phone's owner answered the system's «start recording» question.
 */
class HostService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val i = intent ?: return START_NOT_STICKY
        when (i.action) {
            ACTION_STOP -> {
                HostCapture.stop()
                stopForegroundCompat()
                stopSelf()
            }
            ACTION_TEXT -> {
                state = i.getStringExtra("state") ?: "ready"
                getSystemService(NotificationManager::class.java).notify(ID, build())
            }
            ACTION_START -> {
                state = "ready"
                try {
                    startForegroundCompat()
                    val code = i.getIntExtra("code", 0)
                    val data: Intent? = if (Build.VERSION.SDK_INT >= 33) {
                        i.getParcelableExtra("data", Intent::class.java)
                    } else {
                        @Suppress("DEPRECATION")
                        i.getParcelableExtra("data")
                    }
                    val mpm = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
                    val p = mpm.getMediaProjection(code, data ?: throw IllegalStateException("no data")) ?: throw IllegalStateException("no projection")
                    HostCapture.attach(this, p)
                } catch (_: Exception) {
                    // Android refused the foreground service or the projection: the app is told, nothing stays half-open
                    HostCapture.onStopped?.invoke()
                    stopForegroundCompat()
                    stopSelf()
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        HostCapture.stop(silent = true)
        super.onDestroy()
    }

    private fun startForegroundCompat() {
        val n = build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } else {
            startForeground(ID, n)
        }
    }

    @Suppress("DEPRECATION")
    private fun stopForegroundCompat() {
        stopForeground(true)
    }

    private fun build(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.host_channel), NotificationManager.IMPORTANCE_LOW))
        }
        val open = packageManager.getLaunchIntentForPackage(packageName)?.apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        }
        val tap = open?.let { PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE) }
        val stop = PendingIntent.getService(
            this, 1, Intent(this, HostService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val text = when (state) {
            "ask" -> R.string.host_notif_ask
            "live" -> R.string.host_notif_live
            else -> R.string.host_notif_text
        }
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.mipmap.ic_launcher_monochrome)
            .setContentTitle(getString(R.string.host_notif_title))
            .setContentText(getString(text))
            .setOngoing(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setContentIntent(tap)
            .addAction(0, getString(R.string.host_notif_stop), stop)
            .build()
    }

    companion object {
        const val ACTION_START = "io.zakiai.zakilink.host.START"
        const val ACTION_STOP = "io.zakiai.zakilink.host.STOP"
        const val ACTION_TEXT = "io.zakiai.zakilink.host.TEXT"
        private const val CHANNEL = "host"
        private const val ID = 42
        @Volatile private var state = "ready"
    }
}
