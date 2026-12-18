// The Android side of the phone-as-host (HostBridge.kt / HostService.kt / ZakiAccessibilityService.kt), behind [HostPlatform] so the logic is
// tested without a phone. Any failure of the channel (no plugin in a test, a phone that refuses) reads as «not available», never a crash.
import 'dart:async';

import 'package:flutter/services.dart';

import 'host_core.dart';
import 'host_input.dart';

/// What the controller needs from the phone beyond [HostPlatform]: the questions Android asks, and the news it sends.
abstract class HostDevice implements HostPlatform {
  void Function(Uint8List jpeg)? onFrame;
  void Function()? onStopped;
  bool get captureOn;
  void listen();
  void dispose();
  Future<void> refresh();
  Future<bool> requestCapture();
  Future<void> stopCapture();
  Future<void> openAccessibilitySettings();

  /// Android 13+ and the app came from an APK (not a store): the system may say «App was denied access» when the accessibility service
  /// is switched on, until the person allows restricted settings for this app (App info -> ⋮ -> Allow restricted settings)
  bool get restrictedLikely;

  /// the system's page about this app (where «Allow restricted settings» is)
  Future<void> openAppInfo();
  Future<void> notificationState(String state);

  /// the coloured pointers of the people who are in, drawn on this phone's own screen (an empty list clears them)
  Future<void> pointers(List<Map<String, Object?>> list);
}

class ChannelHostPlatform implements HostDevice {
  ChannelHostPlatform();
  static const _m = MethodChannel('io.zakiai.zakilink/host');
  static const _e = EventChannel('io.zakiai.zakilink/host_events');

  bool _control = false;
  bool _restricted = false;
  bool _capture = false;
  int _w = 1080, _h = 1920;
  StreamSubscription<dynamic>? _sub;

  /// pictures from the capture (JPEG) and the news that the capture ended (the person stopped it from Android)
  @override
  void Function(Uint8List jpeg)? onFrame;
  @override
  void Function()? onStopped;

  @override
  bool get captureOn => _capture;

  @override
  bool get controlReady => _control;

  @override
  ({int w, int h}) get screenSize => (w: _w, h: _h);

  @override
  void listen() {
    _sub ??= _e.receiveBroadcastStream().listen(
      (ev) {
        if (ev is! Map) return;
        if (ev['e'] == 'frame' && ev['b'] is Uint8List) {
          onFrame?.call(ev['b'] as Uint8List);
        } else if (ev['e'] == 'stopped') {
          _capture = false;
          onStopped?.call();
        }
      },
      onError: (_) {},
    );
  }

  @override
  void dispose() {
    _sub?.cancel();
    _sub = null;
  }

  /// Reads what Android says now: is the accessibility service on, is the capture running, how big is the screen.
  @override
  Future<void> refresh() async {
    try {
      final r = await _m.invokeMapMethod<String, dynamic>('status');
      if (r == null) return;
      _control = r['accessibility'] == true;
      _restricted = r['restricted'] == true;
      _capture = r['capture'] == true;
      if (r['w'] is int && r['h'] is int && (r['w'] as int) > 0 && (r['h'] as int) > 0) {
        _w = r['w'] as int;
        _h = r['h'] as int;
      }
    } catch (_) {
      _control = false;
      _capture = false;
    }
  }

  /// Android's own «start recording the screen» question. True when the person said yes and the capture is up.
  @override
  Future<bool> requestCapture() async {
    try {
      final ok = await _m.invokeMethod<bool>('requestCapture') ?? false;
      await refresh();
      return ok && _capture;
    } catch (_) {
      return false;
    }
  }

  @override
  Future<void> stopCapture() async {
    _capture = false;
    try {
      await _m.invokeMethod<void>('stopCapture');
    } catch (_) {}
  }

  @override
  bool get restrictedLikely => _restricted;

  @override
  Future<void> openAppInfo() async {
    try {
      await _m.invokeMethod<void>('openAppInfo');
    } catch (_) {}
  }

  @override
  Future<void> openAccessibilitySettings() async {
    try {
      await _m.invokeMethod<void>('openAccessibility');
    } catch (_) {}
  }

  /// the notification's words: «ready» · «ask» (a question waits) · «live» (somebody is looking)
  @override
  Future<void> notificationState(String state) async {
    try {
      await _m.invokeMethod<void>('ask', {'state': state});
    } catch (_) {}
  }

  /// [{x, y} fractions of the screen, color '#rrggbb', name}]: drawn by the accessibility service (no extra permission); nothing if it is off
  @override
  Future<void> pointers(List<Map<String, Object?>> list) async {
    try {
      await _m.invokeMethod<void>('pointers', {'list': list});
    } catch (_) {}
  }

  void _frames(HostCfg c, bool on) {
    _m.invokeMethod<void>('frames', {'fps': c.fps, 'quality': c.quality, 'scale': c.scale, 'on': on}).catchError((_) {});
  }

  @override
  void startFrames(HostCfg cfg) => _frames(cfg, true);
  @override
  void setFrames(HostCfg cfg) => _frames(cfg, true);
  @override
  void stopFrames() => _frames(const HostCfg(1, 10, 0.25), false);
  @override
  void requestFrame() {
    _m.invokeMethod<void>('requestFrame').catchError((_) {});
  }

  @override
  void input(List<HostCmd> cmds) {
    if (cmds.isEmpty) return;
    _m.invokeMethod<void>('input', {'cmds': cmds}).catchError((_) {});
  }
}
