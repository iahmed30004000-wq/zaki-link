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
    private var work: Bitmap? = null // ONE bitmap reused for every picture (sized to the reader's row stride)
    private var lastJpeg: ByteArray? = null
    private var curW = 0
    private var curH = 0
    private var curDpi = 0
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

    /** for the device-sound capture (it needs the same permission the screen capture was given) */
    fun projectionOrNull(): MediaProjection? = projection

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
        val t = HandlerThread("zl-capture", android.os.Process.THREAD_PRIORITY_BACKGROUND).also { it.start() }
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
        val dpi = dpi(c)
        try {
            if (!streaming) {
                d.surface = null // first take the surface away, then close what it pointed at
                reader?.close()
                reader = null
                work?.recycle()
                work = null
                lastJpeg = null
                curW = 0
                return
            }
            // only a change of size rebuilds the reader and the display; fps and quality are read per picture
            if (reader != null && tw == curW && th == curH && dpi == curDpi) return
            val old = reader
            val r = ImageReader.newInstance(tw, th, PixelFormat.RGBA_8888, 2)
            r.setOnImageAvailableListener({ poll() }, handler)
            d.resize(tw, th, dpi)
            d.surface = r.surface
            reader = r
            old?.close()
            work?.recycle()
            work = null
            lastJpeg = null
            curW = tw
            curH = th
            curDpi = dpi
        } catch (_: Exception) {
            // the display or reader went away under us (the person stopped it): the stop callback tells the app
        }
    }

    private fun poll() {
        val r = reader ?: return
        val now = SystemClock.elapsedRealtime()
        val gap = 1000L / fps + 1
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
            encode(img)
            lastAt = SystemClock.elapsedRealtime()
        } catch (_: Exception) {
            return
        } finally {
            img?.close()
        }
    }

    /** Image -> JPEG through ONE reused bitmap. The reader's rows can be longer than the picture, so the bitmap is as wide as a row
     *  and only the visible part is compressed (compress is given the whole bitmap, so a sub-rect copy is made only when padded). */
    private fun encode(img: Image) {
        val p = img.planes[0]
        val rowPixels = p.rowStride / p.pixelStride
        var bm = work
        if (bm == null || bm.width != rowPixels || bm.height != img.height) {
            bm?.recycle()
            bm = Bitmap.createBitmap(rowPixels, img.height, Bitmap.Config.ARGB_8888)
            work = bm
        }
        p.buffer.rewind()
        bm.copyPixelsFromBuffer(p.buffer)
        val out = ByteArrayOutputStream(64 * 1024)
        val ok = if (rowPixels == img.width) {
            bm.compress(Bitmap.CompressFormat.JPEG, quality, out)
        } else {
            val crop = Bitmap.createBitmap(bm, 0, 0, img.width, img.height)
            try {
                crop.compress(Bitmap.CompressFormat.JPEG, quality, out)
            } finally {
                crop.recycle()
            }
        }
        if (!ok) return
        val bytes = out.toByteArray()
        lastJpeg = bytes
        main.post { onFrame?.invoke(bytes) }
    }

    /** the same picture again (a viewer asked to refresh, or room opened for a picture that had to wait) */
    fun requestFrame() {
        handler?.post {
            val b = lastJpeg
            if (b != null) main.post { onFrame?.invoke(b) } else poll()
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
        work = null
        lastJpeg = null
        streaming = false
        thread?.quitSafely()
        thread = null
        handler = null
    }
}
