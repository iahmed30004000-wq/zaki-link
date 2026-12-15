package io.zakiai.zakilink

import android.content.Context
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.Image
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.util.DisplayMetrics
import java.io.ByteArrayOutputStream

/**
 * The phone's screen as JPEG pictures (the phone as a HOST). One MediaProjection (the system's own «start recording» question, answered by the
 * phone's owner) feeds ONE virtual display; Android 14 allows a display only once per permission, so «pause» takes the surface away instead of
 * ending the display. Nothing is captured while no viewer is inside ([stream] false): the display has no surface.
 * The pictures are handed to [onFrame] on the main thread; throttling by frame rate is here, the flow control (how many pictures are on
 * their way) is in Dart (lib/core/host/frame_flow.dart).
 */
object HostCapture {
    private val main = Handler(Looper.getMainLooper())
    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    private var reader: ImageReader? = null
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var ctx: Context? = null
    private var dl: DisplayManager.DisplayListener? = null
    private var lastBitmap: Bitmap? = null
    private var lastAt = 0L
    private var pollScheduled = false

    @Volatile private var fps = 15
    @Volatile private var quality = 55
    @Volatile private var scale = 0.75f
    @Volatile private var streaming = false
    private var w = 0
    private var h = 0

    /** pictures and events go here (main thread) */
    var onFrame: ((ByteArray) -> Unit)? = null
    var onStopped: (() -> Unit)? = null
    var onStarted: (() -> Unit)? = null

    val active: Boolean get() = projection != null

    fun realSize(c: Context): Pair<Int, Int> {
        val m = DisplayMetrics()
        val dm = c.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
        val d = dm.getDisplay(android.view.Display.DEFAULT_DISPLAY)
        @Suppress("DEPRECATION")
        d.getRealMetrics(m)
        return Pair(m.widthPixels, m.heightPixels)
    }

    private fun dpi(c: Context): Int = c.resources.displayMetrics.densityDpi

    /** Called by [HostService] once it is a foreground service: takes the projection and makes the (idle) display. */
    @Synchronized
    fun attach(c: Context, p: MediaProjection) {
        stop(silent = true)
        ctx = c.applicationContext
        projection = p
        val t = HandlerThread("zl-capture").also { it.start() }
        thread = t
        val hd = Handler(t.looper)
        handler = hd
        p.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                // the person ended it from the system (the status bar chip) or the app did
                main.post { teardown(); onStopped?.invoke() }
            }
        }, hd)
        val (rw, rh) = realSize(c)
        w = rw
        h = rh
        display = p.createVirtualDisplay(
            "zaki-host", even(rw * scale), even(rh * scale), dpi(c),
            android.hardware.display.DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, null, null, hd
        )
        val l = object : DisplayManager.DisplayListener {
            override fun onDisplayAdded(id: Int) {}
            override fun onDisplayRemoved(id: Int) {}
            override fun onDisplayChanged(id: Int) {
                if (id == android.view.Display.DEFAULT_DISPLAY) handler?.post { reconfigure() }
            }
        }
        dl = l
        (c.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager).registerDisplayListener(l, hd)
        main.post { onStarted?.invoke() }
    }

    private fun even(v: Float): Int = maxOf(2, (v.toInt() / 2) * 2)

    @Synchronized
    fun configure(f: Int, q: Int, s: Float, stream: Boolean) {
        fps = f.coerceIn(1, 60)
        quality = q.coerceIn(10, 95)
        scale = s.coerceIn(0.25f, 1f)
        streaming = stream
        handler?.post { reconfigure() }
    }

    private fun reconfigure() {
        val c = ctx ?: return
        val d = display ?: return
        val (rw, rh) = realSize(c)
        w = rw
        h = rh
        val tw = even(rw * scale)
        val th = even(rh * scale)
        try {
            if (!streaming) {
                d.surface = null
                reader?.close()
                reader = null
                lastBitmap = null
                return
            }
            reader?.close()
            val r = ImageReader.newInstance(tw, th, PixelFormat.RGBA_8888, 2)
            reader = r
            r.setOnImageAvailableListener({ poll() }, handler)
            d.resize(tw, th, dpi(c))
            d.surface = r.surface
        } catch (_: Exception) {
            // the display or reader went away under us (the person stopped it): the stop callback tells the app
        }
    }

    private fun poll() {
        val r = reader ?: return
        val now = SystemClock.elapsedRealtime()
        val gap = 1000L / fps
        if (now - lastAt < gap) {
            // too early: leave the picture in the reader (it keeps the latest only) and come back in time
            if (!pollScheduled) {
                pollScheduled = true
                handler?.postDelayed({ pollScheduled = false; poll() }, gap - (now - lastAt))
            }
            return
        }
        var img: Image? = null
        try {
            img = r.acquireLatestImage() ?: return
            lastBitmap = toBitmap(img)
            lastAt = SystemClock.elapsedRealtime()
        } catch (_: Exception) {
            return
        } finally {
            img?.close()
        }
        emit()
    }

    private fun toBitmap(img: Image): Bitmap {
        val p = img.planes[0]
        val rowPixels = p.rowStride / p.pixelStride
        val padded = Bitmap.createBitmap(rowPixels, img.height, Bitmap.Config.ARGB_8888)
        padded.copyPixelsFromBuffer(p.buffer)
        if (rowPixels == img.width) return padded
        val cropped = Bitmap.createBitmap(padded, 0, 0, img.width, img.height)
        padded.recycle()
        return cropped
    }

    private fun emit() {
        val b = lastBitmap ?: return
        val out = ByteArrayOutputStream(64 * 1024)
        if (!b.compress(Bitmap.CompressFormat.JPEG, quality, out)) return
        val bytes = out.toByteArray()
        main.post { onFrame?.invoke(bytes) }
    }

    /** the same picture again (a viewer asked to refresh, or room opened for a picture that had to wait) */
    fun requestFrame() {
        handler?.post {
            if (lastBitmap != null) emit() else poll()
        }
    }

    @Synchronized
    fun stop(silent: Boolean = false) {
        val had = projection != null
        val p = projection
        teardown()
        try {
            p?.stop()
        } catch (_: Exception) {
        }
        if (had && !silent) main.post { onStopped?.invoke() }
    }

    @Synchronized
    private fun teardown() {
        try {
            dl?.let { (ctx?.getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager)?.unregisterDisplayListener(it) }
        } catch (_: Exception) {
        }
        dl = null
        try {
            display?.release()
        } catch (_: Exception) {
        }
        display = null
        reader?.close()
        reader = null
        projection = null
        lastBitmap = null
        streaming = false
        thread?.quitSafely()
        thread = null
        handler = null
    }
}
