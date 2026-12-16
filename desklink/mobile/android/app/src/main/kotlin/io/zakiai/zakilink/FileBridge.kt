package io.zakiai.zakilink

import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.StatFs
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

/**
 * File transfer for the Flutter side (lib/core/platform_io.dart, ChannelFileIO), with no storage permission:
 *  - sending: the system picker (ACTION_OPEN_DOCUMENT) hands out only the files the person chose; they are read in pieces;
 *  - receiving: Download/<folder> through MediaStore on Android 10+, the app's own downloads folder on Android 8/9.
 * The Dart side already decided whether anything may move; a received file is only ever written here, never opened.
 */
class FileBridge(private val activity: Activity) {
    private class Source(val pfd: ParcelFileDescriptor, val input: FileInputStream, val name: String, val size: Long) {
        var pos = 0L
    }

    private class Sink(val out: OutputStream, val uri: Uri?, val file: File?)

    private val worker = Executors.newSingleThreadExecutor()
    private val sources = ConcurrentHashMap<Int, Source>()
    private val sinks = ConcurrentHashMap<Int, Sink>()
    private val ids = AtomicInteger(1)
    private var pickResult: MethodChannel.Result? = null

    /** files other apps shared to this one (Share -> Zaki Link): opened already, waiting for the app to take them (see [takeShared]) */
    private val shared = java.util.Collections.synchronizedList(ArrayList<Map<String, Any>>())
    private val maxShared = 20
    private val maxOpen = 40 // files open for sending at once, picked or shared

    /**
     * Android's «Share» to this app (ACTION_SEND / ACTION_SEND_MULTIPLE). Only `content://` addresses another app has granted us are
     * opened (a `file://` address could point at this app's own private files), never our own providers, at most [maxShared] at
     * once. Nothing is sent from here: the app decides whether a session can take them (and the other side must still accept).
     * Returns true when the intent was a share (handled or refused).
     */
    fun onShareIntent(intent: Intent?, done: () -> Unit): Boolean {
        if (intent == null) return false
        val action = intent.action
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return false
        // anything another app puts in the intent may be broken (a null address, an unknown class): a bad share is dropped, never a crash
        val safe: List<Uri> = try {
            val uris = ArrayList<Uri?>()
            @Suppress("DEPRECATION")
            if (action == Intent.ACTION_SEND) {
                uris.add(if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
            } else {
                val l = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java) else intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (l != null) uris.addAll(l)
            }
            // handled once: a rotation or a restart must not offer the same files again
            intent.action = null
            intent.removeExtra(Intent.EXTRA_STREAM)
            uris.filterNotNull().filter { shareable(it) }.take(maxShared)
        } catch (_: Exception) {
            intent.action = null
            emptyList()
        }
        if (safe.isEmpty()) return true
        worker.execute {
            for (u in safe) {
                // a hard limit on what is open at once (each is a file descriptor): a flood of shares cannot exhaust the app
                if (sources.size >= maxOpen || shared.size >= maxShared) break
                try {
                    val s = openSource(u)
                    val id = ids.getAndIncrement()
                    sources[id] = s
                    shared.add(mapOf("id" to id, "name" to s.name, "size" to s.size))
                } catch (_: Exception) {
                    // a file that cannot be opened is simply not offered
                }
            }
            activity.runOnUiThread(done)
        }
        return true
    }

    /** Only a content:// address another app granted: never file://, never an address of this app's own providers (also through «userId@authority»). */
    private fun shareable(u: Uri): Boolean {
        if (u.scheme != "content") return false
        val auth = u.authority ?: return false
        if (auth.contains('@')) return false
        @Suppress("DEPRECATION")
        val info = activity.packageManager.resolveContentProvider(auth, 0) ?: return true // not a provider we can see: the grant decides
        return info.packageName != activity.packageName
    }

