// The few things the app asks the phone to do that a test must be able to replace: the clipboard, saving a picture to the
// gallery, and the screen orientation. Each has a small interface; the real one is used by the app, a fake by the tests.
import 'package:flutter/services.dart';

import '../config/defaults.dart';
import 'file_transfer.dart';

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

  /// Puts a PNG on the phone's clipboard as a picture (not text), so another app can paste it; true when it was placed.
  Future<bool> copyPng(Uint8List png, String name);
}

/// Saves through MainActivity.kt: MediaStore (Pictures/the folder) on Android 10+, the app's own pictures folder before that.
/// Copying puts the picture in the app's own cache and hands the clipboard a content:// link to it through the app's FileProvider.
/// None of this needs a storage permission, so the app still asks for INTERNET and WAKE_LOCK only.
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

  @override
  Future<bool> copyPng(Uint8List png, String name) async {
    try {
      return await _channel.invokeMethod<bool>('copyPng', {'bytes': png, 'name': name}) ?? false;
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

/// The system file picker and the saving of received files, through MainActivity (FileBridge.kt). Neither needs a storage
/// permission: the picker hands out only what the person chose, received files go to Download/ZakiLink through MediaStore
/// (Android 10+) or the app's own downloads folder (Android 8/9).
class ChannelFileIO implements FileIO {
  const ChannelFileIO();
  static const _channel = MethodChannel('io.zakiai.zakilink/files');

  @override
  Future<List<PickedFile>> pick() async {
    final r = await _channel.invokeListMethod<Map<Object?, Object?>>('pick') ?? const [];
    return [
      for (final m in r)
        _ChannelPicked(m['id']! as int, m['name']! as String, (m['size']! as num).toInt()),
    ];
  }

  /// Android told the app that files were shared to it («Share -> Zaki Link»): the app takes them now.
  static void Function()? onShared;

  static bool _wired = false;

  /// Starts listening to Android's «something was shared to you» (once).
  static void listenShared() {
    if (_wired) return;
    _wired = true;
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'shared') onShared?.call();
      return null;
    });
  }

  @override
  Future<List<PickedFile>> takeShared() async {
    try {
      final r = await _channel.invokeListMethod<Map<Object?, Object?>>('takeShared') ?? const [];
      return [
        for (final m in r)
          _ChannelPicked(m['id']! as int, m['name']! as String, (m['size']! as num).toInt()),
      ];
    } catch (_) {
      return const [];
    }
  }

  @override
  Future<int?> freeBytes() async {
    try {
      return (await _channel.invokeMethod<num>('free'))?.toInt();
    } catch (_) {
      return null;
    }
  }

  @override
  Future<FileSink> openSink(String name, int size) async {
    try {
      final id = await _channel.invokeMethod<int>('open', {'name': name, 'size': size, 'folder': kDownloadFolder});
      if (id == null) throw const FileIOException('failed');
      return _ChannelSink(id);
    } on PlatformException catch (e) {
      throw FileIOException(e.code == 'space' ? 'space' : 'failed');
    }
  }
}

class _ChannelPicked implements PickedFile {
  _ChannelPicked(this._id, this.name, this.size);
  final int _id;
  @override
  final String name;
  @override
  final int size;
  @override
  Future<Uint8List> read(int offset, int length) async =>
      (await ChannelFileIO._channel.invokeMethod<Uint8List>('read', {'id': _id, 'offset': offset, 'length': length})) ?? Uint8List(0);
  @override
  Future<void> release() => ChannelFileIO._channel.invokeMethod<void>('release', {'id': _id});
}

class _ChannelSink implements FileSink {
  _ChannelSink(this._id);
  final int _id;
  @override
  Future<void> write(Uint8List data) => ChannelFileIO._channel.invokeMethod<void>('write', {'id': _id, 'bytes': data});
  @override
  Future<String?> finish() => ChannelFileIO._channel.invokeMethod<String>('finish', {'id': _id});
  @override
  Future<void> abort() => ChannelFileIO._channel.invokeMethod<void>('abort', {'id': _id});
}
