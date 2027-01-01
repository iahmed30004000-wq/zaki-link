// The device list: favourites stay, recents are the newest few, nothing but a number and a name is stored.
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/config/defaults.dart';
import 'package:zaki_link_mobile/core/device_book.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/ui/screen_view.dart';

void main() {
  late SharedPreferences prefs;
  var clock = DateTime(2026, 6, 12, 8);
  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    prefs = await SharedPreferences.getInstance();
    clock = DateTime(2026, 6, 12, 8);
  });
  DeviceBook book() => DeviceBook(
    prefs,
    now: () => clock = clock.add(const Duration(minutes: 1)),
  );

  test('a session adds the device, newest first; a name is kept and an empty one does not erase it', () {
    final b = book();
    b.touch('111111111', 'مكتب');
    b.touch('222222222', '');
    expect(b.recents.map((e) => e.id), ['222222222', '111111111']);
    b.touch('111111111', '');
    expect(b.recents.map((e) => e.id), ['111111111', '222222222']);
    expect(b.find('111111111')!.name, 'مكتب');
    b.touch('111111111', 'جديد');
    expect(b.find('111111111')!.name, 'جديد');
  });

  test('favourites are separate and can be removed; every other device stays too, up to the book limit, the oldest one going first', () {
    final b = book();
    b.touch('111111111', 'a');
    b.setFavorite('111111111', true);
    for (var i = 0; i < kDeviceBookMax + 5; i++) {
      b.touch('${200000000 + i}', 'x$i');
    }
    expect(b.favorites.map((e) => e.id), ['111111111']);
    expect(b.recents.length, kDeviceBookMax, reason: 'up to the limit, not the few it used to keep');
    expect(b.recents.first.id, '${200000000 + kDeviceBookMax + 4}', reason: 'newest first');
    expect(b.find('200000000'), isNull, reason: 'the oldest went when the limit was passed');
    expect(b.find('${200000000 + 6}'), isNotNull, reason: 'a device connected to a while ago is still here');
    expect(b.ids.length, kDeviceBookMax + 1, reason: 'the favourite plus the limit: the stored list cannot grow without end');
    b.setFavorite('111111111', false);
    expect(b.favorites, isEmpty);
    b.remove('111111111');
    expect(b.find('111111111'), isNull);
  });

  test('«do not keep this device\'s password» is remembered per device and survives a restart', () async {
    final b = book();
    b.touch('111111111', 'a');
    b.touch('222222222', 'b');
    expect(b.find('111111111')!.noPassword, isFalse, reason: 'the default: the box is ticked');
    b.setKeepPassword('111111111', false);
    expect(b.find('111111111')!.noPassword, isTrue);
    expect(b.find('222222222')!.noPassword, isFalse, reason: 'only that device');
    b.setKeepPassword('999999999', false); // unknown: nothing is invented
    expect(b.find('999999999'), isNull);
    await Future<void>.delayed(const Duration(milliseconds: 20)); // saving is asynchronous
    final again = DeviceBook(prefs, now: () => clock);
    expect(again.find('111111111')!.noPassword, isTrue);
    expect(again.find('222222222')!.noPassword, isFalse);
    again.setKeepPassword('111111111', true);
    expect(again.find('111111111')!.noPassword, isFalse);
  });

  test('it survives a restart; garbage in storage is ignored; ids must be 9 digits', () async {
    final b = book();
    b.touch('333333333', 'ثلاثة');
    b.setFavorite('333333333', true);
    final again = DeviceBook(prefs);
    expect(again.favorites.single.name, 'ثلاثة');
    b.touch('abc', 'bad');
    b.touch('12345', 'bad');
    expect(b.ids, ['333333333']);
    SharedPreferences.setMockInitialValues({'devices': '{not json'});
    expect(DeviceBook(await SharedPreferences.getInstance()).isEmpty, isTrue);
    SharedPreferences.setMockInitialValues({
      'devices':
          '[{"id":"444444444","name":"${'n' * 500}"},{"id":"x"},5,{"id":"444444444"}]',
    });
    final c = DeviceBook(await SharedPreferences.getInstance());
    expect(c.ids, ['444444444'], reason: 'bad entries and duplicates dropped');
    expect(c.find('444444444')!.name.length, kDeviceNameMax);
  });

  test('no password is ever stored in the list; passwords are per device in the secret store', () async {
    final b = book();
    b.touch('555555555', 'x');
    expect(prefs.getString('devices'), isNot(contains('pass')));
    final secrets = MemorySecretStore();
    final ids = IdentityStore(secrets);
    await ids.savePassword('555555555', 'ABCD1234');
    await ids.savePassword('666666666', 'ZZZZ9999');
    expect(await ids.passwordFor('555555555'), 'ABCD1234');
    expect(await ids.passwordFor('666666666'), 'ZZZZ9999');
    await ids.forgetPassword('555555555');
    expect(await ids.passwordFor('555555555'), isNull);
    expect(
      await ids.passwordFor('666666666'),
      'ZZZZ9999',
      reason: 'only that device',
    );
  });

  test('new settings: ranges, choices and defaults', () async {
    SharedPreferences.setMockInitialValues({
      'accel': 99.0,
      'menu_anim_ms': 99999,
      'orientation': 'sideways',
      'menu_side': 'top',
      'menu_style': 'ribbon',
      'menu_button_y': 7.5,
      'fit': 'huge',
    });
    final s = AppSettings(await SharedPreferences.getInstance());
    expect(s.acceleration, kMaxAccel);
    expect(s.menuAnimMs, kMaxMenuAnimMs);
    expect(s.orientation, kDefaultOrientation);
    expect(s.menuSide, kDefaultMenuSide);
    expect(s.menuStyle, kDefaultMenuStyle);
    expect(s.menuButtonY, 1.0, reason: 'a stored place off the screen is brought back inside');
    expect(kDefaultMenuStyle, 'button', reason: 'the floating button is the default');
    expect(s.fit, kDefaultFit);
    expect(s.clipboardSync, kDefaultClipboardSync);
    expect(s.autoQuality, kDefaultAutoQuality);
    s.update((x) {
      x.acceleration = -3;
      x.orientation = 'landscape';
      x.clipboardSync = false;
    });
    expect(s.acceleration, kMinAccel);
    await Future<void>.delayed(
      const Duration(milliseconds: 50),
    ); // saving is asynchronous
    final back = AppSettings(await SharedPreferences.getInstance());
    expect(back.orientation, 'landscape');
    expect(back.clipboardSync, isFalse);
    s.resetToDefaults();
    expect(s.orientation, kDefaultOrientation);
    expect(s.clipboardSync, kDefaultClipboardSync);
    expect(s.acceleration, kAccel.acceleration);
    expect(s.gestureConfig.accel, kAccel.acceleration);
  });

  test('the High quality preset: the highest the PC accepts, above Balanced in every number, kept and validated', () async {
    final high = kQualityPresets['high']!;
    final bal = kQualityPresets['balanced']!;
    expect(kQualityChoices, ['speed', 'balanced', 'high', 'custom']);
    expect(high.fps, greaterThan(bal.fps));
    expect(high.quality, greaterThan(bal.quality));
    expect(high.scale, greaterThan(bal.scale));
    // what the PC accepts is read from its own code (onCtrl in app/ui/app.js): High must not ask for more than that,
    // and it must be the most it takes for the picture (JPEG quality and size), so nothing is left on the table
    final host = File('../app/ui/app.js').readAsStringSync();
    List<num> range(String field) {
      final m = RegExp('$field: num\\(m\\.$field, ([\\d.]+), ([\\d.]+)\\)').firstMatch(host);
      expect(m, isNotNull, reason: 'the PC clamps $field in onCtrl');
      return [num.parse(m!.group(1)!), num.parse(m.group(2)!)];
    }
    final fps = range('fps'), quality = range('quality'), scale = range('scale');
    expect(high.fps, inInclusiveRange(fps[0], fps[1]));
    expect(high.quality, quality[1], reason: 'the best JPEG the PC takes');
    expect(high.scale, scale[1], reason: 'the full screen size');
    expect(high.fps, lessThanOrEqualTo(kMaxFps), reason: 'within the rate Settings lets the person choose');
    // the choice is kept; an unknown stored value falls back
    SharedPreferences.setMockInitialValues({});
    final p = await SharedPreferences.getInstance();
    final s = AppSettings(p);
    s.update((x) => x.quality = 'high');
    expect(s.qualityNumbers.quality, high.quality);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(AppSettings(p).quality, 'high');
    s.update((x) => x.quality = 'ultra');
    expect(s.quality, 'speed');
    SharedPreferences.setMockInitialValues({'quality': 'ultra'});
    expect(AppSettings(await SharedPreferences.getInstance()).quality, 'speed');
  });

  test('pointer size: the drawn arrow scales with the setting, the setting is limited, kept and reset to the default', () async {
    // geometry: the standard arrow is 15 x 24 px with its tip at the point; size scales it from the tip
    final one = pointerPath(const Offset(100, 50), 1).getBounds();
    final two = pointerPath(const Offset(100, 50), 2).getBounds();
    expect(one.topLeft, const Offset(100, 50));
    expect(two.topLeft, const Offset(100, 50), reason: 'the tip stays where the pointer is');
    expect(two.width, closeTo(one.width * 2, 1e-9));
    expect(two.height, closeTo(one.height * 2, 1e-9));
    expect(pointerPath(Offset.zero, kMaxPointerSize).getBounds().height, greaterThan(one.height * 2));
    expect(pointerPath(Offset.zero, kMinPointerSize).getBounds().height, lessThan(one.height));
    // setting
    SharedPreferences.setMockInitialValues({'pointer_size': 99.0});
    final p = await SharedPreferences.getInstance();
    final s = AppSettings(p);
    expect(s.pointerSize, kMaxPointerSize, reason: 'a stored value out of range is brought back');
    s.update((x) => x.pointerSize = 1.5);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(AppSettings(p).pointerSize, 1.5);
    s.resetToDefaults();
    expect(s.pointerSize, kDefaultPointerSize);
    expect(kDefaultPointerSize, inInclusiveRange(kMinPointerSize, kMaxPointerSize));
  });

  test('pointer size: the default is clearly smaller than before (it was 1.0), the range goes lower, and a phone that never chose a size gets the new default once', () async {
    expect(kDefaultPointerSize, lessThanOrEqualTo(0.6), reason: 'clearly smaller than today (1.0)');
    expect(kMinPointerSize, lessThanOrEqualTo(0.2), reason: 'it can be made even smaller');
    // an install that stored the OLD default (1.0, never chosen on purpose) moves to the new default
    SharedPreferences.setMockInitialValues({'pointer_size': 1.0});
    final p = await SharedPreferences.getInstance();
    final s = AppSettings(p);
    expect(s.pointerSize, kDefaultPointerSize);
    // ... and a size chosen AFTER that is kept for good, even if it is 1.0 again
    s.update((x) => x.pointerSize = 1.0);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(AppSettings(p).pointerSize, 1.0, reason: 'the person chose it: it stays');
    // a size chosen before (not the old default) is never touched
    SharedPreferences.setMockInitialValues({'pointer_size': 1.5});
    expect(AppSettings(await SharedPreferences.getInstance()).pointerSize, 1.5);
    SharedPreferences.setMockInitialValues({'pointer_size': 0.3});
    expect(AppSettings(await SharedPreferences.getInstance()).pointerSize, closeTo(0.3, 1e-9));
    // a fresh install
    SharedPreferences.setMockInitialValues({});
    expect(AppSettings(await SharedPreferences.getInstance()).pointerSize, kDefaultPointerSize);
  });

  test('own name (alias): the PC reporting its name never overwrites it; empty returns to the PC\'s name; limited; old lists still load; save() makes a favourite', () async {
    final b = book();
    b.touch('111111111', 'DESKTOP-ABC');
    expect(b.find('111111111')!.title, 'DESKTOP-ABC', reason: 'no own name yet: the name the PC gave itself');
    b.setAlias('111111111', '  مكتب الإدارة  ');
    expect(b.find('111111111')!.alias, 'مكتب الإدارة', reason: 'trimmed');
    expect(b.find('111111111')!.title, 'مكتب الإدارة');
    b.touch('111111111', 'DESKTOP-NEW'); // the next session: the PC says its (new) name
    expect(b.find('111111111')!.name, 'DESKTOP-NEW');
    expect(b.find('111111111')!.title, 'مكتب الإدارة', reason: 'the own name is never written over');
    // it is kept on the phone
    await Future<void>.delayed(const Duration(milliseconds: 20));
    expect(DeviceBook(prefs).find('111111111')!.alias, 'مكتب الإدارة');
    // empty = back to the PC's own name
    b.setAlias('111111111', '   ');
    expect(b.find('111111111')!.title, 'DESKTOP-NEW');
    // limited, and an unknown device is not invented
    b.setAlias('111111111', 'x' * (kDeviceNameMax + 40));
    expect(b.find('111111111')!.alias.length, kDeviceNameMax);
    b.setAlias('999999999', 'ghost');
    expect(b.find('999999999'), isNull);
    // save(): favourite + own name in one step
    b.touch('222222222', '');
    b.save('222222222', alias: 'لابتوب أحمد');
    expect(b.find('222222222')!.favorite, isTrue);
    expect(b.find('222222222')!.title, 'لابتوب أحمد');
    b.save('222222222');
    expect(b.find('222222222')!.title, 'لابتوب أحمد', reason: 'saving again without a name keeps the name');
    // a list stored by the previous version (no alias field) loads
    SharedPreferences.setMockInitialValues({
      'devices': '[{"id":"333333333","name":"old","fav":true,"at":5}]',
    });
    final old = DeviceBook(await SharedPreferences.getInstance());
    expect(old.find('333333333')!.alias, '');
    expect(old.find('333333333')!.title, 'old');
  });
}
