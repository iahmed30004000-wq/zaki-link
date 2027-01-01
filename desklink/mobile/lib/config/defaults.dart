// Every tunable number and address of the app, in ONE place. Nothing else in lib/ contains a literal of this kind:
// the Settings screen shows these values, lets the person change them, and keeps the changes on the phone
// (AppSettings in core/settings.dart). This file is only what a fresh install starts with.

/// The relay a fresh install talks to (Settings > Server changes it).
const String kDefaultServer = 'wss://link.zakiai.io';

/// The quality presets of the phone (`speed` and `balanced` use the same numbers as `app/ui` and `server/mobile/proto.js`).
class QualityPreset {
  const QualityPreset({
    required this.fps,
    required this.quality,
    required this.scale,
  });
  final int fps; // pictures per second the host may send
  final int quality; // JPEG quality 1..100
  final double scale; // fraction of the screen size
}

const Map<String, QualityPreset> kQualityPresets = {
  'speed': QualityPreset(fps: 15, quality: 40, scale: 0.5),
  'balanced': QualityPreset(fps: 24, quality: 55, scale: 0.75),
  // High: the most the PC accepts today without any change on its side (it clamps fps 1..60, JPEG quality 10..95 and
  // scale 0.25..1, see onCtrl in app/ui/app.js). Full screen size, best JPEG, and the fastest rate Settings allows.
  // On a slow line the PC's automatic drop (Settings > "automatic quality") still lowers it by itself.
  'high': QualityPreset(fps: 30, quality: 95, scale: 1.0),
};

/// The choices in the order they are shown (the presets above, then the person's own numbers).
const List<String> kQualityChoices = ['speed', 'balanced', 'high', 'custom'];

/// What "Custom" starts from.
const QualityPreset kCustomQualityStart = QualityPreset(
  fps: 20,
  quality: 60,
  scale: 0.6,
);

/// Limits of the Settings sliders (the host clamps the same way, see shared/ctl.rs in the desktop app).
const int kMinFps = 2, kMaxFps = 30;
const int kMinJpegQuality = 10, kMaxJpegQuality = 95;
const double kMinScale = 0.25, kMaxScale = 1.0;

/// Touch behaviour. The Android app's double-tap window is wider than the phone web page's (gestures.js: 320 ms / 48 px):
/// on a real finger the second tap of "double tap, then drag" comes later and lands further away than that.
/// All of them are in Settings (ranges below).
class TouchDefaults {
  const TouchDefaults();
  final int tapMs =
      260; // a touch shorter than this, without moving, is a click
  final int longMs = 520; // held this long without moving: right click
  final int doubleMs = 450; // second tap within this: press and hold = drag
  final double doubleDist = 80; // ... and within this many logical pixels
  final double slop = 10; // movement below this is still a tap
  final double pinchSlop = 14;
  final double scrollSlop = 10;
  final double sensitivity = 1.8; // pointer speed in trackpad mode
  final double wheelK = 3; // two-finger scroll speed
  final int wheelMax = 2400;
  final double minZoom = 1;
  final double maxZoom = 6;
}

const TouchDefaults kTouch = TouchDefaults();

/// Pointer acceleration of trackpad mode: the faster the finger moves, the further the pointer goes, like a laptop.
/// gain = sensitivity * (1 + acceleration * min(finger speed / [accelRefPx], [accelCap]))  (finger speed = px per move event)
/// `acceleration` 0 = off (the pointer follows the finger at one steady speed).
class AccelDefaults {
  const AccelDefaults();
  final double acceleration = 0.6;
  final double refPx =
      8; // a finger moving this many px per event counts as "fast"
  final double cap = 3; // how many times "fast" still adds more
}

const AccelDefaults kAccel = AccelDefaults();
const double kMinAccel = 0, kMaxAccel = 2;

/// Ranges of the touch sliders in Settings.
const double kMinSensitivity = 0.5, kMaxSensitivity = 4.0;
const double kMinWheelK = 1, kMaxWheelK = 8;
const int kMinLongMs = 300, kMaxLongMs = 1200;
const int kMinDoubleMs = 200, kMaxDoubleMs = 900; // window of "double tap, then drag"
const double kMinDoubleDist = 24, kMaxDoubleDist = 160; // how far the second tap may land from the first (logical px)
const int kMinTapMs = 120, kMaxTapMs = 500; // a touch shorter than this is a click

