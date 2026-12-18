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
  if (u == null ||
      u.host.isEmpty ||
      u.userInfo.isNotEmpty ||
      u.hasQuery ||
      u.hasFragment)
    { return null; }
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
  String quality = 'speed'; // one of kQualityChoices
  int customFps = kCustomQualityStart.fps;
  int customJpeg = kCustomQualityStart.quality;
  double customScale = kCustomQualityStart.scale;
  bool directTouch = kDefaultDirectTouch;
  double sensitivity = kTouch.sensitivity;
  double wheelK = kTouch.wheelK;
  bool invertScroll = kDefaultInvertScroll;
  int longMs = kTouch.longMs;
  int doubleMs = kTouch.doubleMs;
  double doubleDist = kTouch.doubleDist;
  int tapMs = kTouch.tapMs;
  bool showPointer = kDefaultShowPointer;
  double pointerSize = kDefaultPointerSize; // size of the drawn mouse pointer, a multiple of the standard arrow
  bool haptics = kDefaultHaptics;
  bool keepAwake = kDefaultKeepAwake;
  bool resumeSession = kDefaultResumeSession;
  bool rememberPassword = kDefaultRememberPassword;
  String lastDeviceId = '';
  double acceleration = kAccel.acceleration;
  bool clipboardSync = kDefaultClipboardSync;
  bool lockOnEnd = kDefaultLockOnEnd;
  bool restartButtons = kDefaultRestartButtons;
  bool autoReturn = kDefaultAutoReturn;
  bool chatNotify = kDefaultChatNotify;
  bool blankButton = kDefaultBlankButton;
  bool fileTransfer = kDefaultFileTransfer;
  bool mvHost = kDefaultMvHost; // more than one person on this phone (as a host)
  int mvHostMax = kDefaultMvHostMax;
  String mvHostMode = kDefaultMvHostMode;
  bool mvHostLabels = kDefaultMvHostLabels;
  bool mvHostPointers = kDefaultMvHostPointers; // coloured dots on this phone's own screen
  int fileMaxMb = kDefaultFileMaxMb;
  bool autoQuality = kDefaultAutoQuality;
  String orientation = kDefaultOrientation; // 'auto' | 'landscape' | 'portrait'
  String menuSide = kDefaultMenuSide; // 'right' | 'left' (the edge the button sits on / the strip is on)
  String menuStyle = kDefaultMenuStyle; // 'button' | 'strip'
  double menuButtonY = kMenu.buttonStartY; // the floating button's place: fraction of the screen height (0 = top)
  int menuAnimMs = kMenu.animMs;
  String fit = kDefaultFit; // 'fit' | 'original'
  bool autoUpdate = kDefaultAutoUpdate; // look for a newer app version by itself (core/app_update.dart)
  int lastUpdateCheck = 0; // when it last did (ms since epoch); not a setting the person sees, never reset

  static const _k = (
    server: 'server',
    quality: 'quality',
    fps: 'custom_fps',
    jpeg: 'custom_jpeg',
    scale: 'custom_scale',
    direct: 'direct',
    sens: 'sens',
    wheel: 'wheel_k',
    invert: 'invert_scroll',
    longMs: 'long_ms',
    doubleMs: 'double_ms',
    doubleDist: 'double_dist',
    tapMs: 'tap_ms',
    pointer: 'show_pointer',
    pointerSize: 'pointer_size',
    pointerVer: 'pointer_ver',
    haptics: 'haptics',
    awake: 'keep_awake',
    resume: 'resume',
    remember: 'remember_pw',
    lastId: 'last_id',
    accel: 'accel',
    clip: 'clip_sync',
    lockEnd: 'lock_on_end',
    restartBtn: 'restart_buttons',
    autoReturn: 'auto_return',
    chatNotify: 'chat_notify',
    blankBtn: 'blank_button',
    files: 'file_transfer',
    mvHost: 'mv_host',
    mvMax: 'mv_host_max',
    mvMode: 'mv_host_mode',
    mvLabels: 'mv_host_labels',
    mvPointers: 'mv_host_pointers',
    fileMb: 'file_max_mb',
    aq: 'auto_quality',
    orient: 'orientation',
    side: 'menu_side',
    style: 'menu_style',
    btnY: 'menu_button_y',
    anim: 'menu_anim_ms',
    fit: 'fit',
    autoUpdate: 'auto_update',
    lastUpdate: 'last_update_check',
  );

  void _load() {
    server =
        normalizeServer(
          _prefs.getString(_k.server) ?? '',
          allowInsecure: true,
        ) ??
        kDefaultServer;
    final q = _prefs.getString(_k.quality);
    quality = kQualityChoices.contains(q) ? q! : 'speed';
    customFps = (_prefs.getInt(_k.fps) ?? customFps).clamp(kMinFps, kMaxFps);
    customJpeg = (_prefs.getInt(_k.jpeg) ?? customJpeg).clamp(
      kMinJpegQuality,
      kMaxJpegQuality,
    );
    customScale = (_prefs.getDouble(_k.scale) ?? customScale).clamp(
      kMinScale,
      kMaxScale,
    );
    directTouch = _prefs.getBool(_k.direct) ?? directTouch;
    sensitivity = (_prefs.getDouble(_k.sens) ?? sensitivity).clamp(
      kMinSensitivity,
      kMaxSensitivity,
    );
    wheelK = (_prefs.getDouble(_k.wheel) ?? wheelK).clamp(
      kMinWheelK,
      kMaxWheelK,
    );
    invertScroll = _prefs.getBool(_k.invert) ?? invertScroll;
    longMs = (_prefs.getInt(_k.longMs) ?? longMs).clamp(kMinLongMs, kMaxLongMs);
    doubleMs = (_prefs.getInt(_k.doubleMs) ?? doubleMs).clamp(kMinDoubleMs, kMaxDoubleMs);
    doubleDist = (_prefs.getDouble(_k.doubleDist) ?? doubleDist).clamp(kMinDoubleDist, kMaxDoubleDist);
    tapMs = (_prefs.getInt(_k.tapMs) ?? tapMs).clamp(kMinTapMs, kMaxTapMs);
    showPointer = _prefs.getBool(_k.pointer) ?? showPointer;
    // a stored 1.0 from before the smaller default was never a choice (it was the default): it moves to the new default once.
    // From the first save on, `pointer_ver` says every stored value is the person's own.
    final storedPointer = _prefs.getDouble(_k.pointerSize);
    final pointerChosen = (_prefs.getInt(_k.pointerVer) ?? 0) >= 2;
    pointerSize = storedPointer == null || (!pointerChosen && storedPointer == kOldDefaultPointerSize)
        ? kDefaultPointerSize
        : storedPointer.clamp(kMinPointerSize, kMaxPointerSize);
    haptics = _prefs.getBool(_k.haptics) ?? haptics;
    keepAwake = _prefs.getBool(_k.awake) ?? keepAwake;
    resumeSession = _prefs.getBool(_k.resume) ?? resumeSession;
    rememberPassword = _prefs.getBool(_k.remember) ?? rememberPassword;
    final id = _prefs.getString(_k.lastId) ?? '';
    lastDeviceId = RegExp(r'^\d{9}$').hasMatch(id) ? id : '';
    acceleration = (_prefs.getDouble(_k.accel) ?? acceleration).clamp(
      kMinAccel,
      kMaxAccel,
    );
    clipboardSync = _prefs.getBool(_k.clip) ?? clipboardSync;
    lockOnEnd = _prefs.getBool(_k.lockEnd) ?? lockOnEnd;
    restartButtons = _prefs.getBool(_k.restartBtn) ?? restartButtons;
    autoReturn = _prefs.getBool(_k.autoReturn) ?? autoReturn;
    chatNotify = _prefs.getBool(_k.chatNotify) ?? chatNotify;
    blankButton = _prefs.getBool(_k.blankBtn) ?? blankButton;
    fileTransfer = _prefs.getBool(_k.files) ?? fileTransfer;
    mvHost = _prefs.getBool(_k.mvHost) ?? mvHost;
    mvHostMax = (_prefs.getInt(_k.mvMax) ?? mvHostMax).clamp(2, 8);
    mvHostMode = _prefs.getString(_k.mvMode) == 'host' ? 'host' : 'ask';
    mvHostLabels = _prefs.getBool(_k.mvLabels) ?? mvHostLabels;
    mvHostPointers = _prefs.getBool(_k.mvPointers) ?? mvHostPointers;
    fileMaxMb = (_prefs.getInt(_k.fileMb) ?? fileMaxMb).clamp(
      kMinFileMaxMb,
      kMaxFileMaxMb,
    );
    autoQuality = _prefs.getBool(_k.aq) ?? autoQuality;
    autoUpdate = _prefs.getBool(_k.autoUpdate) ?? autoUpdate;
    lastUpdateCheck = _prefs.getInt(_k.lastUpdate) ?? lastUpdateCheck;
    orientation = _oneOf(_prefs.getString(_k.orient), const [
      'auto',
      'landscape',
      'portrait',
    ], kDefaultOrientation);
    menuSide = _oneOf(_prefs.getString(_k.side), const [
      'right',
      'left',
    ], kDefaultMenuSide);
    menuStyle = _oneOf(_prefs.getString(_k.style), const [
      'button',
      'strip',
    ], kDefaultMenuStyle);
    menuButtonY = (_prefs.getDouble(_k.btnY) ?? menuButtonY).clamp(0.0, 1.0);
    menuAnimMs = (_prefs.getInt(_k.anim) ?? menuAnimMs).clamp(
      kMinMenuAnimMs,
      kMaxMenuAnimMs,
    );
    fit = _oneOf(_prefs.getString(_k.fit), const [
      'fit',
      'original',
    ], kDefaultFit);
  }

  static String _oneOf(String? v, List<String> allowed, String fallback) =>
      v != null && allowed.contains(v) ? v : fallback;

  /// The numbers sent to the host as `ctrl cfg` for the current quality choice.
  QualityPreset get qualityNumbers => switch (quality) {
    'custom' => QualityPreset(
      fps: customFps,
      quality: customJpeg,
      scale: customScale,
    ),
    final q => kQualityPresets[q] ?? kQualityPresets['speed']!,
  };

  GestureConfig get gestureConfig => GestureConfig.defaults()
    ..sens = sensitivity
    ..wheelK = wheelK
    ..longMs = longMs
    ..doubleMs = doubleMs
    ..doubleDist = doubleDist
    ..tapMs = tapMs
    ..invertScroll = invertScroll
    ..accel = acceleration;

  TouchMode get touchMode =>
      directTouch ? TouchMode.direct : TouchMode.trackpad;

  /// Applies [change] and keeps everything.
  void update(void Function(AppSettings s) change) {
    change(this);
    server = normalizeServer(server, allowInsecure: true) ?? kDefaultServer;
    quality = kQualityChoices.contains(quality) ? quality : 'speed';
    customFps = customFps.clamp(kMinFps, kMaxFps);
    customJpeg = customJpeg.clamp(kMinJpegQuality, kMaxJpegQuality);
    customScale = customScale.clamp(kMinScale, kMaxScale);
    sensitivity = sensitivity.clamp(kMinSensitivity, kMaxSensitivity);
    wheelK = wheelK.clamp(kMinWheelK, kMaxWheelK);
    longMs = longMs.clamp(kMinLongMs, kMaxLongMs);
    doubleMs = doubleMs.clamp(kMinDoubleMs, kMaxDoubleMs);
    doubleDist = doubleDist.clamp(kMinDoubleDist, kMaxDoubleDist);
    tapMs = tapMs.clamp(kMinTapMs, kMaxTapMs);
    pointerSize = pointerSize.clamp(kMinPointerSize, kMaxPointerSize);
    acceleration = acceleration.clamp(kMinAccel, kMaxAccel);
    menuAnimMs = menuAnimMs.clamp(kMinMenuAnimMs, kMaxMenuAnimMs);
    fileMaxMb = fileMaxMb.clamp(kMinFileMaxMb, kMaxFileMaxMb);
    orientation = _oneOf(orientation, const [
      'auto',
      'landscape',
      'portrait',
    ], kDefaultOrientation);
    menuSide = _oneOf(menuSide, const ['right', 'left'], kDefaultMenuSide);
    menuStyle = _oneOf(menuStyle, const ['button', 'strip'], kDefaultMenuStyle);
    menuButtonY = menuButtonY.clamp(0.0, 1.0);
    fit = _oneOf(fit, const ['fit', 'original'], kDefaultFit);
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
    await _prefs.setInt(_k.doubleMs, doubleMs);
    await _prefs.setDouble(_k.doubleDist, doubleDist);
    await _prefs.setInt(_k.tapMs, tapMs);
    await _prefs.setBool(_k.pointer, showPointer);
    await _prefs.setDouble(_k.pointerSize, pointerSize);
    await _prefs.setInt(_k.pointerVer, 2);
    await _prefs.setBool(_k.haptics, haptics);
    await _prefs.setBool(_k.awake, keepAwake);
    await _prefs.setBool(_k.resume, resumeSession);
    await _prefs.setBool(_k.remember, rememberPassword);
    await _prefs.setString(_k.lastId, lastDeviceId);
    await _prefs.setDouble(_k.accel, acceleration);
    await _prefs.setBool(_k.clip, clipboardSync);
    await _prefs.setBool(_k.lockEnd, lockOnEnd);
    await _prefs.setBool(_k.restartBtn, restartButtons);
    await _prefs.setBool(_k.autoReturn, autoReturn);
    await _prefs.setBool(_k.chatNotify, chatNotify);
    await _prefs.setBool(_k.blankBtn, blankButton);
    await _prefs.setBool(_k.files, fileTransfer);
    await _prefs.setBool(_k.mvHost, mvHost);
    await _prefs.setInt(_k.mvMax, mvHostMax);
    await _prefs.setString(_k.mvMode, mvHostMode);
    await _prefs.setBool(_k.mvLabels, mvHostLabels);
    await _prefs.setBool(_k.mvPointers, mvHostPointers);
    await _prefs.setInt(_k.fileMb, fileMaxMb);
    await _prefs.setBool(_k.aq, autoQuality);
    await _prefs.setString(_k.orient, orientation);
    await _prefs.setString(_k.side, menuSide);
    await _prefs.setString(_k.style, menuStyle);
    await _prefs.setDouble(_k.btnY, menuButtonY);
    await _prefs.setInt(_k.anim, menuAnimMs);
    await _prefs.setString(_k.fit, fit);
    await _prefs.setBool(_k.autoUpdate, autoUpdate);
    await _prefs.setInt(_k.lastUpdate, lastUpdateCheck);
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
    s.doubleMs = kTouch.doubleMs;
    s.doubleDist = kTouch.doubleDist;
    s.tapMs = kTouch.tapMs;
    s.showPointer = kDefaultShowPointer;
    s.pointerSize = kDefaultPointerSize;
    s.haptics = kDefaultHaptics;
    s.keepAwake = kDefaultKeepAwake;
    s.resumeSession = kDefaultResumeSession;
    s.rememberPassword = kDefaultRememberPassword;
    s.acceleration = kAccel.acceleration;
    s.clipboardSync = kDefaultClipboardSync;
    s.lockOnEnd = kDefaultLockOnEnd;
    s.restartButtons = kDefaultRestartButtons;
    s.autoReturn = kDefaultAutoReturn;
    s.chatNotify = kDefaultChatNotify;
    s.blankButton = kDefaultBlankButton;
    s.fileTransfer = kDefaultFileTransfer;
    s.mvHost = kDefaultMvHost;
    s.mvHostMax = kDefaultMvHostMax;
    s.mvHostMode = kDefaultMvHostMode;
    s.mvHostLabels = kDefaultMvHostLabels;
    s.mvHostPointers = kDefaultMvHostPointers;
    s.fileMaxMb = kDefaultFileMaxMb;
    s.autoQuality = kDefaultAutoQuality;
    s.orientation = kDefaultOrientation;
    s.menuSide = kDefaultMenuSide;
    s.menuStyle = kDefaultMenuStyle;
    s.menuButtonY = kMenu.buttonStartY;
    s.menuAnimMs = kMenu.animMs;
    s.fit = kDefaultFit;
    s.autoUpdate = kDefaultAutoUpdate;
  });
}
