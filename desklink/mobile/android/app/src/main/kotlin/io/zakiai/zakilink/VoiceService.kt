package io.zakiai.zakilink

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat

/**
 * The foreground service of a voice call: it keeps the microphone alive while the app is behind other apps or the screen is off, and it
 * makes that VISIBLE (an ongoing notification; Android also shows its own microphone indicator). It exists only while the call lasts:
 * [AudioBridge] starts it when the microphone opens (after the person said yes and Android's microphone question was answered) and stops
 * it when the microphone closes. The notification only opens the app; the call is ended from inside the app.
 */
class VoiceService : Service() {
    private var lock: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            val n = build()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            } else {
                startForeground(ID, n)
            }
            // a power-saving mode must not put the CPU to sleep in the middle of a call
            if (lock == null) {
                lock = getSystemService(PowerManager::class.java)
                    .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "zakilink:voice")
                    .also { it.setReferenceCounted(false) }
            }
            lock?.acquire(MAX_CALL_MS)
        } catch (_: Exception) {
            // Android refused (the app was not in front): the app is told, and the call ends instead of running with no notice
            onRefused?.invoke()
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        release()
        super.onDestroy()
    }

    private fun release() {
        try {
            if (lock?.isHeld == true) lock?.release()
        } catch (_: Exception) {
        }
        lock = null
    }

    private fun build(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.voice_channel), NotificationManager.IMPORTANCE_LOW))
        }
        val open = packageManager.getLaunchIntentForPackage(packageName)?.apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        }
        val tap = open?.let { PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE) }
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.mipmap.ic_launcher_monochrome)
            .setContentTitle(getString(R.string.voice_notif_title))
            .setContentText(getString(R.string.voice_notif_text))
            .setOngoing(true)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setContentIntent(tap)
            .build()
    }

    companion object {
        const val ACTION_START = "io.zakiai.zakilink.voice.START"
        private const val CHANNEL = "voice"
        private const val ID = 43
        private const val MAX_CALL_MS = 4L * 60 * 60 * 1000 // the wake lock (only the CPU, not the call) is bounded; the call itself ends when the person ends it

        /** called (on the main thread) when Android refuses to keep the service in front: the microphone must not go on unseen */
        @Volatile var onRefused: (() -> Unit)? = null

        /** false = Android did not even accept the start */
        fun start(c: Context): Boolean = try {
            ContextCompat.startForegroundService(c, Intent(c, VoiceService::class.java).setAction(ACTION_START))
            true
        } catch (_: Exception) {
            false
        }

        fun stop(c: Context) {
            // stopping a service is allowed from anywhere (also while the app is behind others); its notification goes with it
            try {
                c.stopService(Intent(c, VoiceService::class.java))
            } catch (_: Exception) {
            }
        }
    }
}
