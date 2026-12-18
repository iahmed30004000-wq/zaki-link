package io.zakiai.zakilink

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Path
import android.os.Build
import android.os.Bundle
import android.os.PersistableBundle
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/**
 * Touches and typing for the phone as a HOST (lib/core/host/host_input.dart decides what a mouse or a key means; this only does it).
 * It does nothing by itself: the app calls [run] only for a viewer the phone's owner allowed WITH control. It reads only the field that has
 * the keyboard focus (to type into it), never the rest of the screen. A password field is never typed into from outside (best effort: a field
 * that does not say it is a password can still be tapped on the on-screen keyboard, which is why «control» is asked about on its own).
 */
class ZakiAccessibilityService : AccessibilityService() {
    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
    }

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        pointerOverlay?.remove()
        instance = null
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        pointerOverlay?.remove()
        instance = null
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    private var pointerOverlay: PointerOverlay? = null

    /** The coloured dots of the people looking at this phone (see PointerOverlay); an empty list removes them. */
    fun pointers(list: List<Map<String, Any?>>) {
        val o = pointerOverlay ?: PointerOverlay(this).also { pointerOverlay = it }
        o.show(list)
    }

    /** One batch of commands from the app (maps built by HostInput). Unknown or malformed ones are skipped. */
    fun run(cmds: List<Map<String, Any?>>) {
        for (c in cmds) {
            try {
                one(c)
            } catch (_: Exception) {
            }
        }
    }

    private fun num(v: Any?): Float = (v as? Number)?.toFloat() ?: 0f

    private fun one(c: Map<String, Any?>) {
        val (rw, rh) = HostCapture.realSize(this)
        val w = maxOf(1, rw - 1) // a fraction of 1.0 is the last pixel, not one past it
        val h = maxOf(1, rh - 1)
        when (c["op"]) {
            "tap" -> stroke(listOf(floatArrayOf(num(c["x"]) * w, num(c["y"]) * h)), 60)
            "long" -> stroke(listOf(floatArrayOf(num(c["x"]) * w, num(c["y"]) * h)), 650)
            "swipe" -> {
                val raw = c["pts"] as? List<*> ?: return
                val pts = raw.mapNotNull { p ->
                    val l = p as? List<*> ?: return@mapNotNull null
                    if (l.size < 2) null else floatArrayOf(num(l[0]) * w, num(l[1]) * h)
                }
                val ms = (c["ms"] as? Number)?.toLong() ?: 300L
                if (pts.size >= 2) stroke(pts, ms.coerceIn(100L, 4000L))
            }
            "global" -> when (c["a"]) {
                "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
                "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            }
            "text" -> (c["s"] as? String)?.let { insert(it.take(200)) }
            "key" -> key(c["k"] as? String ?: "")
            "paste" -> focused()?.takeIf { !it.isPassword && it.isEditable }?.performAction(AccessibilityNodeInfo.ACTION_PASTE)
            "clip" -> (c["s"] as? String)?.let { setClip(it) }
            "clipClear" -> clearClip()
        }
    }

    private fun stroke(pts: List<FloatArray>, ms: Long) {
        val path = Path()
        path.moveTo(pts[0][0], pts[0][1])
        for (i in 1 until pts.size) path.lineTo(pts[i][0], pts[i][1])
        val g = GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, ms)).build()
        dispatchGesture(g, null, null)
    }

    private fun focused(): AccessibilityNodeInfo? = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)

    private fun textOf(n: AccessibilityNodeInfo): String = if (n.isShowingHintText) "" else (n.text?.toString() ?: "")

    private fun setText(n: AccessibilityNodeInfo, text: String, caret: Int) {
        val b = Bundle()
        b.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        n.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, b)
        val s = Bundle()
        s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, caret)
        s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, caret)
        n.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, s)
    }

    private fun selection(n: AccessibilityNodeInfo, len: Int): Pair<Int, Int> {
        var a = n.textSelectionStart
        var b = n.textSelectionEnd
        if (a < 0 || b < 0) {
            a = len
            b = len
        }
        a = a.coerceIn(0, len)
        b = b.coerceIn(0, len)
        return Pair(minOf(a, b), maxOf(a, b))
    }

    private fun insert(s: String) {
        val n = focused() ?: return
        if (n.isPassword || !n.isEditable) return
        val cur = textOf(n)
        val (a, b) = selection(n, cur.length)
        setText(n, cur.substring(0, a) + s + cur.substring(b), a + s.length)
    }

    private fun key(k: String) {
        val n = focused() ?: return
        if (n.isPassword || !n.isEditable) return
        val cur = textOf(n)
        val (a, b) = selection(n, cur.length)
        when (k) {
            "backspace" -> if (a != b) setText(n, cur.substring(0, a) + cur.substring(b), a)
            else if (a > 0) setText(n, cur.substring(0, a - 1) + cur.substring(a), a - 1)
            "delete" -> if (a != b) setText(n, cur.substring(0, a) + cur.substring(b), a)
            else if (a < cur.length) setText(n, cur.substring(0, a) + cur.substring(a + 1), a)
            "left", "right" -> {
                val to = (if (k == "left") a - 1 else b + 1).coerceIn(0, cur.length)
                val s = Bundle()
                s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, to)
                s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, to)
                n.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, s)
            }
            "enter" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !n.isMultiLine) {
                n.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
            } else {
                insert("\n")
            }
            "next" -> n.focusSearch(android.view.View.FOCUS_FORWARD)?.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
            "select_all" -> {
                val s = Bundle()
                s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, 0)
                s.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cur.length)
                n.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, s)
            }
            "copy" -> n.performAction(AccessibilityNodeInfo.ACTION_COPY)
            "cut" -> n.performAction(AccessibilityNodeInfo.ACTION_CUT)
        }
    }

    private fun clearClip() {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) cm.clearPrimaryClip() else cm.setPrimaryClip(ClipData.newPlainText("", ""))
    }

    private fun setClip(s: String) {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = ClipData.newPlainText("zaki", s.take(20000))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        }
        cm.setPrimaryClip(clip)
    }

    companion object {
        @Volatile
        var instance: ZakiAccessibilityService? = null
    }
}
