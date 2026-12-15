// The Android side of the sound (AudioBridge.kt): the microphone and the speaker for a voice call, and the device sound. Nothing here
// opens by itself: the hub calls it only after the person said yes. Opus packets only (20 ms, 48 kHz); the codec lives on the phone.
import 'dart:async';

import 'package:flutter/services.dart';

abstract class AudioDevice {
  /// one Opus packet of the microphone (mono) / of the phone's own sound (stereo)
  void Function(Uint8List opus)? onMic;
  void Function(Uint8List opus)? onDevice;

  /// the microphone was taken away (a phone call, another app)
  void Function()? onMicFail;

  /// the capture of this phone's own sound ended by itself (the screen sharing it rides on stopped)
  void Function()? onCaptureFail;

  /// can this phone encode and decode Opus?
  Future<bool> supported();

  /// can it also give its OWN sound (Android 10 and later)?
  Future<bool> captureSupported();

  /// the microphone permission: asks Android only when it is not granted yet
  Future<bool> permission();
  Future<bool> micStart();
  Future<void> micStop();
  Future<void> mute(bool on);
  Future<bool> voiceStart(); // the speaker of a call
  Future<void> voiceStop();
  Future<bool> soundStart(); // the speaker for the other device's sound
  Future<void> soundStop();
  void play(Uint8List opus, {required bool sound});
  Future<bool> captureStart(); // this phone's own sound, for the one looking at it
  Future<void> captureStop();
  void listen();
  void dispose();
}

class ChannelAudioDevice implements AudioDevice {
  static const _m = MethodChannel('io.zakiai.zakilink/audio');
  static const _e = EventChannel('io.zakiai.zakilink/audio_events');
  StreamSubscription<dynamic>? _sub;

  @override
  void Function(Uint8List opus)? onMic;
  @override
  void Function(Uint8List opus)? onDevice;
  @override
  void Function()? onMicFail;
  @override
  void Function()? onCaptureFail;

  Future<bool> _bool(String name, [Map<String, dynamic>? args]) async {
    try {
      return (await _m.invokeMethod<bool>(name, args)) ?? false;
    } catch (_) {
      return false;
    }
  }

  @override
  void listen() {
    _sub ??= _e.receiveBroadcastStream().listen((e) {
      if (e is! Map) return;
      final b = e['b'];
      switch (e['e']) {
        case 'mic':
          if (b is Uint8List) onMic?.call(b);
        case 'dev':
          if (b is Uint8List) onDevice?.call(b);
        case 'micfail':
          onMicFail?.call();
        case 'capfail':
          onCaptureFail?.call();
      }
    }, onError: (_) {});
  }

  @override
  void dispose() {
    _sub?.cancel();
    _sub = null;
  }

  @override
  Future<bool> supported() => _bool('supported');
  @override
  Future<bool> captureSupported() => _bool('captureSupported');
  @override
  Future<bool> permission() => _bool('permission');
  @override
  Future<bool> micStart() => _bool('micStart');
  @override
  Future<void> micStop() => _bool('micStop');
  @override
  Future<void> mute(bool on) => _bool('mute', {'on': on});
  @override
  Future<bool> voiceStart() => _bool('voiceStart');
  @override
  Future<void> voiceStop() => _bool('voiceStop');
  @override
  Future<bool> soundStart() => _bool('soundStart');
  @override
  Future<void> soundStop() => _bool('soundStop');
  @override
  void play(Uint8List opus, {required bool sound}) {
    unawaited(_bool('play', {'b': opus, 'sound': sound}));
  }

  @override
  Future<bool> captureStart() => _bool('captureStart');
  @override
  Future<void> captureStop() => _bool('captureStop');
}
