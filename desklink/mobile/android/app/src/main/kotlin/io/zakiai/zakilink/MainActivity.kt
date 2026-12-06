package io.zakiai.zakilink

import android.content.ContentValues
import android.content.Intent
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity : FlutterActivity() {
    private val files = FileBridge(this)

    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!files.onActivityResult(requestCode, resultCode, data)) super.onActivityResult(requestCode, resultCode, data)
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        // Sending / receiving files (picker + saving into Download/ZakiLink), no storage permission.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/files").setMethodCallHandler(files::handle)
        // Saves a screenshot of the remote screen (a PNG made by the app) into the phone's pictures, without any storage permission.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "io.zakiai.zakilink/gallery").setMethodCallHandler { call, result ->
            if (call.method != "savePng") {
                result.notImplemented()
                return@setMethodCallHandler
            }
            val bytes = call.argument<ByteArray>("bytes")
            val name = call.argument<String>("name")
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
