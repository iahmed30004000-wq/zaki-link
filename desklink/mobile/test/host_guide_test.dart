// The first-run guide for an APK install: the two Android protections in order, with Android's own words, and the buttons that open the
// right system pages. It only opens pages: nothing is switched on or skipped for the person.
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:zaki_link_mobile/core/host/host_controller.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/l10n/ar.dart';
import 'package:zaki_link_mobile/ui/host_guide.dart';

import 'support/fake_host_device.dart';

void main() {
  testWidgets('the guide: four steps in order, Android\'s words, and honest about who presses what', (tester) async {
    tester.view.physicalSize = const Size(1080, 14000);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    final dev = FakeHostDevice();
    final host = HostController(device: dev, identities: IdentityStore(MemorySecretStore()));
    await tester.pumpWidget(MaterialApp(home: HostGuidePage(host: host)));
    // Android's own labels, in the order the person meets them
    final order = [t('guide_sys_blocked'), t('guide_sys_install_anyway'), t('guide_sys_denied'), t('guide_sys_restricted'), t('guide_sys_service')];
    var last = -1.0;
    for (final w in order) {
      final f = find.text(w).first;
      expect(f, findsOneWidget, reason: w);
      final y = tester.getTopLeft(f).dy;
      expect(y, greaterThanOrEqualTo(last), reason: '$w comes after the one before it');
      last = y;
    }
    expect(find.text(t('guide_sys_more')), findsOneWidget);
    expect(find.byKey(const ValueKey('guide-honest')), findsOneWidget);
    // nothing was opened by merely looking
    expect(dev.calls, isNot(contains('openAppInfo')));
    expect(dev.calls, isNot(contains('openAccessibility')));
    await tester.tap(find.byKey(const ValueKey('guide-open-accessibility-1')));
    await tester.tap(find.byKey(const ValueKey('guide-open-appinfo')));
    await tester.tap(find.byKey(const ValueKey('guide-open-accessibility-2')));
    await tester.pump();
    expect(dev.calls.where((c) => c == 'openAccessibility'), hasLength(2));
    expect(dev.calls.where((c) => c == 'openAppInfo'), hasLength(1));
    host.dispose();
  });

  test('the guide\'s texts exist and say the steps in the order the owner asked: more details -> install anyway -> restricted settings -> accessibility', () {
    expect(t('guide_s1_body'), contains(t('guide_sys_more')));
    expect(t('guide_s1_body').indexOf(t('guide_sys_more')), lessThan(t('guide_s1_body').indexOf(t('guide_sys_install_anyway'))));
    expect(t('guide_s3_body'), contains(t('guide_sys_restricted')));
    expect(t('host_restricted_body'), contains(t('guide_sys_restricted')));
    expect(t('err_timeout_silent'), isNot(equals(t('err_timeout_ask'))));
    expect(t('err_host_off'), isNotEmpty);
    expect(t('err_no_answer'), isNotEmpty);
  });
}