/// The quick side menu (the round menu of AnyDesk, as a strip on the screen edge).
class MenuDefaults {
  const MenuDefaults();
  final int animMs = 240; // sliding out / in
  final double edgePx =
      22; // width of the strip at the screen edge that opens it with a swipe
  final double handleHeight = 56;
  final double handleOpacity = 0.55;
  final double swipeOpenPx = 8; // how far a swipe from the edge must go (beyond the usual touch slop) to open the menu
  final double buttonPx = 52; // the floating round button that opens the menu
  final double buttonMargin = 6; // gap between the button and the screen edge
  final double buttonOpacity = 0.82;
  final double buttonStartY = 0.5; // where a fresh install puts it: this fraction of the screen height, from the top
}

const MenuDefaults kMenu = MenuDefaults();
const int kMinMenuAnimMs = 0, kMaxMenuAnimMs = 600;

/// The mouse pointer the phone draws on the remote screen in trackpad mode: its size is a multiple of the standard arrow
/// (1 = the arrow as drawn in ui/screen_view.dart, about 24 px tall). The person changes it in the quick menu or Settings.
const double kDefaultPointerSize = 0.6; // it was 1.0 and was too big; the person can still set it anywhere in the range
const double kMinPointerSize = 0.2, kMaxPointerSize = 3.0, kPointerSizeStep = 0.1;

/// The size stored by an install that never chose one was the OLD default: such an install moves to the new default once (see AppSettings).
const double kOldDefaultPointerSize = 1.0;

/// The device list on the first screen: how many recent (not favourite) devices are kept.
/// How many devices the list keeps (every device that was connected to stays; the oldest that is not a favourite goes first past this).
const int kDeviceBookMax = 50;

/// The gallery folder screenshots of the remote screen are saved in (the Pictures folder, inside a folder with this name).
const String kScreenshotFolder = 'Zaki Link';

/// Received files go to Download/ZakiLink (the folder name the desktop app uses on Windows).
const String kDownloadFolder = 'ZakiLink';
const int kDeviceNameMax = 60;

/// Connection behaviour.
class LinkDefaults {
  const LinkDefaults();
  final int pingEverySec = 20;
  final int deadAfterSec =
      60; // no answer to our pings for this long: the socket is dead, reconnect
  final int reconnectFirstMs = 1000;
  final int reconnectMaxIdleMs = 15000;
  final int reconnectMaxInSessionMs = 3000;
  final double reconnectGrowth = 1.6;
  final int handshakeTimeoutSec = 90;
  final int linkLostEndsAfterSec =
      125; // the relay keeps an accepted session ~2 minutes
  final int updateRetries =
      12; // the other PC is installing an update: ask again this many times
  final int updateRetryEverySec = 10;
  final int backgroundFps = 2; // while the app is not on screen
  final int clipMaxChars = 200000;
  final int clipPollMs = 1200; // how often the phone clipboard is looked at during a session (only while the app is on screen)
  final int pasteDelayMs =
      150; // between putting text on the host clipboard and pressing Ctrl+V
  final int returnFirstDelaySec = 8; // a PC that has just gone down needs a moment before it can be asked
  final int returnRetryEverySec = 5; // after a restart of the PC / the app: ask to come back this often until the window ends
  final int returnBadMax = 3; // ... but the PC refusing the token this many times means it no longer knows us: stop
}

const LinkDefaults kLink = LinkDefaults();

/// File transfer (the desktop protocol: offer / accept / ack / done / cancel + binary kind 2). Numbers match app/ui/app.js.
class FileDefaults {
  const FileDefaults();
  final int chunkBytes = 64 * 1024;
  final int windowBytes = 1024 * 1024; // un-acknowledged bytes in flight; hosts acknowledge every 128 KB (older ones every 512 KB)
  final int ackEveryBytes = 128 * 1024;
  final int pendingOffersMax = 5; // unanswered incoming offers kept; more are declined
  final int offerWaitSec = 120; // an offer nobody accepted within this is dropped
  final int stallSec = 60; // no progress for this long: the transfer is abandoned
  final int touchPauseMs = 20; // pause between pieces while a finger is on the screen, so the mouse stays smooth
  final int spareBytes = 64 * 1024 * 1024; // free space that must remain after a received file
  final int nameMax = 120;
}

