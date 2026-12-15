package io.zakiai.zakilink

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * The bridge to lib/core/host/host_platform.dart (the phone as a HOST). Nothing happens here without the app asking, and the app asks only
 * after the person switched «share this phone» on and answered Android's own question. No pictures leave this class except as events to Dart.
 */
class HostBridge(private val activity: Activity) : EventChannel.StreamHandler {
    private var sink: EventChannel.EventSink? = null
    private var pending: MethodChannel.Result? = null
    private val main = Handler(Looper.getMainLooper())
    private var giveUp: Runnable? = null

    init {
        HostCapture.onFrame = { b -> sink?.success(mapOf("e" to "frame", "b" to b)) }
        HostCapture.onStopped = {
            sink?.success(mapOf("e" to "stopped"))
            answer(false)
        }
        HostCapture.onStarted = { answer(true) }
    }

    /** answers the waiting «start recording?» question once, and cancels the give-up timer */
    private fun answer(v: Boolean) {
        giveUp?.let { main.removeCallbacks(it) }
        giveUp = null
        pending?.let { pending = null; it.success(v) }
    }

    override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
        sink = events
    }

    override fun onCancel(arguments: Any?) {
        sink = null
    }

    fun handle(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "status" -> {
                val (w, h) = HostCapture.realSize(activity)
                result.success(
                    mapOf("accessibility" to (ZakiAccessibilityService.instance != null), "capture" to HostCapture.active, "w" to w, "h" to h)
                )
            }
            "openAccessibility" -> {
                activity.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                result.success(true)
            }
            "requestCapture" -> {
                if (HostCapture.active) return result.success(true)
                if (pending != null) return result.success(false)
                pending = result
                val mpm = activity.getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
                @Suppress("DEPRECATION")
                activity.startActivityForResult(mpm.createScreenCaptureIntent(), REQUEST_CODE)
            }
            "stopCapture" -> {
                HostCapture.stop(silent = true)
                activity.stopService(Intent(activity, HostService::class.java))
                result.success(true)
            }
            "frames" -> {
                val f = (call.argument<Int>("fps") ?: 15)
                val q = (call.argument<Int>("quality") ?: 55)
                val s = (call.argument<Double>("scale") ?: 0.75).toFloat()
                HostCapture.configure(f, q, s, call.argument<Boolean>("on") ?: false)
                result.success(true)
            }
            "requestFrame" -> {
                HostCapture.requestFrame()
                result.success(true)
            }
            "ask" -> {
                // the notification says there is a question waiting (the app may be away)
                val st = call.argument<String>("state") ?: "ready"
                if (HostCapture.active) {
                    activity.startService(Intent(activity, HostService::class.java).setAction(HostService.ACTION_TEXT).putExtra("state", st))
                }
                result.success(true)
            }
            "input" -> {
                @Suppress("UNCHECKED_CAST")
                val cmds = call.argument<List<Map<String, Any?>>>("cmds") ?: emptyList()
                // touches only while the screen is shared (a session is live): the app's own gate is repeated here
                val ok = HostCapture.active && ZakiAccessibilityService.instance != null
                if (ok) ZakiAccessibilityService.instance?.run(cmds)
                result.success(ok)
            }
            else -> result.notImplemented()
        }
    }

    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != REQUEST_CODE) return false
        if (resultCode != Activity.RESULT_OK || data == null) {
            answer(false)
            return true
        }
        // started now, while the app is in front: Android allows a screen-capture service to begin only from here
        ContextCompat.startForegroundService(
            activity,
            Intent(activity, HostService::class.java).setAction(HostService.ACTION_START).putExtra("code", resultCode).putExtra("data", data)
        )
        // if the service never reports back, the question is not left hanging
        val r = Runnable { giveUp = null; answer(HostCapture.active) }
        giveUp = r
        main.postDelayed(r, 8000)
        return true
    }

    /** the app screen is closed: the sharing ends with it (a phone must not stay open with nobody looking at the app) */
    fun shutdown() {
        HostCapture.onFrame = null
        HostCapture.onStopped = null
        HostCapture.onStarted = null
        HostCapture.stop(silent = true)
        activity.stopService(Intent(activity, HostService::class.java))
    }

    companion object {
        private const val REQUEST_CODE = 4108
    }
}
