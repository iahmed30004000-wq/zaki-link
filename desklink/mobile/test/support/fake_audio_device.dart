// The Android side of the sound, for tests: no microphone, no speaker, everything recorded.
import 'dart:typed_data';

import 'package:zaki_link_mobile/core/audio/audio_platform.dart';

class FakeAudioDevice implements AudioDevice {
  bool canDo = true; // the phone has an Opus codec
  bool permissionAnswer = true; // what the person says to Android's microphone question
  bool micOpens = true;
  bool captureOpens = true;
  bool canCapture = true; // Android 10 or later
  int permissionAsks = 0;
  bool mic = false, voice = false, sound = false, capture = false, muteOn = false;
  bool listening = false;
  final List<String> calls = [];
  final List<({Uint8List b, bool sound})> played = [];

  @override
  void Function(Uint8List opus)? onMic;
  @override
  void Function(Uint8List opus)? onDevice;
  @override
  void Function()? onMicFail;
  @override
  void Function()? onCaptureFail;

  @override
  void listen() => listening = true;
  @override
  void dispose() => calls.add('dispose');
  @override
  Future<bool> supported() async => canDo;
  @override
  Future<bool> captureSupported() async => canCapture;
  @override
  Future<bool> permission() async {
    permissionAsks++;
    return permissionAnswer;
  }

  @override
  Future<bool> micStart() async {
    calls.add('micStart');
    mic = micOpens;
    return micOpens;
  }

  @override
  Future<void> micStop() async {
    calls.add('micStop');
    mic = false;
  }

  @override
  Future<void> mute(bool on) async => muteOn = on;
  @override
  Future<bool> voiceStart() async {
    voice = true;
    return true;
  }

  @override
  Future<void> voiceStop() async => voice = false;
  @override
  Future<bool> soundStart() async {
    sound = true;
    return true;
  }

  @override
  Future<void> soundStop() async => sound = false;
  @override
  void play(Uint8List opus, {required bool sound}) => played.add((b: opus, sound: sound));
  @override
  Future<bool> captureStart() async {
    calls.add('captureStart');
    capture = captureOpens;
    return captureOpens;
  }

  @override
  Future<void> captureStop() async {
    calls.add('captureStop');
    capture = false;
  }

  /// a 20 ms packet of the microphone / of this phone's sound
  void micPacket(List<int> p) => onMic?.call(Uint8List.fromList(p));
  void soundPacket(List<int> p) => onDevice?.call(Uint8List.fromList(p));
}