const FileDefaults kFile = FileDefaults();

/// Defaults of the switches in Settings.
const bool kDefaultDirectTouch =
    false; // false = trackpad mode (phones), true = the finger is the pointer
const bool kDefaultInvertScroll = false;
const bool kDefaultKeepAwake = true;
const bool kDefaultShowPointer = true;
const bool kDefaultHaptics = true;
const bool kDefaultRememberPassword =
    false; // the password is NEVER kept unless the person turns this on
const bool kDefaultResumeSession = true;
// «more than one person on this phone» (the phone as a host): OFF = one viewer at a time, exactly as before
const bool kDefaultMvHost = false;
const int kDefaultMvHostMax = 4; // 2..8
const String kDefaultMvHostMode = 'ask'; // 'ask' (a viewer takes the control at once) | 'host' (the person at the phone gives it)
const bool kDefaultMvHostLabels = true; // the viewers' names are shown to each other
const bool kDefaultMvHostPointers = false; // each person's coloured dot + name on this phone's own screen (needs «more than one person» on)
const bool kDefaultFileTransfer = false; // sending / receiving files; the other PC must also allow files and the phone needs control
const int kDefaultFileMaxMb = 1024; // biggest file the phone sends or accepts (the desktop app allows 4 GB)
const int kMinFileMaxMb = 16, kMaxFileMaxMb = 4096, kFileMaxStepMb = 16;
const bool kDefaultRestartButtons = true; // «restart the PC» / «restart the app» in the session menu (the PC's owner has the real say, on his side)
const bool kDefaultBlankButton = true; // «hide the other screen» in the session menu (the PC's owner has the real say, on his side; it is a visual hiding only)
const bool kDefaultAutoReturn = true; // come back by itself after a restart or a crash of the other app (with the one-time token)
const bool kDefaultChatNotify = false; // a system notification for a chat message while the app is away (Android's permission is asked only when it is switched on)
const bool kDefaultLockOnEnd = false; // ask the other PC to lock when I end the session (it must allow that on its side too)
const bool kDefaultClipboardSync = true; // text only; only while a session is open; the clipboard as it was at the start is never sent
const bool kDefaultAutoQuality =
    true; // tell the PC we understand its automatic quality drop on a slow line
const String kDefaultOrientation =
    'auto'; // 'auto' | 'landscape' | 'portrait' while a session is open
const String kDefaultMenuSide = 'right'; // 'right' | 'left'
const String kDefaultMenuStyle = 'button'; // 'button' = a floating round button you can drag | 'strip' = a thin handle on the screen edge
const String kDefaultFit = 'fit'; // 'fit' | 'original'
const int kPasswordLengthHint = 8;

/// Shown in Settings > About. A test keeps it equal to `version:` in pubspec.yaml.
// A release build gets the real numbers from the release workflow (--dart-define=ZL_VERSION / ZL_BUILD, the same numbers it gives
// Android as versionName / versionCode); a build on a developer machine uses the defaults, which a test keeps equal to pubspec.yaml.
const String kAppVersion = String.fromEnvironment('ZL_VERSION', defaultValue: '1.0.1');

/// Android's versionCode (the number after `+` in pubspec.yaml; a test keeps them equal). Only this number decides what is newer.
const int kAppBuild = int.fromEnvironment('ZL_BUILD', defaultValue: 2);

/// Self-update (core/app_update.dart): the automatic check is on by default and looks at most this often; every request ends after the time-out.
const bool kDefaultAutoUpdate = true;
const Duration kUpdateEvery = Duration(hours: 1); // the automatic look for a newer version: at most this often (the app asks when it is opened and every hour)
const Duration kUpdateTimeout = Duration(seconds: 20);
const int kUpdateMaxBytes = 200 * 1024 * 1024;
