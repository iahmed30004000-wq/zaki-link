// The Android side of the phone-as-host, for tests: no capture, no touches, everything recorded.
import 'dart:typed_data';

import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/host/host_input.dart';
import 'package:zaki_link_mobile/core/host/host_platform.dart';

class FakeHostDevice implements HostDevice {
  bool control = true; // the accessibility service is on
  bool restricted = false; // Android 13+ from an APK: the system may refuse to let the service be switched on
  bool captureAnswer = true; // what the person says to Android's «start recording?»
  bool _capture = false;
  bool listening = false;
  bool disposed = false;
  int captureRequests = 0;
  final List<String> calls = [];
  final List<HostCmd> cmds = [];
  final List<String> states = [];
  HostCfg? cfg;

  @override
  void Function(Uint8List jpeg)? onFrame;
  @override
  void Function()? onStopped;

  @override
  bool get captureOn => _capture;
  @override
  bool get controlReady => control;
  @override
  ({int w, int h}) get screenSize => (w: 1080, h: 2400);

  /// a picture from the (pretend) screen
  void screen(List<int> jpeg) => onFrame?.call(Uint8List.fromList(jpeg));

  /// the person stops the recording from the status bar
  void systemStops() {
    _capture = false;
    onStopped?.call();
  }

  @override
  void listen() => listening = true;
  @override
  void dispose() => disposed = true;
  @override
  Future<void> refresh() async {}
  @override
  Future<bool> requestCapture() async {
    captureRequests++;
    _capture = captureAnswer;
    return captureAnswer;
  }

  @override
  Future<void> stopCapture() async {
    _capture = false;
    calls.add('stopCapture');
  }

  @override
  bool get restrictedLikely => restricted;
  @override
  Future<void> openAppInfo() async => calls.add('openAppInfo');
  @override
  Future<void> openAccessibilitySettings() async => calls.add('openAccessibility');
  @override
  Future<void> notificationState(String state) async => states.add(state);
  final List<List<Map<String, Object?>>> pointerCalls = [];
  @override
  Future<void> pointers(List<Map<String, Object?>> list) async => pointerCalls.add(list);
  @override
  void startFrames(HostCfg c) {
    calls.add('start');
    cfg = c;
  }

  @override
  void setFrames(HostCfg c) {
    calls.add('set');
    cfg = c;
  }

  @override
  void stopFrames() => calls.add('stop');
  @override
  void requestFrame() => calls.add('request');
  @override
  void input(List<HostCmd> c) => cmds.addAll(c);
}
