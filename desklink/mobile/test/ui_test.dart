// The screens, driven like a person would (typing, tapping), against a stand-in relay + PC (no network, nothing real).
// Also writes screenshots (build/screens, or $SCREENS_DIR) so the screens can be reviewed without a phone.
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/app.dart';
import 'package:zaki_link_mobile/config/defaults.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/key_diff.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';
import 'package:zaki_link_mobile/l10n/ar.dart';
import 'package:zaki_link_mobile/ui/screen_view.dart';

import 'support/fake_socket.dart';
import 'support/screens.dart';

void main() {
  final boundary = GlobalKey();
  String? font;
  late FakePc pc;
  late FakeRelaySocket socket;
  late ViewerController c;
  late AppSettings settings;
  late MemorySecretStore secrets;
  final awake = <bool>[];

  setUpAll(() async {
    font = await loadTestFont();
  });

  Future<void> boot(WidgetTester tester, {Map<String, Object> prefs = const {}, bool control = true}) async {
    tester.view.physicalSize = const Size(1080, 2200);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    SharedPreferences.setMockInitialValues({...prefs});
    final p = await SharedPreferences.getInstance();
    settings = AppSettings(p);
    secrets = MemorySecretStore();
    pc = FakePc(control: control, picture: desktopJpeg());
    awake.clear();
    c = ViewerController(
      settings: settings,
      identities: IdentityStore(secrets),
      prefs: p,
      connector: (url) async => socket = FakeRelaySocket(pc),
      pasteDelay: const Duration(milliseconds: 10),
      updateRetryEvery: const Duration(milliseconds: 50),
    );
    addTearDown(c.dispose);
    await tester.pumpWidget(RepaintBoundary(
      key: boundary,
      child: ZakiApp(controller: c, fontFamily: font, keepAwake: (on) async => awake.add(on)),
    ));
    await c.start();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  Future<void> settle(WidgetTester tester, [int ms = 120]) async {
    await tester.runAsync(() => Future<void>.delayed(Duration(milliseconds: ms)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  Future<void> enterSession(WidgetTester tester) async {
    await tester.enterText(find.byKey(const ValueKey('in-id')), '555000111');
    await tester.enterText(find.byKey(const ValueKey('in-pw')), 'abcd 1234');
    await tester.tap(find.byKey(const ValueKey('btn-connect')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(milliseconds: 50));
    await settle(tester, 250); // the picture is decoded by the engine
  }

  List<Map<String, dynamic>> inputs(String k) => pc.received.where((m) => m['t'] == 'input' && m['k'] == k).toList();

  testWidgets('connect page: Arabic, right-to-left, shows the relay state and the phone number', (tester) async {
    await boot(tester);
    expect(find.text(t('app_name')), findsOneWidget);
    expect(find.text(t('connect_hint')), findsOneWidget);
    expect(find.text(t('connect')), findsOneWidget);
    expect(find.text(t('server_on')), findsOneWidget);
    expect(find.byKey(const ValueKey('my-id')), findsOneWidget);
    expect(Directionality.of(tester.element(find.byKey(const ValueKey('in-id')))), TextDirection.rtl);
    expect(find.textContaining(fmtId(c.me.id)), findsOneWidget);
    await shot(tester, boundary, '01-connect');
  });

  testWidgets('the id field formats as the person types and keeps 9 digits', (tester) async {
    await boot(tester);
    await tester.enterText(find.byKey(const ValueKey('in-id')), '1234567890123');
    expect(tester.widget<TextField>(find.byKey(const ValueKey('in-id'))).controller!.text, '123 456 789');
  });

  testWidgets('bad input is explained in Arabic before anything is sent', (tester) async {
    await boot(tester);
    await tester.enterText(find.byKey(const ValueKey('in-id')), '12345');
    await tester.tap(find.byKey(const ValueKey('btn-connect')));
    await tester.pump();
    expect(find.text(t('err_invalid_id')), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('in-id')), '555000111');
    await tester.tap(find.byKey(const ValueKey('btn-connect')));
    await tester.pump();
    expect(find.text(t('err_no_password')), findsOneWidget);
    expect(pc.received.where((m) => m['t'] == 'connect'), isEmpty);
  });

  testWidgets('a wrong password: the host rejects, the page says so', (tester) async {
    await boot(tester);
    await tester.enterText(find.byKey(const ValueKey('in-id')), '555000111');
    await tester.enterText(find.byKey(const ValueKey('in-pw')), 'WRONG');
    await tester.tap(find.byKey(const ValueKey('btn-connect')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.text(t('err_bad_password')), findsOneWidget);
    expect(find.byKey(const ValueKey('btn-connect')), findsOneWidget);
    await shot(tester, boundary, '02-connect-error');
  });

  testWidgets('connect -> session: picture shown, quality sent, screen kept on, pointer drawn', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(c.sess, isNotNull);
    expect(find.byKey(const ValueKey('b-end')), findsOneWidget);
    expect(c.frame, isNotNull, reason: 'the picture arrived and was decoded');
    expect(awake, [true], reason: 'screen stays on during the session (setting is on by default)');
    final cfg = pc.received.firstWhere((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect((cfg['fps'], cfg['quality'], cfg['scale']), (15, 40, 0.5));
    await shot(tester, boundary, '03-session');
  });

  testWidgets('session: tapping the picture clicks on the PC; two fingers scroll; the top bar buttons work', (tester) async {
    await boot(tester);
    await enterSession(tester);
    final screen = find.byType(ScreenView);
    final center = tester.getCenter(screen);
    final g = await tester.startGesture(center);
    await tester.pump(const Duration(milliseconds: 60));
    await g.up();
    await tester.pump(const Duration(milliseconds: 80));
    expect(inputs('md').single['b'], 0);
    expect(inputs('mu'), hasLength(1));
    // the touch mode button switches to direct mode and says so
    await tester.tap(find.byKey(const ValueKey('b-mode')));
    await tester.pump();
    expect(settings.directTouch, isTrue);
    expect(c.gestures.mode.name, 'direct');
    await tester.tap(find.byKey(const ValueKey('b-mode')));
    await tester.pump();
    expect(settings.directTouch, isFalse);
    // quality button cycles and the PC gets the new numbers
    pc.received.clear();
    await tester.tap(find.byKey(const ValueKey('b-quality')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 40));
    final cfg = pc.received.lastWhere((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect((cfg['fps'], cfg['quality']), (24, 55));
    // language switch
    await tester.tap(find.byKey(const ValueKey('b-lang')));
    await tester.pump();
    expect(inputs('lang'), hasLength(1));
  });

  testWidgets('special keys panel: sticky Ctrl + C, arrows, F-keys', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await tester.tap(find.byKey(const ValueKey('b-keys')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text(t('k_ctrl')), findsOneWidget);
    await shot(tester, boundary, '04-special-keys');
    await tester.tap(find.byKey(const ValueKey('mod-ControlLeft')));
    await tester.pump();
    expect(c.keys.mods, {'ControlLeft'});
    await tester.tap(find.text(t('k_copy')));
    await tester.pump();
    final seq = pc.received.where((m) => m['t'] == 'input').map((m) => '${m['k']}:${m['code']}').toList();
    expect(seq.where((x) => x != 'mm:null'), containsAllInOrder(['kd:ControlLeft', 'kd:KeyC', 'ku:KeyC', 'ku:ControlLeft']));
    expect(c.keys.mods, isEmpty);
    await tester.tap(find.text('↑'));
    await tester.pump();
    expect(pc.received.any((m) => m['t'] == 'input' && m['code'] == 'ArrowUp' && m['k'] == 'kd'), isTrue);
  });

  testWidgets('send-text panel: Arabic text goes to the PC clipboard and is pasted with Ctrl+V', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await tester.tap(find.byKey(const ValueKey('b-text')));
    await tester.pump();
    await tester.enterText(find.byKey(const ValueKey('paste-box')), 'مرحبا بالعالم');
    await tester.pump();
    await shot(tester, boundary, '05-send-text');
    await tester.tap(find.byKey(const ValueKey('paste-send')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(milliseconds: 50));
    expect(pc.received.where((m) => m['t'] == 'clip').single['text'], 'مرحبا بالعالم');
    expect(inputs('kd').map((m) => m['code']), containsAll(['ControlLeft', 'KeyV']));
    expect(find.text(t('paste_sent')), findsOneWidget);
  });

  testWidgets('on-screen keyboard: English letters, Backspace, Enter and Arabic reach the PC as keys / clipboard', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await tester.tap(find.byKey(const ValueKey('b-kb')));
    await tester.pump();
    final field = find.byKey(const ValueKey('kb-catcher'));
    String codes() => pc.received.where((m) => m['t'] == 'input' && (m['k'] == 'kd')).map((m) => m['code']).join(',');
    await tester.enterText(field, '${kSentinel}h');
    await tester.pump();
    expect(codes(), 'KeyH');
    await tester.enterText(field, '${kSentinel}H!');
    await tester.pump();
    expect(codes().endsWith('ShiftLeft,KeyH,ShiftLeft,Digit1'), isTrue, reason: codes());
    pc.received.clear();
    await tester.enterText(field, kSentinel.substring(1)); // one character fewer = Backspace
    await tester.pump();
    expect(codes(), 'Backspace');
    pc.received.clear();
    await tester.enterText(field, '$kSentinel\n');
    await tester.pump();
    expect(codes(), 'Enter');
    pc.received.clear();
    await tester.enterText(field, '$kSentinelس');
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 60));
    expect(pc.received.where((m) => m['t'] == 'clip').single['text'], 'س');
    expect(inputs('kd').map((m) => m['code']), containsAll(['ControlLeft', 'KeyV']));
    expect(find.text(t('arabic_hint')), findsOneWidget, reason: 'told once what Arabic typing needs');
  });

  testWidgets('a view-only PC: no keyboard / keys buttons, a notice, and a tap sends nothing', (tester) async {
    await boot(tester, control: false);
    await enterSession(tester);
    expect(find.byKey(const ValueKey('b-kb')), findsNothing);
    expect(find.byKey(const ValueKey('b-keys')), findsNothing);
    expect(find.text(t('view_only_note')), findsOneWidget);
    final g = await tester.startGesture(tester.getCenter(find.byType(ScreenView)));
    await tester.pump(const Duration(milliseconds: 40));
    await g.up();
    await tester.pump(const Duration(milliseconds: 80));
    expect(pc.received.where((m) => m['t'] == 'input'), isEmpty);
    await shot(tester, boundary, '06-view-only');
  });

  testWidgets('the PC is on its lock screen: the picture is hidden behind a notice', (tester) async {
    await boot(tester);
    await enterSession(tester);
    socket.fromPc({'t': 'desk', 'state': 'secure'});
    await tester.pump();
    expect(find.text(t('desk_protected')), findsOneWidget);
    socket.fromPc({'t': 'desk', 'state': 'user'});
    await tester.pump();
    expect(find.text(t('desk_protected')), findsNothing);
  });

  testWidgets('disconnect button ends the session and returns to the connect page', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await tester.tap(find.byKey(const ValueKey('b-end')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(c.sess, isNull);
    expect(find.byKey(const ValueKey('btn-connect')), findsOneWidget);
    expect(pc.received.any((m) => m['t'] == 'bye' && m['reason'] == 'closed'), isTrue);
    expect(awake.last, isFalse, reason: 'the screen may sleep again');
  });

  testWidgets('settings: every control changes the stored value; defaults come back with one button', (tester) async {
    await boot(tester);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    expect(find.text(t('s_server_addr')), findsOneWidget);
    expect(find.byKey(const ValueKey('quality-numbers')), findsOneWidget);
    await shot(tester, boundary, '07-settings');
    // server address: validated, normalised
    await tester.enterText(find.byKey(const ValueKey('s-server')), 'my.relay.example');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(settings.server, 'wss://my.relay.example');
    await tester.enterText(find.byKey(const ValueKey('s-server')), 'not a url');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(find.text(t('s_server_bad')), findsOneWidget);
    expect(settings.server, 'wss://my.relay.example', reason: 'the bad one was not stored');
    // quality: custom shows the three sliders
    await tester.tap(find.text(t('q_custom')));
    await tester.pumpAndSettle();
    expect(settings.quality, 'custom');
    expect(find.byKey(const ValueKey('s-fps')), findsOneWidget);
    await tester.drag(find.byKey(const ValueKey('s-fps')), const Offset(-120, 0));
    await tester.pump();
    expect(settings.customFps, isNot(kCustomQualityStart.fps));
    await shot(tester, boundary, '08-settings-custom');
    // switches
    await tester.scrollUntilVisible(find.byKey(const ValueKey('s-direct')), 300, scrollable: find.byType(Scrollable).first);
    await tester.tap(find.byKey(const ValueKey('s-direct')));
    await tester.pump();
    expect(settings.directTouch, isTrue);
    await tester.tap(find.byKey(const ValueKey('s-invert')));
    await tester.pump();
    expect(settings.invertScroll, isTrue);
    await tester.scrollUntilVisible(find.byKey(const ValueKey('s-remember')), 300, scrollable: find.byType(Scrollable).first);
    expect(settings.rememberPassword, isFalse, reason: 'the password is not kept unless asked');
    await tester.tap(find.byKey(const ValueKey('s-remember')));
    await tester.pump();
    expect(settings.rememberPassword, isTrue);
    // back to the defaults
    await tester.scrollUntilVisible(find.byKey(const ValueKey('s-reset')), 300, scrollable: find.byType(Scrollable).first);
    await shot(tester, boundary, '09-settings-bottom');
    await tester.tap(find.byKey(const ValueKey('s-reset')));
    await tester.pumpAndSettle();
    await tester.tap(find.text(t('yes')));
    await tester.pumpAndSettle();
    expect(settings.server, kDefaultServer);
    expect(settings.quality, 'speed');
    expect(settings.directTouch, kDefaultDirectTouch);
    expect(settings.invertScroll, kDefaultInvertScroll);
    expect(settings.rememberPassword, kDefaultRememberPassword);
    expect(settings.customFps, kCustomQualityStart.fps);
  });

  testWidgets('settings survive a restart of the app (stored values are read back and clamped)', (tester) async {
    SharedPreferences.setMockInitialValues({'server': 'wss://other.example:8443', 'quality': 'custom', 'custom_fps': 999, 'sens': 0.01, 'direct': true, 'last_id': '555000111', 'bogus': 'x'});
    final s = AppSettings(await SharedPreferences.getInstance());
    expect(s.server, 'wss://other.example:8443');
    expect(s.quality, 'custom');
    expect(s.customFps, kMaxFps, reason: 'clamped to the allowed range');
    expect(s.sensitivity, kMinSensitivity);
    expect(s.directTouch, isTrue);
    expect(s.lastDeviceId, '555000111');
    expect(s.qualityNumbers.fps, kMaxFps);
    SharedPreferences.setMockInitialValues({'server': 'javascript:alert(1)', 'quality': 'hacked', 'last_id': 'abc'});
    final b = AppSettings(await SharedPreferences.getInstance());
    expect(b.server, kDefaultServer);
    expect(b.quality, 'speed');
    expect(b.lastDeviceId, '');
  });

  testWidgets('the password is only remembered when the person turned that on, and "forget" removes it', (tester) async {
    await boot(tester, prefs: {'remember_pw': true});
    await enterSession(tester);
    expect(await c.identities.passwordFor('555000111'), 'ABCD1234');
    await tester.tap(find.byKey(const ValueKey('b-end')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(tester.widget<TextField>(find.byKey(const ValueKey('in-id'))).controller!.text, '555 000 111');
    await c.forgetSaved();
    expect(await c.identities.passwordFor('555000111'), isNull);
    expect(settings.lastDeviceId, '');
  });

  testWidgets('without "remember password" nothing of the password is stored anywhere', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(secrets.data.keys.toSet(), {'relay_id', 'relay_key'});
    expect(secrets.data.values.any((v) => v.contains('ABCD')), isFalse);
    final p = await SharedPreferences.getInstance();
    expect(p.getKeys().any((k) => '${p.get(k)}'.contains('ABCD')), isFalse);
  });

  test('every text key used in the code exists in the one Arabic file, and no Arabic sits anywhere else', () {
    final used = <String>{};
    final arabic = RegExp(r'[؀-ۿ]');
    for (final f in Directory('lib').listSync(recursive: true).whereType<File>().where((f) => f.path.endsWith('.dart'))) {
      if (f.path.endsWith('l10n/ar.dart')) continue;
      final src = f.readAsStringSync().replaceAll(RegExp(r'//[^\n]*'), ''); // comments may quote Arabic; code may not
      for (final m in RegExp(r"""\bt\('([a-z0-9_]+)'""").allMatches(src)) {
        used.add(m[1]!);
      }
      for (final m in RegExp(r"""'((?:k_|q_|s_|err_|ended_|mode_)[a-z0-9_]+)'""").allMatches(src)) {
        used.add(m[1]!);
      }
      expect(arabic.hasMatch(src), isFalse, reason: '${f.path} has an Arabic literal: it belongs in l10n/ar.dart');
    }
    final missing = used.where((k) => !kAr.containsKey(k)).toList();
    expect(missing, isEmpty, reason: 'keys without a text: $missing');
    expect(used.length, greaterThan(40));
  });

  test('the version shown in About equals the version in pubspec.yaml', () {
    final line = File('pubspec.yaml').readAsLinesSync().firstWhere((l) => l.startsWith('version:'));
    expect(line.split(':')[1].trim().split('+')[0], kAppVersion);
  });

  test('settings ranges are sane (the host clamps the same way)', () {
    expect(kMinFps, lessThan(kMaxFps));
    expect(kQualityPresets.values.every((p) => p.fps >= kMinFps && p.fps <= kMaxFps && p.quality >= kMinJpegQuality && p.quality <= kMaxJpegQuality), isTrue);
    expect(ui.Size.zero, ui.Size.zero);
  });
}
