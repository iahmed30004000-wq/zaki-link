package io.zakiai.zakilink

import android.accessibilityservice.AccessibilityService
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.RectF
import android.os.Build
import android.view.View
import android.view.WindowManager

/**
 * The coloured dots of the people who are looking at THIS phone («more than one person» + «dots on this phone» switched on in Settings):
 * one dot where each person's pointer is, in their colour, with their name. It is drawn by the accessibility service as an accessibility
 * overlay window, which needs no permission of its own, never takes a touch (a touch goes straight through to the app below) and never takes
 * the keyboard. It exists only while there is at least one dot to draw; an empty list removes the window.
 * Note: it is part of what the screen capture sees, so the people looking at the phone see the dots in the picture too.
 */
class PointerOverlay(private val service: AccessibilityService) {
    class Dot(val x: Float, val y: Float, val color: Int, val name: String)

    private var view: DotsView? = null

    /** [list]: maps {x, y: fractions 0..1 of the screen, color: '#rrggbb', name}. Anything malformed is skipped; at most 8 dots. */
    fun show(list: List<Map<String, Any?>>) {
        val dots = list.mapNotNull { m ->
            val x = (m["x"] as? Number)?.toFloat() ?: return@mapNotNull null
            val y = (m["y"] as? Number)?.toFloat() ?: return@mapNotNull null
            val color = try {
                Color.parseColor(m["color"] as? String ?: "#888888")
            } catch (_: Exception) {
                Color.GRAY
            }
            val name = (m["name"] as? String ?: "").replace(Regex("[\\u0000-\\u001f\\u007f\\u200e\\u200f\\u202a-\\u202e\\u2066-\\u2069]"), " ").trim().take(24)
            Dot(x.coerceIn(0f, 1f), y.coerceIn(0f, 1f), color, name)
        }.take(8)
        if (dots.isEmpty()) {
            remove()
            return
        }
        try {
            val v = view ?: DotsView(service).also { attach(it) }
            v.set(dots)
        } catch (_: Exception) {
            remove() // a window the system refused is simply not drawn; nothing else depends on it
        }
    }

    fun remove() {
        val v = view ?: return
        view = null
        try {
            (service.getSystemService(Context.WINDOW_SERVICE) as WindowManager).removeView(v)
        } catch (_: Exception) {
        }
    }

    private fun attach(v: DotsView) {
        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        (service.getSystemService(Context.WINDOW_SERVICE) as WindowManager).addView(v, lp)
        view = v
    }

    private class DotsView(context: Context) : View(context) {
        private var dots: List<Dot> = emptyList()
        private val d = context.resources.displayMetrics.density
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
        private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = Color.WHITE
            strokeWidth = 2f * d
        }
        private val chip = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.argb(190, 20, 24, 28) }
        private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            textSize = 12f * d
        }

        init {
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO // not something a screen reader should stop on
        }

        fun set(list: List<Dot>) {
            dots = list
            invalidate()
        }

        override fun onDraw(c: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            val r = 9f * d
            for (dot in dots) {
                val cx = dot.x * w
                val cy = dot.y * h
                fill.color = Color.argb(225, Color.red(dot.color), Color.green(dot.color), Color.blue(dot.color))
                c.drawCircle(cx, cy, r, fill)
                c.drawCircle(cx, cy, r, ring)
                if (dot.name.isEmpty()) continue
                val tw = text.measureText(dot.name)
                val padX = 6f * d
                val boxW = tw + 2 * padX
                val boxH = 20f * d
                // the label sits to the right and below the dot, and is pushed back inside the screen near an edge
                val left = (cx + r).coerceIn(0f, maxOf(0f, w - boxW))
                val top = (cy + r).coerceIn(0f, maxOf(0f, h - boxH))
                chip.color = Color.argb(200, Color.red(dot.color) / 2, Color.green(dot.color) / 2, Color.blue(dot.color) / 2)
                c.drawRoundRect(RectF(left, top, left + boxW, top + boxH), 6f * d, 6f * d, chip)
                c.drawText(dot.name, left + padX, top + boxH * 0.7f, text)
            }
        }
    }
}