    fun handle(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "pick" -> pick(result)
            "takeShared" -> {
                val out = synchronized(shared) { ArrayList(shared).also { shared.clear() } }
                result.success(out)
            }
            "free" -> run(result) {
                StatFs((activity.getExternalFilesDir(null) ?: activity.filesDir).path).availableBytes
            }
            "read" -> {
                val id = call.argument<Int>("id")
                val offset = call.argument<Number>("offset")?.toLong()
                val length = call.argument<Int>("length")
                if (id == null || offset == null || length == null) return result.error("failed", "bad arguments", null)
                run(result) { read(id, offset, length) }
            }
            "release" -> {
                val id = call.argument<Int>("id") ?: return result.success(null)
                run(result) {
                    sources.remove(id)?.let { s ->
                        try { s.input.close() } catch (_: IOException) {}
                        try { s.pfd.close() } catch (_: IOException) {}
                    }
                    null
                }
            }
            "open" -> {
                val name = call.argument<String>("name")
                val folder = call.argument<String>("folder")
                if (name == null || folder == null) return result.error("failed", "bad arguments", null)
                run(result) { openSink(cleanName(name), cleanName(folder)) }
            }
            "write" -> {
                val id = call.argument<Int>("id")
                val bytes = call.argument<ByteArray>("bytes")
                val sink = if (id == null) null else sinks[id]
                if (bytes == null || sink == null) return result.error("failed", "no such transfer", null)
                run(result) { sink.out.write(bytes); null }
            }
            "finish" -> {
                val id = call.argument<Int>("id")
                val sink = if (id == null) null else sinks.remove(id)
                if (sink == null) return result.error("failed", "no such transfer", null)
                run(result) { finishSink(sink) }
            }
            "abort" -> {
                val id = call.argument<Int>("id")
                val sink = if (id == null) null else sinks.remove(id)
                if (sink == null) return result.success(null)
                run(result) { abortSink(sink); null }
            }
            else -> result.notImplemented()
        }
    }

    /** Runs [block] off the main thread and answers on it; an IOException about space becomes the code `space`. */
    private fun run(result: MethodChannel.Result, block: () -> Any?) {
        worker.execute {
            try {
                val v = block()
                activity.runOnUiThread { result.success(v) }
            } catch (e: IOException) {
                val full = (e.message ?: "").let { it.contains("ENOSPC") || it.contains("No space") }
                activity.runOnUiThread { result.error(if (full) "space" else "failed", e.message, null) }
            } catch (e: Exception) {
                activity.runOnUiThread { result.error("failed", e.message, null) }
            }
        }
    }

    // ---------------------------------------------------------------- sending: pick and read
    private fun pick(result: MethodChannel.Result) {
        if (pickResult != null) return result.error("busy", "a picker is already open", null)
        pickResult = result
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        try {
            activity.startActivityForResult(intent, REQ_PICK)
        } catch (e: Exception) {
            pickResult = null
            result.error("failed", e.message, null)
        }
    }

    /** Returns true when the result was ours. */
    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != REQ_PICK) return false
        val result = pickResult ?: return true
        pickResult = null
        if (resultCode != Activity.RESULT_OK || data == null) {
            result.success(emptyList<Any>())
            return true
        }
        val uris = ArrayList<Uri>()
        data.clipData?.let { c -> for (i in 0 until c.itemCount) uris.add(c.getItemAt(i).uri) }
        if (uris.isEmpty()) data.data?.let { uris.add(it) }
        worker.execute {
            val out = ArrayList<Map<String, Any>>()
            for (u in uris) {
                try {
                    val s = openSource(u)
                    val id = ids.getAndIncrement()
                    sources[id] = s
                    out.add(mapOf("id" to id, "name" to s.name, "size" to s.size))
                } catch (_: Exception) {
                    // a file that cannot be opened is simply not offered
                }
            }
            activity.runOnUiThread { result.success(out) }
        }
        return true
    }

    private fun openSource(uri: Uri): Source {
        var name = "file"
        var size = -1L
        activity.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (ni >= 0 && !c.isNull(ni)) name = c.getString(ni).take(255)
                val si = c.getColumnIndex(OpenableColumns.SIZE)
                if (si >= 0 && !c.isNull(si)) size = c.getLong(si)
            }
        }
        val pfd = activity.contentResolver.openFileDescriptor(uri, "r") ?: throw IOException("cannot open")
        if (size < 0) size = pfd.statSize
        if (size < 0) {
            pfd.close()
            throw IOException("unknown size")
        }
        return Source(pfd, FileInputStream(pfd.fileDescriptor), name, size)
    }

    private fun read(id: Int, offset: Long, length: Int): ByteArray {
        val s = sources[id] ?: throw IOException("no such file")
        if (offset != s.pos) s.input.channel.position(offset)
        val buf = ByteArray(length)
        var n = 0
        while (n < length) {
            val r = s.input.read(buf, n, length - n)
            if (r < 0) break
            n += r
        }
        s.pos = offset + n
        return if (n == length) buf else buf.copyOf(n)
    }

    // ---------------------------------------------------------------- receiving: write into Download/<folder>
    /** No folders, no control characters, nothing Android refuses: the Dart side sanitised too, this is the second lock. */
    private fun cleanName(raw: String): String {
        var s = raw.substringAfterLast('/').substringAfterLast('\\')
        s = s.replace(Regex("[\\u0000-\\u001f\\u007f<>:\"|?*]"), "_").trim(' ', '.')
        return if (s.isEmpty()) "file" else s.take(120)
    }

    private fun mimeOf(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    private fun openSink(name: String, folder: String): Int {
        val sink: Sink
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.MIME_TYPE, mimeOf(name))
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/" + folder)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = activity.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: throw IOException("cannot create the file")
            val out = activity.contentResolver.openOutputStream(uri)
            if (out == null) {
                activity.contentResolver.delete(uri, null, null)
                throw IOException("cannot open the file")
            }
            sink = Sink(out, uri, null)
        } else {
            // Android 8 / 9: the shared Download folder needs a permission this app does not ask for, so files go to the app's
            // own downloads folder (Android/data/io.zakiai.zakilink/files/Download/<folder>).
            val dir = File(activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), folder)
            if (!dir.exists() && !dir.mkdirs()) throw IOException("cannot create the folder")
            val stem = name.substringBeforeLast('.', name)
            val ext = if (name.contains('.')) "." + name.substringAfterLast('.') else ""
            var f = File(dir, name)
            var n = 1
            while (f.exists() && n < 10000) f = File(dir, "$stem ($n)$ext").also { n++ }
            if (!f.createNewFile()) throw IOException("cannot create the file")
            sink = Sink(f.outputStream(), null, f)
        }
        val id = ids.getAndIncrement()
        sinks[id] = sink
        return id
    }

    private fun finishSink(sink: Sink): String {
        sink.out.flush()
        sink.out.close()
        if (sink.uri != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
            activity.contentResolver.update(sink.uri, values, null, null)
            activity.contentResolver.query(sink.uri, arrayOf(MediaStore.Downloads.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) return c.getString(0)
            }
            return "file"
        }
        return sink.file?.name ?: "file"
    }

    private fun abortSink(sink: Sink) {
        try { sink.out.close() } catch (_: IOException) {}
        if (sink.uri != null) activity.contentResolver.delete(sink.uri, null, null)
        sink.file?.delete()
    }

    companion object {
        private const val REQ_PICK = 4107
    }
}
