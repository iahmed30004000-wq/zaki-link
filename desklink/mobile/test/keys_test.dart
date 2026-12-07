// Keys towards the other PC: a modifier pressed on its own, the keys the panel was missing, a hardware keyboard's shortcuts,
// and the check that every key code the phone can send is one the Windows host knows (it drops any other, silently).
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/hw_keys.dart';
import 'package:zaki_link_mobile/core/remote_keys.dart';
import 'package:zaki_link_mobile/ui/keys_panel.dart';
import 'package:zaki_link_mobile/ui/keyboard_catcher.dart';

void main() {
  RemoteKeys rig(List<String> out) => RemoteKeys(
    sendIn: (m) => out.add('${m['k']}:${m['code']}'),
    sendClip: (_) {},
    canSend: () => Object(),
    ensureDriver: () {},
  );

  test('a modifier can be pressed on its own (Win = the Start menu, Alt = the menu bar) and is not doubled by a sticky one', () {
    final out = <String>[];
    final k = rig(out);
    k.pressAlone('MetaLeft');
    expect(out, ['kd:MetaLeft', 'ku:MetaLeft']);
    out.clear();
    k.toggleMod('MetaLeft'); // armed as sticky, then pressed alone: still one press
    k.pressAlone('MetaLeft');
    expect(out, ['kd:MetaLeft', 'ku:MetaLeft']);
    expect(k.mods, isEmpty);
    out.clear();
    k.toggleMod('ControlLeft'); // another sticky modifier is still used (Ctrl+Win)
    k.pressAlone('MetaLeft');
    expect(out, ['kd:ControlLeft', 'kd:MetaLeft', 'ku:MetaLeft', 'ku:ControlLeft']);
  });

  test('hardware keyboard: shortcuts (Ctrl / Alt / Win + a key) go as key codes, plain letters stay with the text field, modifiers are forwarded', () {
    String? code(PhysicalKeyboardKey p, LogicalKeyboardKey l, {bool chord = false}) =>
        hardwareCode(p, l, chord: chord);
    expect(code(PhysicalKeyboardKey.keyC, LogicalKeyboardKey.keyC, chord: true), 'KeyC');
    expect(code(PhysicalKeyboardKey.keyC, LogicalKeyboardKey.keyC), isNull, reason: 'a plain letter is typed through the text field');
    expect(code(PhysicalKeyboardKey.keyC, LogicalKeyboardKey(0x0000000634), chord: true), 'KeyC', reason: 'an Arabic layout: the physical key counts');
    expect(code(PhysicalKeyboardKey.digit1, LogicalKeyboardKey.digit1, chord: true), 'Digit1');
    expect(code(PhysicalKeyboardKey.space, LogicalKeyboardKey.space, chord: true), 'Space');
    expect(code(PhysicalKeyboardKey.controlLeft, LogicalKeyboardKey.controlLeft), 'ControlLeft');
    expect(code(PhysicalKeyboardKey.altRight, LogicalKeyboardKey.altRight), 'AltRight');
    expect(code(PhysicalKeyboardKey.shiftLeft, LogicalKeyboardKey.shiftLeft), 'ShiftLeft');
    expect(code(PhysicalKeyboardKey.metaLeft, LogicalKeyboardKey.metaLeft), 'MetaLeft');
    expect(code(PhysicalKeyboardKey.insert, LogicalKeyboardKey.insert), 'Insert');
    expect(code(PhysicalKeyboardKey.printScreen, LogicalKeyboardKey.printScreen), 'PrintScreen');
    expect(code(PhysicalKeyboardKey.contextMenu, LogicalKeyboardKey.contextMenu), 'ContextMenu');
    expect(code(PhysicalKeyboardKey.capsLock, LogicalKeyboardKey.capsLock), 'CapsLock');
    expect(code(PhysicalKeyboardKey.numLock, LogicalKeyboardKey.numLock), 'NumLock');
    expect(code(PhysicalKeyboardKey.arrowLeft, LogicalKeyboardKey.arrowLeft), 'ArrowLeft', reason: 'what worked before still does');
  });

  test('every key code the phone can send is one the Windows host knows', () {
    final src = File('../app/helper/src/shared/input_event.rs').readAsStringSync();
    final start = src.indexOf('pub fn scancode');
    final end = src.indexOf('Some(r)', start);
    expect(start, greaterThan(0));
    final host = RegExp(r'"([A-Za-z0-9]+)"\s*=>').allMatches(src.substring(start, end)).map((m) => m[1]!).toSet();
    expect(host.length, greaterThan(80));
    final phone = <String>{
      ...kPanelKeyCodes,
      ...kHardwareKeys.values,
      ...kPhysicalCodes.values,
      ...kHardwareModifiers.values,
    };
    expect(phone.length, greaterThan(60));
    expect(phone.difference(host), isEmpty, reason: 'the host drops unknown codes without a word');
    for (final c in ['Insert', 'PrintScreen', 'Space', 'CapsLock', 'NumLock', 'ContextMenu']) {
      expect(phone, contains(c), reason: 'the panel offers $c');
    }
  });
}
