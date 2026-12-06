// The few things the app asks the phone to do that a test must be able to replace: the clipboard, saving a picture to the
// gallery, and the screen orientation. Each has a small interface; the real one is used by the app, a fake by the tests.
import 'package:flutter/services.dart';

import '../config/defaults.dart';

abstract class ClipboardIO {
  Future<String?> readText();
  Future<void> writeText(String text);
}

class SystemClipboardIO implements ClipboardIO {
  const SystemClipboardIO();
  @override
  Future<String?> readText() async {
    try {
      return (await Clipboard.getData(Clipboard.kTextPlain))?.text;
    } catch (_) {
      return null; // Android refuses the clipboard to an app that is not in front: it is simply empty for us then
    }
  }

  @override
  Future<void> writeText(String text) =>
      Clipboard.setData(ClipboardData(text: text));
}

abstract class ScreenshotSaver {
  /// Saves a PNG into the phone's pictures; true when it was written.
  Future<bool> savePng(Uint8List png, String name);
}

/// Saves through MainActivity.kt: MediaStore (Pictures/the folder) on Android 10+, the app's own pictures folder before that.
/// Neither needs a storage permission, so the app still asks for INTERNET and WAKE_LOCK only.
class GalleryScreenshotSaver implements ScreenshotSaver {
  const GalleryScreenshotSaver();
  static const _channel = MethodChannel('io.zakiai.zakilink/gallery');
  @override
  Future<bool> savePng(Uint8List png, String name) async {
    try {
      return await _channel.invokeMethod<bool>('savePng', {
            'bytes': png,
            'name': name,
            'folder': kScreenshotFolder,
          }) ??
          false;
    } catch (_) {
      return false;
    }
  }
}

/// 'auto' | 'landscape' | 'portrait' -> what Android is allowed to rotate to.
List<DeviceOrientation> orientationsFor(String mode) => switch (mode) {
  'landscape' => const [
    DeviceOrientation.landscapeLeft,
    DeviceOrientation.landscapeRight,
  ],
  'portrait' => const [DeviceOrientation.portraitUp],
  _ => DeviceOrientation.values,
};

typedef OrientationApplier = Future<void> Function(String mode);

Future<void> applySystemOrientation(String mode) =>
    SystemChrome.setPreferredOrientations(orientationsFor(mode));
