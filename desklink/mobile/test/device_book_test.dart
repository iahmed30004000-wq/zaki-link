// The device list: favourites stay, recents are the newest few, nothing but a number and a name is stored.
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

  test('favourites are separate, stay however many recents come, and can be removed', () {
    final b = book();
    b.touch('111111111', 'a');
    b.setFavorite('111111111', true);
    for (var i = 0; i < kRecentMax + 5; i++) {
      b.touch('${200000000 + i}', 'x$i');
    }
    expect(b.favorites.map((e) => e.id), ['111111111']);
    expect(b.recents.length, kRecentMax);
    expect(
      b.recents.first.id,
      '${200000000 + kRecentMax + 4}',
      reason: 'newest first',
    );
    expect(
      b.ids.length,
      kRecentMax + 1,
      reason: 'older recents are forgotten: the stored list cannot grow without end',
    );
    b.setFavorite('111111111', false);
    expect(b.favorites, isEmpty);
    b.remove('111111111');
    expect(b.find('111111111'), isNull);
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
}
