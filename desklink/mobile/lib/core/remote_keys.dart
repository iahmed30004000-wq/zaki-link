// Keyboard towards the other PC: typed text, special keys, sticky modifiers, and Arabic (or anything with no key)
// through the host clipboard + Ctrl+V. Same behaviour as the phone page (server/mobile/mobile.js), only the sending is
// abstract so a test can read what would go out.
import 'dart:async';

import '../config/defaults.dart';
import 'protocol.dart';

class RemoteKeys {
  RemoteKeys({
    required this.sendIn,
    required this.sendClip,
    required this.canSend,
    required this.ensureDriver,
    this.onArabicHint,
    this.onMods,
    this.pasteDelay = const Duration(milliseconds: 150),
  });

  /// one input message body, e.g. {'k':'kd','code':'KeyA'}
  final void Function(Map<String, Object?>) sendIn;

  /// text to the host clipboard
  final void Function(String) sendClip;

  /// the same session is still the one we started with (checked before the delayed Ctrl+V)
  final Object? Function() canSend;

  /// the host only takes a clipboard text from the viewer that is driving it: make it know it is us
  final void Function() ensureDriver;
  final void Function()? onArabicHint;
  final void Function(Set<String>)? onMods;
  final Duration pasteDelay;

  /// sticky modifiers: pressed with the next key, then released
  final Set<String> mods = {};
  final Set<String> held = {};
  Future<void> _chain = Future.value();
  bool _hinted = false;

  static const modOrder = ['ControlLeft', 'AltLeft', 'ShiftLeft', 'MetaLeft'];

  void toggleMod(String code) {
    if (!mods.remove(code)) mods.add(code);
    onMods?.call({...mods});
  }

  void clearMods() {
    mods.clear();
    onMods?.call({});
  }

  List<Map<String, Object?>> _modEvents(bool down) {
    final order = modOrder.where(mods.contains).toList();
    return (down ? order : order.reversed.toList()).map((c) => {'k': down ? 'kd' : 'ku', 'code': c}).toList();
  }

  void sendEvents(List<Map<String, Object?>> list) {
    for (final ev in [..._modEvents(true), ...list, ..._modEvents(false)]) {
      sendIn(ev);
    }
    if (mods.isNotEmpty) clearMods(); // sticky modifiers are used once
  }

  void tap(String code) => sendEvents([{'k': 'kd', 'code': code}, {'k': 'ku', 'code': code}]);

  /// A modifier pressed and released ON ITS OWN (Win opens the Start menu, Alt reaches the menu bar). If the same modifier was
  /// armed as a sticky one it is taken out first, so it is pressed once; other sticky modifiers are still used with it.
  void pressAlone(String code) {
    if (mods.remove(code)) onMods?.call({...mods});
    tap(code);
  }

  /// a shortcut: the sticky modifiers plus [codes] (e.g. Ctrl), then [last]
  void combo(List<String> codes, String last) {
    mods.addAll(codes);
    tap(last);
  }

  /// Text typed on the phone. Characters with a key go as key presses; anything else (Arabic ...) goes through the
  /// host clipboard and one Ctrl+V.
  void typeText(String text, {bool hint = true}) {
    if (text.isEmpty) return;
    final keys = textToKeys(text);
    if (keys != null) {
      sendEvents(keys);
      return;
    }
    if (hint && !_hinted) {
      _hinted = true;
      onArabicHint?.call();
    }
    pasteText(text, thenPaste: true);
  }

  /// Text to the host clipboard, optionally followed by Ctrl+V on the host. Queued: one text at a time, in order.
  void pasteText(String text, {required bool thenPaste}) {
    if (text.length > kLink.clipMaxChars) text = text.substring(0, kLink.clipMaxChars);
    final who = canSend();
    _chain = _chain.then((_) async {
      if (who == null || canSend() != who) return;
      ensureDriver();
      sendClip(text);
      if (!thenPaste) return;
      await Future<void>.delayed(pasteDelay);
      if (canSend() != who) return; // the session ended meanwhile: never paste into whatever comes next
      for (final ev in const [
        {'k': 'kd', 'code': 'ControlLeft'},
        {'k': 'kd', 'code': 'KeyV'},
        {'k': 'ku', 'code': 'KeyV'},
        {'k': 'ku', 'code': 'ControlLeft'},
      ]) {
        sendIn(ev);
      }
    });
  }

  /// physical key held / released (a Bluetooth keyboard)
  void down(String code) {
    if (code.isEmpty || code.length > keyCodeMax) return;
    held.add(code);
    sendIn({'k': 'kd', 'code': code});
  }

  void up(String code) {
    if (held.remove(code)) sendIn({'k': 'ku', 'code': code});
  }

  /// let go of everything (app in background, session end)
  void releaseAll() {
    for (final c in held.toList()) {
      sendIn({'k': 'ku', 'code': c});
    }
    held.clear();
    clearMods();
  }
}
