// A hardware keyboard (Bluetooth / USB on the phone) -> the key codes the Windows host understands (DOM `KeyboardEvent.code`
// names; the host drops any other). Special keys and modifiers always go as key presses. A letter, digit or punctuation key
// goes as a key press only inside a shortcut (Ctrl / Alt / Win held): without one it is typed through the text field, which is
// how Arabic and every other layout keep working.
import 'package:flutter/services.dart';

/// Special keys of a hardware keyboard.
final Map<LogicalKeyboardKey, String> kHardwareKeys = {
  LogicalKeyboardKey.enter: 'Enter',
  LogicalKeyboardKey.numpadEnter: 'Enter',
  LogicalKeyboardKey.backspace: 'Backspace',
  LogicalKeyboardKey.delete: 'Delete',
  LogicalKeyboardKey.escape: 'Escape',
  LogicalKeyboardKey.tab: 'Tab',
  LogicalKeyboardKey.arrowLeft: 'ArrowLeft',
  LogicalKeyboardKey.arrowRight: 'ArrowRight',
  LogicalKeyboardKey.arrowUp: 'ArrowUp',
  LogicalKeyboardKey.arrowDown: 'ArrowDown',
  LogicalKeyboardKey.home: 'Home',
  LogicalKeyboardKey.end: 'End',
  LogicalKeyboardKey.pageUp: 'PageUp',
  LogicalKeyboardKey.pageDown: 'PageDown',
  LogicalKeyboardKey.insert: 'Insert',
  LogicalKeyboardKey.printScreen: 'PrintScreen',
  LogicalKeyboardKey.contextMenu: 'ContextMenu',
  LogicalKeyboardKey.capsLock: 'CapsLock',
  LogicalKeyboardKey.numLock: 'NumLock',
  LogicalKeyboardKey.scrollLock: 'ScrollLock',
  LogicalKeyboardKey.f1: 'F1', LogicalKeyboardKey.f2: 'F2', LogicalKeyboardKey.f3: 'F3', LogicalKeyboardKey.f4: 'F4',
  LogicalKeyboardKey.f5: 'F5', LogicalKeyboardKey.f6: 'F6', LogicalKeyboardKey.f7: 'F7', LogicalKeyboardKey.f8: 'F8',
  LogicalKeyboardKey.f9: 'F9', LogicalKeyboardKey.f10: 'F10', LogicalKeyboardKey.f11: 'F11', LogicalKeyboardKey.f12: 'F12',
};

/// Modifier keys: forwarded as they are pressed and released, so a shortcut keeps its meaning on the other PC.
final Map<LogicalKeyboardKey, String> kHardwareModifiers = {
  LogicalKeyboardKey.controlLeft: 'ControlLeft',
  LogicalKeyboardKey.controlRight: 'ControlRight',
  LogicalKeyboardKey.altLeft: 'AltLeft',
  LogicalKeyboardKey.altRight: 'AltRight',
  LogicalKeyboardKey.shiftLeft: 'ShiftLeft',
  LogicalKeyboardKey.shiftRight: 'ShiftRight',
  LogicalKeyboardKey.metaLeft: 'MetaLeft',
  LogicalKeyboardKey.metaRight: 'MetaRight',
};

/// Letters, digits and punctuation by their PHYSICAL place (layout independent: Ctrl+C is the same key on an Arabic layout).
final Map<PhysicalKeyboardKey, String> kPhysicalCodes = {
  PhysicalKeyboardKey.keyA: 'KeyA', PhysicalKeyboardKey.keyB: 'KeyB', PhysicalKeyboardKey.keyC: 'KeyC',
  PhysicalKeyboardKey.keyD: 'KeyD', PhysicalKeyboardKey.keyE: 'KeyE', PhysicalKeyboardKey.keyF: 'KeyF',
  PhysicalKeyboardKey.keyG: 'KeyG', PhysicalKeyboardKey.keyH: 'KeyH', PhysicalKeyboardKey.keyI: 'KeyI',
  PhysicalKeyboardKey.keyJ: 'KeyJ', PhysicalKeyboardKey.keyK: 'KeyK', PhysicalKeyboardKey.keyL: 'KeyL',
  PhysicalKeyboardKey.keyM: 'KeyM', PhysicalKeyboardKey.keyN: 'KeyN', PhysicalKeyboardKey.keyO: 'KeyO',
  PhysicalKeyboardKey.keyP: 'KeyP', PhysicalKeyboardKey.keyQ: 'KeyQ', PhysicalKeyboardKey.keyR: 'KeyR',
  PhysicalKeyboardKey.keyS: 'KeyS', PhysicalKeyboardKey.keyT: 'KeyT', PhysicalKeyboardKey.keyU: 'KeyU',
  PhysicalKeyboardKey.keyV: 'KeyV', PhysicalKeyboardKey.keyW: 'KeyW', PhysicalKeyboardKey.keyX: 'KeyX',
  PhysicalKeyboardKey.keyY: 'KeyY', PhysicalKeyboardKey.keyZ: 'KeyZ',
  PhysicalKeyboardKey.digit0: 'Digit0', PhysicalKeyboardKey.digit1: 'Digit1', PhysicalKeyboardKey.digit2: 'Digit2',
  PhysicalKeyboardKey.digit3: 'Digit3', PhysicalKeyboardKey.digit4: 'Digit4', PhysicalKeyboardKey.digit5: 'Digit5',
  PhysicalKeyboardKey.digit6: 'Digit6', PhysicalKeyboardKey.digit7: 'Digit7', PhysicalKeyboardKey.digit8: 'Digit8',
  PhysicalKeyboardKey.digit9: 'Digit9',
  PhysicalKeyboardKey.space: 'Space', PhysicalKeyboardKey.minus: 'Minus', PhysicalKeyboardKey.equal: 'Equal',
  PhysicalKeyboardKey.bracketLeft: 'BracketLeft', PhysicalKeyboardKey.bracketRight: 'BracketRight',
  PhysicalKeyboardKey.backslash: 'Backslash', PhysicalKeyboardKey.semicolon: 'Semicolon',
  PhysicalKeyboardKey.quote: 'Quote', PhysicalKeyboardKey.backquote: 'Backquote',
  PhysicalKeyboardKey.comma: 'Comma', PhysicalKeyboardKey.period: 'Period', PhysicalKeyboardKey.slash: 'Slash',
};

/// The code to send for this key event, or null to leave it to the text field. [chord]: Ctrl, Alt or Win is held.
String? hardwareCode(PhysicalKeyboardKey physical, LogicalKeyboardKey logical, {required bool chord}) {
  final mod = kHardwareModifiers[logical];
  if (mod != null) return mod;
  final special = kHardwareKeys[logical];
  if (special != null) return special;
  return chord ? kPhysicalCodes[physical] : null;
}
