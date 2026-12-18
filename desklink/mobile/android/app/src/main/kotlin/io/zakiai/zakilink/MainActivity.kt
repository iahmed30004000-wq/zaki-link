package io.zakiai.zakilink

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.core.content.FileProvider
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity : FlutterActivity() {
    private companion object {
        const val MAX_SHOT_BYTES = 40 * 1024 * 1024
    }

    private val files = FileBridge(this)
    private val notify = NotifyBridge(this)
    private val host = HostBridge(this)
    private val audio = AudioBridge(this)
    private var filesChannel: MethodChannel? = null

    // «Share -> Zaki Link»: the files are opened here and the app is told to take them. Only for a fresh launch: an activity brought back by
    // Android (a restart, the recent-apps list) still carries the old share intent, which must not be offered again.
    override fun onCreate(savedInstanceState: android.os.Bundle?) {
        super.onCreate(savedInstanceState)
        val fromHistory = (intent?.flags ?: 0) and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        if (savedInstanceState == null && !fromHistory) files.onShareIntent(intent) { filesChannel?.invokeMethod("shared", null) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        files.onShareIntent(intent) { filesChannel?.invokeMethod("shared", null) }
    }

    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (host.onActivityResult(requestCode, resultCode, data)) return
        if (!files.onActivityResult(requestCode, resultCode, data)) super.onActivityResult(requestCode, resultCode, data)
    }

    override fun onDestroy() {
        host.shutdown()
        audio.shutdown()
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (audio.onRequestPermissionsResult(requestCode, grantResults)) return
        if (!notify.onRequestPermissionsResult(requestCode, grantResults)) super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        // Sending / receiving files (picker + saving into Download/ZakiLink), no storage permission.
        filesChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/files").also { it.setMethodCallHandler(files::handle) }
        // The chat notification while the app is away (lib/core/notify.dart): asks Android's permission only when the person switches it on.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/notify").setMethodCallHandler(notify::handle)
        // The phone as a host (lib/core/host/): looking at and touching THIS phone from another device, only after its owner allowed it.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/host").setMethodCallHandler(host::handle)
        EventChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/host_events").setStreamHandler(host)
        // Sound (lib/core/audio/): the voice call and the device sound, only after the person said yes.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/audio").setMethodCallHandler(audio::handle)
        EventChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/audio_events").setStreamHandler(audio)
        // The app's own update (lib/core/app_update.dart): the folder the downloaded APK is kept in, and the hand-over to Android's installer.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/update").setMethodCallHandler { call, result ->
            when (call.method) {
                "dir" -> result.success(updateDir().apply { mkdirs() }.path)
                "install" -> result.success(installApk(call.argument<String>("path")))
                else -> result.notImplemented()
            }
        }
        // A screenshot of the remote screen (a PNG made by the app): saved into the phone's pictures ("savePng"), or put on the clipboard as a
        // picture ("copyPng"), both without any storage permission.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/gallery").setMethodCallHandler { call, result ->
            val bytes = call.argument<ByteArray>("bytes")
            val name = call.argument<String>("name")
            when (call.method) {
                "savePng" -> {
                    val folder = call.argument<String>("folder")
                    if (bytes == null || name == null || folder == null) {
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    Thread {
                        val ok = try {
                            savePng(bytes, name.replace(Regex("[^A-Za-z0-9._-]"), "_"), folder.replace(Regex("[\\\\/:*?\"<>|]"), "_"))
                        } catch (e: Exception) {
                            false
                        }
                        runOnUiThread { result.success(ok) }
                    }.start()
                }
                "copyPng" -> {
                    if (bytes == null || name == null || bytes.isEmpty() || bytes.size > MAX_SHOT_BYTES) {
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    Thread {
                        // the file is written off the UI thread; the clipboard is set on it
                        val uri = try {
                            writeShot(bytes, name.replace(Regex("[^A-Za-z0-9._-]"), "_"))
                        } catch (e: Exception) {
                            null
                        }
                        runOnUiThread {
                            val ok = try {
                                if (uri == null) {
                                    false
                                } else {
                                    val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    cm.setPrimaryClip(ClipData.newUri(contentResolver, "Zaki Link", uri))
                                    true
                                }
                            } catch (e: Exception) {
                                false
                            }
                            result.success(ok)
                        }
                    }.start()
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun updateDir() = File(cacheDir, "zl-update")

    /** The one folder the copied screenshot lives in (see res/xml/update_paths.xml): only the latest picture is kept. */
    private fun shotDir() = File(cacheDir, "zl-shot")

    /**
     * Writes the picture into the app's own cache and returns a content:// link to it through the app's FileProvider. An app that pastes it
     * is given read access to that one picture by Android itself (the provider allows grants and is not exported).
     */
    private fun writeShot(bytes: ByteArray, name: String): Uri {
        val dir = shotDir()
        dir.mkdirs()
        dir.listFiles()?.forEach { it.delete() }
        val f = File(dir, "$name.png")
        f.writeBytes(bytes)
        return FileProvider.getUriForFile(this, "$packageName.updates", f)
    }

    /**
     * Hands a downloaded APK to Android's installer (the person confirms on the system screen: an install from outside the Play
     * Store always needs that). Only a file inside the app's own update folder is ever offered. Returns "started",
     * "needs_permission" (Android's page for allowing installs from this app was opened; the person comes back and taps again)
     * or "failed".
     */
    private fun installApk(path: String?): String {
        if (path == null) return "failed"
        return try {
            val dir = updateDir().canonicalFile
            val f = File(path).canonicalFile
            if (!f.path.startsWith(dir.path + File.separator) || !f.isFile || !f.name.endsWith(".apk")) return "failed"
            if (!packageManager.canRequestPackageInstalls()) {
                startActivity(
                    Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName"))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                )
                return "needs_permission"
            }
            val uri = FileProvider.getUriForFile(this, "$packageName.updates", f)
            startActivity(
                Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            )
            "started"
        } catch (e: Exception) {
            "failed"
        }
    }

    private fun savePng(bytes: ByteArray, name: String, folder: String): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, "$name.png")
                put(MediaStore.Images.Media.MIME_TYPE, "image/png")
                put(MediaStore.Images.Media.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/" + folder)
                put(MediaStore.Images.Media.IS_PENDING, 1)
            }
            val uri = contentResolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) ?: return false
            val written = contentResolver.openOutputStream(uri)?.use { it.write(bytes); true } ?: false
            values.clear()
            values.put(MediaStore.Images.Media.IS_PENDING, 0)
            contentResolver.update(uri, values, null, null)
            return written
        }
        // Android 8 / 9: writing to the shared Pictures folder needs a permission this app does not ask for, so the picture
        // goes to the app's own pictures folder (Android/data/io.zakiai.zakilink/files/Pictures/<folder>).
        val dir = File(getExternalFilesDir(Environment.DIRECTORY_PICTURES), folder)
        if (!dir.exists() && !dir.mkdirs()) return false
        File(dir, "$name.png").writeBytes(bytes)
        return true
    }
}
