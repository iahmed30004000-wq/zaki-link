// The person's settings, kept on the phone (shared_preferences: nothing secret in here). Every field has its default
// in config/defaults.dart and a range there too; reading a stored value that is out of range clamps it.
import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/defaults.dart';
import 'gestures.dart';

/// Turns what the person typed into `wss://host[:port]`, or null if it is not a usable address.
/// A bare name gets `wss://`. `ws://` (not encrypted) is refused unless [allowInsecure] (tests against a local relay).
String? normalizeServer(String raw, {bool allowInsecure = false}) {
  var s = raw.trim();
  if (s.isEmpty || s.contains(RegExp(r'\s'))) return null;
  if (!s.contains('://')) s = 'wss://$s';
  final u = Uri.tryParse(s);
  if (u == null || u.host.isEmpty || u.userInfo.isNotEmpty || u.hasQuery || u.hasFragment) return null;
  if (u.scheme != 'wss' && !(allowInsecure && u.scheme == 'ws')) return null;
  if (u.path.isNotEmpty && u.path != '/') return null;
  if (!RegExp(r'^[A-Za-z0-9.\-]+$').hasMatch(u.host)) return null;
  final port = u.hasPort ? ':${u.port}' : '';
  return '${u.scheme}://${u.host}$port';
}

class AppSettings extends ChangeNotifier {
  AppSettings(this._prefs) {
    _load();
  }

  final SharedPreferences _prefs;

  String server = kDefaultServer;
  String quality = 'speed'; // 'speed' | 'balanced' | 'custom'
  int customFps = kCustomQualityStart.fps;
  int customJpeg = kCustomQualityStart.quality;
  double customScale = kCustomQualityStart.scale;
  bool directTouch = kDefaultDirectTouch;
  double sensitivity = kTouch.sensitivity;
  double wheelK = kTouch.wheelK;
  bool invertScroll = kDefaultInvertScroll;
  int longMs = kTouch.longMs;
  bool showPointer = kDefaultShowPointer;
  bool haptics = kDefaultHaptics;
  bool keepAwake = kDefaultKeepAwake;
  bool resumeSession = kDefaultResumeSession;
  bool rememberPassword = kDefaultRememberPassword;
  String lastDeviceId = '';

  static const _k = (
    server: 'server', quality: 'quality', fps: 'custom_fps', jpeg: 'custom_jpeg', scale: 'custom_scale', direct: 'direct',
    sens: 'sens', wheel: 'wheel_k', invert: 'invert_scroll', longMs: 'long_ms', pointer: 'show_pointer', haptics: 'haptics',
    awake: 'keep_awake', resume: 'resume', remember: 'remember_pw', lastId: 'last_id',
  );

  void _load() {
    server = normalizeServer(_prefs.getString(_k.server) ?? '', allowInsecure: true) ?? kDefaultServer;
    final q = _prefs.getString(_k.quality);
    quality = (q == 'speed' || q == 'balanced' || q == 'custom') ? q! : 'speed';
    customFps = (_prefs.getInt(_k.fps) ?? customFps).clamp(kMinFps, kMaxFps);
    customJpeg = (_prefs.getInt(_k.jpeg) ?? customJpeg).clamp(kMinJpegQuality, kMaxJpegQuality);
    customScale = (_prefs.getDouble(_k.scale) ?? customScale).clamp(kMinScale, kMaxScale);
    directTouch = _prefs.getBool(_k.direct) ?? directTouch;
    sensitivity = (_prefs.getDouble(_k.sens) ?? sensitivity).clamp(kMinSensitivity, kMaxSensitivity);
    wheelK = (_prefs.getDouble(_k.wheel) ?? wheelK).clamp(kMinWheelK, kMaxWheelK);
    invertScroll = _prefs.getBool(_k.invert) ?? invertScroll;
    longMs = (_prefs.getInt(_k.longMs) ?? longMs).clamp(kMinLongMs, kMaxLongMs);
    showPointer = _prefs.getBool(_k.pointer) ?? showPointer;
    haptics = _prefs.getBool(_k.haptics) ?? haptics;
    keepAwake = _prefs.getBool(_k.awake) ?? keepAwake;
    resumeSession = _prefs.getBool(_k.resume) ?? resumeSession;
    rememberPassword = _prefs.getBool(_k.remember) ?? rememberPassword;
    final id = _prefs.getString(_k.lastId) ?? '';
    lastDeviceId = RegExp(r'^\d{9}$').hasMatch(id) ? id : '';
  }

  /// The numbers sent to the host as `ctrl cfg` for the current quality choice.
  QualityPreset get qualityNumbers => switch (quality) {
        'custom' => QualityPreset(fps: customFps, quality: customJpeg, scale: customScale),
        final q => kQualityPresets[q] ?? kQualityPresets['speed']!,
      };

  GestureConfig get gestureConfig => GestureConfig.defaults()
    ..sens = sensitivity
    ..wheelK = wheelK
    ..longMs = longMs
    ..invertScroll = invertScroll;

  TouchMode get touchMode => directTouch ? TouchMode.direct : TouchMode.trackpad;

  /// Applies [change] and keeps everything.
  void update(void Function(AppSettings s) change) {
    change(this);
    server = normalizeServer(server, allowInsecure: true) ?? kDefaultServer;
    customFps = customFps.clamp(kMinFps, kMaxFps);
    customJpeg = customJpeg.clamp(kMinJpegQuality, kMaxJpegQuality);
    customScale = customScale.clamp(kMinScale, kMaxScale);
    sensitivity = sensitivity.clamp(kMinSensitivity, kMaxSensitivity);
    wheelK = wheelK.clamp(kMinWheelK, kMaxWheelK);
    longMs = longMs.clamp(kMinLongMs, kMaxLongMs);
    unawaited(_save());
    notifyListeners();
  }

  Future<void> _save() async {
    await _prefs.setString(_k.server, server);
    await _prefs.setString(_k.quality, quality);
    await _prefs.setInt(_k.fps, customFps);
    await _prefs.setInt(_k.jpeg, customJpeg);
    await _prefs.setDouble(_k.scale, customScale);
    await _prefs.setBool(_k.direct, directTouch);
    await _prefs.setDouble(_k.sens, sensitivity);
    await _prefs.setDouble(_k.wheel, wheelK);
    await _prefs.setBool(_k.invert, invertScroll);
    await _prefs.setInt(_k.longMs, longMs);
    await _prefs.setBool(_k.pointer, showPointer);
    await _prefs.setBool(_k.haptics, haptics);
    await _prefs.setBool(_k.awake, keepAwake);
    await _prefs.setBool(_k.resume, resumeSession);
    await _prefs.setBool(_k.remember, rememberPassword);
    await _prefs.setString(_k.lastId, lastDeviceId);
  }

  /// Back to the values in config/defaults.dart. (The phone's relay identity is not a setting and is left alone.)
  void resetToDefaults() => update((s) {
        s.server = kDefaultServer;
        s.quality = 'speed';
        s.customFps = kCustomQualityStart.fps;
        s.customJpeg = kCustomQualityStart.quality;
        s.customScale = kCustomQualityStart.scale;
        s.directTouch = kDefaultDirectTouch;
        s.sensitivity = kTouch.sensitivity;
        s.wheelK = kTouch.wheelK;
        s.invertScroll = kDefaultInvertScroll;
        s.longMs = kTouch.longMs;
        s.showPointer = kDefaultShowPointer;
        s.haptics = kDefaultHaptics;
        s.keepAwake = kDefaultKeepAwake;
        s.resumeSession = kDefaultResumeSession;
        s.rememberPassword = kDefaultRememberPassword;
      });
}
