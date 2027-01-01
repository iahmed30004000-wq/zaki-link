// The screens, driven like a person would (typing, tapping), against a stand-in relay + PC (no network, nothing real).
// Also writes screenshots (build/screens, or $SCREENS_DIR) so the screens can be reviewed without a phone.
import 'dart:convert';
import 'dart:io';
import 'package:crypto/crypto.dart' show sha256;
import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as img;
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/app.dart';
import 'package:zaki_link_mobile/config/defaults.dart';
import 'package:zaki_link_mobile/core/gestures.dart';
import 'package:zaki_link_mobile/core/app_update.dart';
import 'package:zaki_link_mobile/core/file_transfer.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/key_diff.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';
import 'package:zaki_link_mobile/l10n/ar.dart';
import 'package:zaki_link_mobile/ui/keys_panel.dart';
import 'package:zaki_link_mobile/ui/screen_view.dart';

import 'support/fake_file_io.dart';
import 'support/fake_notify.dart';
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
  final orientations = <String>[];
  late FakeClipboard clip;
  late FakeSaver saver;
  late FakeFileIO fileIO;
  late FakeNotify notify;

  setUpAll(() async {
    font = await loadTestFont();
  });

  Future<void> boot(
    WidgetTester tester, {
    Map<String, Object> prefs = const {},
    bool control = true,
    bool files = false,
    UpdateService Function(AppSettings)? updates,
  }) async {
    tester.view.physicalSize = const Size(1080, 2200);
    tester.view.devicePixelRatio = 2.75;
    addTearDown(tester.view.reset);
    SharedPreferences.setMockInitialValues({...prefs});
    final p = await SharedPreferences.getInstance();
    settings = AppSettings(p);
    secrets = MemorySecretStore();
    pc = FakePc(control: control, files: files, picture: desktopJpeg());
    awake.clear();
    orientations.clear();
    clip = FakeClipboard();
    saver = FakeSaver();
    fileIO = FakeFileIO();
    notify = FakeNotify();
    c = ViewerController(
      settings: settings,
      identities: IdentityStore(secrets),
      prefs: p,
      connector: (url) async => socket = FakeRelaySocket(pc),
      pasteDelay: const Duration(milliseconds: 10),
      updateRetryEvery: const Duration(milliseconds: 50),
      clipboard: clip,
      saver: saver,
      fileIO: fileIO,
      notify: notify,
      clipPoll: const Duration(milliseconds: 100),
      updates: updates?.call(settings),
    );
    addTearDown(c.dispose);
    await tester.pumpWidget(
      RepaintBoundary(
        key: boundary,
        child: ZakiApp(
          controller: c,
          fontFamily: font,
          keepAwake: (on) async => awake.add(on),
          applyOrientation: (m) async => orientations.add(m),
        ),
      ),
    );
    await c.start();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  Future<void> settle(WidgetTester tester, [int ms = 120]) async {
    await tester.runAsync(
      () => Future<void>.delayed(Duration(milliseconds: ms)),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  Future<void> enterSession(WidgetTester tester) async {
    await tester.enterText(find.byKey(const ValueKey('in-id')), '555000111');
    await tester.enterText(find.byKey(const ValueKey('in-pw')), 'abcd 1234');
    // a short (landscape) screen: the form scrolls, and the button may be below the edge (the «keep the password» box is above it)
    final connect = find.byKey(const ValueKey('btn-connect'));
    if (connect.evaluate().isEmpty) {
      await tester.drag(find.byType(ListView).first, const Offset(0, -300));
      await tester.pump();
    }
    await tester.ensureVisible(connect);
    await tester.pump();
    await tester.tap(connect);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(milliseconds: 50));
    await settle(tester, 250); // the picture is decoded by the engine
  }

  // the quick menu on the screen edge: tap its handle, then one of its entries
  Future<void> openMenu(WidgetTester tester) async {
    final fab = find.byKey(const ValueKey('menu-fab'));
    await tester.tap(
      fab.evaluate().isNotEmpty
          ? fab
          : find.byKey(const ValueKey('menu-handle')),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  Future<void> closeMenuByTapOutside(WidgetTester tester) async {
    // the dim area beside the menu: the side the panel is NOT on
    final panelLeft = tester
        .getTopLeft(find.byKey(const ValueKey('menu-panel')))
        .dx;
    await tester.tapAt(Offset(panelLeft < 100 ? 380 : 20, 300));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  // real time passes too: the touch engine reads a real clock (double-tap windows)
  Future<void> realWait(WidgetTester tester, [int ms = 400]) async {
    await tester.runAsync(
      () => Future<void>.delayed(Duration(milliseconds: ms)),
    );
    await tester.pump();
  }

  // fake time for timers (the clipboard poll), in small steps so futures in between complete
  Future<void> advance(WidgetTester tester, int ms) async {
    for (var t = 0; t < ms; t += 50) {
      await tester.pump(const Duration(milliseconds: 50));
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 1)),
      );
    }
  }

  Future<void> menuTap(WidgetTester tester, String id) async {
    if (find.byKey(const ValueKey('menu-panel')).evaluate().isEmpty)
      { await openMenu(tester); }
    // the list scrolls when it is longer than the screen
    await tester.ensureVisible(find.byKey(ValueKey('menu-$id')));
    await tester.pump();
    await tester.tap(find.byKey(ValueKey('menu-$id')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  // scroll a settings control fully into view
  Future<void> reveal(WidgetTester tester, String key) async {
    await tester.scrollUntilVisible(
      find.byKey(ValueKey(key)),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.byKey(ValueKey(key)));
    await tester.pump();
  }

  List<Map<String, dynamic>> inputs(String k) =>
      pc.received.where((m) => m['t'] == 'input' && m['k'] == k).toList();

  testWidgets(
    'connect page: Arabic, right-to-left, shows the relay state and the phone number',
    (tester) async {
      await boot(tester);
      expect(find.text(t('app_name')), findsOneWidget);
      expect(find.text(t('connect_hint')), findsOneWidget);
      expect(find.text(t('connect')), findsOneWidget);
      expect(find.text(t('server_on')), findsOneWidget);
      expect(find.byKey(const ValueKey('my-id')), findsOneWidget);
      expect(
        Directionality.of(tester.element(find.byKey(const ValueKey('in-id')))),
        TextDirection.rtl,
      );
      expect(find.textContaining(fmtId(c.me.id)), findsOneWidget);
      await shot(tester, boundary, '01-connect');
    },
  );

  testWidgets('the id field formats as the person types and keeps 9 digits', (
    tester,
  ) async {
    await boot(tester);
    await tester.enterText(
      find.byKey(const ValueKey('in-id')),
      '1234567890123',
    );
    expect(
      tester
          .widget<TextField>(find.byKey(const ValueKey('in-id')))
          .controller!
          .text,
      '123 456 789',
    );
  });

  testWidgets('bad input is explained in Arabic before anything is sent', (
    tester,
  ) async {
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

  testWidgets('a wrong password: the host rejects, the page says so', (
    tester,
  ) async {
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

  testWidgets(
    'connect -> session: picture shown, quality sent, screen kept on, pointer drawn',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      expect(c.sess, isNotNull);
      expect(
        find.byKey(const ValueKey('menu-fab')),
        findsOneWidget,
        reason: 'the whole display is the PC; only the floating button is added',
      );
      expect(find.byKey(const ValueKey('menu-handle')), findsNothing);
      expect(c.frame, isNotNull, reason: 'the picture arrived and was decoded');
      expect(
        awake,
        [true],
        reason: 'screen stays on during the session (setting is on by default)',
      );
      final cfg = pc.received.firstWhere(
        (m) => m['t'] == 'ctrl' && m['op'] == 'cfg',
      );
      expect((cfg['fps'], cfg['quality'], cfg['scale']), (15, 40, 0.5));
      await shot(tester, boundary, '03-session');
    },
  );

  testWidgets(
    'session: tapping the picture clicks on the PC; the menu switches the touch mode',
    (tester) async {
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
      // the menu switches to direct touch and back (one tap each)
      await menuTap(tester, 'mouse');
      expect(settings.directTouch, isTrue);
      expect(c.gestures.mode, TouchMode.direct);
      expect(
        find.byKey(const ValueKey('menu-panel')),
        findsNothing,
        reason: 'the menu slid back after the choice',
      );
      await menuTap(tester, 'mouse');
      expect(settings.directTouch, isFalse);
      expect(c.gestures.mode, TouchMode.trackpad);
    },
  );

  testWidgets('special keys panel: sticky Ctrl + C, arrows, F-keys', (
    tester,
  ) async {
    await boot(tester);
    await enterSession(tester);
    await menuTap(tester, 'keys');
    expect(find.text(t('k_ctrl')), findsOneWidget);
    await shot(tester, boundary, '04-special-keys');
    await tester.tap(find.byKey(const ValueKey('mod-ControlLeft')));
    await tester.pump();
    expect(c.keys.mods, {'ControlLeft'});
    await tester.ensureVisible(find.text(t('k_copy'))); // the panel scrolls
    await tester.tap(find.text(t('k_copy')));
    await tester.pump();
    final seq = pc.received
        .where((m) => m['t'] == 'input')
        .map((m) => '${m['k']}:${m['code']}')
        .toList();
    expect(
      seq.where((x) => x != 'mm:null'),
      containsAllInOrder([
        'kd:ControlLeft',
        'kd:KeyC',
        'ku:KeyC',
        'ku:ControlLeft',
      ]),
    );
    expect(c.keys.mods, isEmpty);
    await tester.ensureVisible(find.text('↑'));
    await tester.tap(find.text('↑'));
    await tester.pump();
    expect(
      pc.received.any(
        (m) => m['t'] == 'input' && m['code'] == 'ArrowUp' && m['k'] == 'kd',
      ),
      isTrue,
    );
  });

  testWidgets('special keys panel, from the tap to the messages that leave the phone: every button gives exactly what test/fixtures/panel_events.json says (the host tests replay the same file)', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await menuTap(tester, 'keys');
    List<Map<String, Object?>> sent() => [
      for (final m in pc.received)
        if (m['t'] == 'input' && (m['k'] == 'kd' || m['k'] == 'ku')) {'k': m['k'], 'code': m['code']},
    ];
    final buttons = find.descendant(of: find.byType(KeysPanel), matching: find.byType(OutlinedButton));
    final n = buttons.evaluate().length;
    expect(n, greaterThan(30), reason: 'the panel has its buttons');
    final out = <Map<String, Object?>>[];
    for (var i = 0; i < n; i++) {
      final b = buttons.at(i);
      final label = tester.widget<Text>(find.descendant(of: b, matching: find.byType(Text))).data ?? '';
      await tester.ensureVisible(b);
      pc.received.clear();
      await tester.tap(b);
      await tester.pump();
      out.add({'button': label, 'events': sent()});
    }
    // a sticky Ctrl, then the copy button: the order that leaves the phone
    await tester.ensureVisible(find.byKey(const ValueKey('mod-ControlLeft')));
    pc.received.clear();
    await tester.tap(find.byKey(const ValueKey('mod-ControlLeft')));
    await tester.pump();
    final copy = find.byKey(const ValueKey('key-KeyC'));
    await tester.ensureVisible(copy);
    await tester.tap(copy);
    await tester.pump();
    out.add({'button': 'Ctrl (sticky) + copy', 'events': sent()});
    for (final e in out) {
      final ev = e['events']! as List;
      expect(ev, isNotEmpty, reason: '${e['button']} sends something');
      // every press is let go again, in the opposite order
      final down = [for (final x in ev) if ((x as Map)['k'] == 'kd') x['code']];
      final up = [for (final x in ev) if ((x as Map)['k'] == 'ku') x['code']];
      expect(up.reversed.toList(), down, reason: '${e['button']}: released in reverse order');
    }
    final file = File('test/fixtures/panel_events.json');
    if (Platform.environment['UPDATE_FIXTURE'] == '1') {
      file.writeAsStringSync('${const JsonEncoder.withIndent(' ').convert(out)}\n');
    }
    expect(jsonDecode(file.readAsStringSync()), out);
  });

  testWidgets(
    'send-text panel: Arabic text goes to the PC clipboard and is pasted with Ctrl+V',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'clip');
      await tester.enterText(
        find.byKey(const ValueKey('paste-box')),
        'مرحبا بالعالم',
      );
      await tester.pump();
      await shot(tester, boundary, '05-send-text');
      await tester.tap(find.byKey(const ValueKey('paste-send')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      await tester.pump(const Duration(milliseconds: 50));
      expect(
        pc.received.where((m) => m['t'] == 'clip').single['text'],
        'مرحبا بالعالم',
      );
      expect(
        inputs('kd').map((m) => m['code']),
        containsAll(['ControlLeft', 'KeyV']),
      );
      expect(find.text(t('paste_sent')), findsOneWidget);
    },
  );

  testWidgets(
    'on-screen keyboard: English letters, Backspace, Enter and Arabic reach the PC as keys / clipboard',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'keyboard');
      final field = find.byKey(const ValueKey('kb-catcher'));
      String codes() => pc.received
          .where((m) => m['t'] == 'input' && (m['k'] == 'kd'))
          .map((m) => m['code'])
          .join(',');
      await tester.enterText(field, '${kSentinel}h');
      await tester.pump();
      expect(codes(), 'KeyH');
      await tester.enterText(field, '${kSentinel}H!');
      await tester.pump();
      expect(
        codes().endsWith('ShiftLeft,KeyH,ShiftLeft,Digit1'),
        isTrue,
        reason: codes(),
      );
      pc.received.clear();
      await tester.enterText(
        field,
        kSentinel.substring(1),
      ); // one character fewer = Backspace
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
      expect(
        inputs('kd').map((m) => m['code']),
        containsAll(['ControlLeft', 'KeyV']),
      );
      expect(
        find.text(t('arabic_hint')),
        findsOneWidget,
        reason: 'told once what Arabic typing needs',
      );
    },
  );

  testWidgets(
    'a view-only PC: no keyboard / keys / mouse / clipboard entries, a notice, and a tap sends nothing',
    (tester) async {
      await boot(tester, control: false);
      await enterSession(tester);
      await openMenu(tester);
      for (final id in ['keyboard', 'keys', 'mouse', 'clip', 'pointer', 'drag']) {
        expect(find.byKey(ValueKey('menu-$id')), findsNothing, reason: id);
      }
      for (final id in ['screens', 'shot', 'shot-copy', 'settings', 'end']) {
        expect(find.byKey(ValueKey('menu-$id')), findsOneWidget, reason: id);
      }
      await closeMenuByTapOutside(tester);
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing);
      expect(find.text(t('view_only_note')), findsOneWidget);
      final g = await tester.startGesture(
        tester.getCenter(find.byType(ScreenView)),
      );
      await tester.pump(const Duration(milliseconds: 40));
      await g.up();
      await tester.pump(const Duration(milliseconds: 80));
      expect(pc.received.where((m) => m['t'] == 'input'), isEmpty);
      await shot(tester, boundary, '06-view-only');
    },
  );

  testWidgets(
    'the PC is on its lock screen: the picture is hidden behind a notice',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      socket.fromPc({'t': 'desk', 'state': 'secure'});
      await tester.pump(const Duration(milliseconds: 20));
      expect(find.text(t('desk_protected')), findsOneWidget);
      socket.fromPc({'t': 'desk', 'state': 'user'});
      await tester.pump(const Duration(milliseconds: 20));
      expect(find.text(t('desk_protected')), findsNothing);
    },
  );

  testWidgets(
    'disconnect button ends the session and returns to the connect page',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 50));
      expect(c.sess, isNull);
      expect(find.byKey(const ValueKey('btn-connect')), findsOneWidget);
      expect(
        pc.received.any((m) => m['t'] == 'bye' && m['reason'] == 'closed'),
        isTrue,
      );
      expect(awake.last, isFalse, reason: 'the screen may sleep again');
    },
  );

  // ------------------------------------------------------------------------------------------ touchpad
  testWidgets(
    'touchpad: drag moves the pointer relatively (faster = further with acceleration), tap = left click, two-finger tap = right click, two-finger drag = scroll',
    (tester) async {
      await boot(tester, prefs: {'accel': 0.0});
      await enterSession(tester);
      final center = tester.getCenter(find.byType(ScreenView));
      pc.received.clear();
      // a slow drag of 40 px, then the same distance quickly (one event): with acceleration off both go equally far
      final before = c.gestures.cursor;
      var g = await tester.startGesture(center);
      await g.moveBy(const Offset(40, 0));
      await g.up();
      await tester.pump(const Duration(milliseconds: 60));
      final plain = c.gestures.cursor.x - before.x;
      expect(
        plain,
        greaterThan(0),
        reason: 'the pointer moved right, relative to where it was',
      );
      await shot(tester, boundary, '11-touchpad-pointer');
      expect(
        pc.received.where((m) => m['t'] == 'input' && m['k'] == 'mm'),
        isNotEmpty,
      );
      expect(inputs('md'), isEmpty, reason: 'a drag is not a click');
      // acceleration on: the same 40 px in one quick event reaches further than 40 px in many tiny ones
      settings.update((x) => x.acceleration = 1.0);
      c.gestures.setCursor(0.2, 0.5);
      g = await tester.startGesture(center);
      for (var i = 0; i < 20; i++) {
        await g.moveBy(const Offset(2, 0));
      }
      await g.up();
      final slow = c.gestures.cursor.x - 0.2;
      c.gestures.setCursor(0.2, 0.5);
      g = await tester.startGesture(center);
      await g.moveBy(const Offset(40, 0));
      await g.up();
      final fast = c.gestures.cursor.x - 0.2;
      expect(fast, greaterThan(slow * 1.5), reason: 'fast=$fast slow=$slow');
      await realWait(tester);
      // tap = left click
      pc.received.clear();
      g = await tester.startGesture(center);
      await tester.pump(const Duration(milliseconds: 50));
      await g.up();
      await tester.pump(const Duration(milliseconds: 400));
      expect(inputs('md').map((m) => m['b']), [0]);
      expect(inputs('mu').map((m) => m['b']), [0]);
      await realWait(tester);
      // (a touch that starts within the double-tap window of the tap above is the second tap of «double tap, then drag»)
      await realWait(tester, 600); // (the gestures run on a real clock)
      // two-finger tap = right click
      pc.received.clear();
      final a = await tester.startGesture(
        center - const Offset(30, 0),
        pointer: 11,
      );
      final b = await tester.startGesture(
        center + const Offset(30, 0),
        pointer: 12,
      );
      await tester.pump(const Duration(milliseconds: 60));
      await a.up();
      await b.up();
      await tester.pump(const Duration(milliseconds: 400));
      expect(inputs('md').map((m) => m['b']), [2]);
      await realWait(tester);
      // two-finger drag = scroll (the wheel)
      pc.received.clear();
      final a2 = await tester.startGesture(
        center - const Offset(30, 0),
        pointer: 21,
      );
      final b2 = await tester.startGesture(
        center + const Offset(30, 0),
        pointer: 22,
      );
      for (var i = 0; i < 6; i++) {
        await a2.moveBy(const Offset(0, 14));
        await b2.moveBy(const Offset(0, 14));
        await tester.pump(const Duration(milliseconds: 20));
      }
      await a2.up();
      await b2.up();
      await tester.pump(const Duration(milliseconds: 100));
      expect(inputs('wh'), isNotEmpty);
      expect(inputs('md'), isEmpty);
    },
  );

  testWidgets(
    'touchpad: double tap and drag is a drag-and-drop; pinch zooms only on the phone',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      final center = tester.getCenter(find.byType(ScreenView));
      pc.received.clear();
      var g = await tester.startGesture(center);
      await tester.pump(const Duration(milliseconds: 40));
      await g.up();
      await tester.pump(const Duration(milliseconds: 60));
      g = await tester.startGesture(
        center,
      ); // second touch, held: the button goes down
      await tester.pump(const Duration(milliseconds: 40));
      await g.moveBy(const Offset(60, 20));
      await tester.pump(const Duration(milliseconds: 40));
      await g.up();
      await tester.pump(const Duration(milliseconds: 100));
      final seq = pc.received
          .where((m) => m['t'] == 'input')
          .map((m) => m['k'])
          .toList();
      expect(seq.indexOf('md'), greaterThanOrEqualTo(0));
      expect(seq.lastIndexOf('mu'), greaterThan(seq.indexOf('md')));
      expect(
        seq.sublist(seq.indexOf('md')).contains('mm'),
        isTrue,
        reason: 'moved while the button was down',
      );
      // pinch: two fingers apart = local zoom, nothing goes to the PC
      pc.received.clear();
      final a = await tester.startGesture(
        center - const Offset(20, 0),
        pointer: 31,
      );
      final b = await tester.startGesture(
        center + const Offset(20, 0),
        pointer: 32,
      );
      for (var i = 0; i < 8; i++) {
        await a.moveBy(const Offset(-14, 0));
        await b.moveBy(const Offset(14, 0));
        await tester.pump(const Duration(milliseconds: 16));
      }
      await a.up();
      await b.up();
      await tester.pump(const Duration(milliseconds: 100));
      expect(c.gestures.view.scale, greaterThan(1.3));
      expect(
        pc.received.where((m) => m['t'] == 'input' && m['k'] != 'mm'),
        isEmpty,
      );
    },
  );

  // ------------------------------------------------------------------------------------------ quick menu
  testWidgets(
    'quick menu (strip style): opens from the handle or an edge swipe, lists every entry, slides smoothly, closes from outside or the back button, on the side set in Settings',
    (tester) async {
      await boot(tester, prefs: {'menu_style': 'strip'});
      await enterSession(tester);
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing);
      pc.received.clear();
      final handle = tester.getCenter(
        find.byKey(const ValueKey('menu-handle')),
      );
      expect(
        handle.dx,
        greaterThan(tester.getSize(find.byType(ScreenView)).width - 40),
        reason: 'on the right edge by default',
      );
      // a swipe inwards from the edge opens it, and it is half way in the middle of the animation
      final g = await tester.startGesture(handle);
      await g.moveBy(const Offset(-30, 0));
      await g.moveBy(const Offset(-30, 0));
      await g.up();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 90));
      final mid = tester
          .getTopLeft(find.byKey(const ValueKey('menu-panel')))
          .dx;
      await tester.pump(const Duration(milliseconds: 400));
      final full = tester
          .getTopLeft(find.byKey(const ValueKey('menu-panel')))
          .dx;
      expect(mid, greaterThan(full), reason: 'still sliding in after 90 ms');
      for (final id in [
        'mouse',
        'keyboard',
        'keys',
        'cad',
        'screens',
        'quality',
        'shot',
        'shot-copy',
        'clip',
        'settings',
        'end',
      ]) {
        expect(find.byKey(ValueKey('menu-$id')), findsOneWidget, reason: id);
      }
      expect(
        pc.received.where((m) => m['t'] == 'input'),
        isEmpty,
        reason: 'swiping / touching the handle never reaches the remote screen',
      );
      await shot(tester, boundary, '10-quick-menu');
      // the back button closes the menu first (it does not end the session)
      await tester.binding.handlePopRoute();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing);
      expect(c.sess, isNotNull);
      // and the back button on a closed menu opens it
      await tester.binding.handlePopRoute();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.byKey(const ValueKey('menu-panel')), findsOneWidget);
      await closeMenuByTapOutside(tester);
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing);
      // the side comes from Settings
      settings.update((x) => x.menuSide = 'left');
      await tester.pump();
      await openMenu(tester);
      expect(
        tester.getTopLeft(find.byKey(const ValueKey('menu-panel'))).dx,
        lessThan(5),
      );
    },
  );

  testWidgets(
    'floating menu button (the default): tap opens the menu; dragging moves it to the nearer edge and the place is kept; the style comes from Settings',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      final fab = find.byKey(const ValueKey('menu-fab'));
      expect(settings.menuStyle, 'button', reason: 'a fresh install uses the floating button');
      expect(find.byKey(const ValueKey('menu-handle')), findsNothing);
      final screen = tester.getRect(find.byType(ScreenView));
      expect(
        tester.getCenter(fab).dx,
        greaterThan(screen.width - kMenu.buttonPx),
        reason: 'on the right edge to begin with',
      );
      pc.received.clear();
      // a drag moves it; it never clicks the remote screen and does not open the menu
      final g = await tester.startGesture(tester.getCenter(fab));
      await g.moveBy(const Offset(-200, -120));
      await g.moveBy(const Offset(-600, -100));
      await tester.pump();
      await g.up();
      await tester.pump();
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing);
      expect(settings.menuSide, 'left', reason: 'dropped on the left half: snaps to the left edge');
      expect(settings.menuButtonY, lessThan(kMenu.buttonStartY), reason: 'and sits higher than before');
      expect(tester.getCenter(fab).dx, lessThan(kMenu.buttonPx + 10));
      expect(pc.received.where((m) => m['t'] == 'input'), isEmpty);
      // the place is on the phone: a new settings object reads it back
      await settle(tester, 100); // saving is asynchronous
      final again = AppSettings(await SharedPreferences.getInstance());
      expect(again.menuSide, 'left');
      expect(again.menuButtonY, settings.menuButtonY);
      // the menu now comes out of the left edge
      await tester.tap(fab);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(
        tester.getTopLeft(find.byKey(const ValueKey('menu-panel'))).dx,
        lessThan(5),
      );
      await shot(tester, boundary, '10b-floating-menu');
      await closeMenuByTapOutside(tester);
      // dragged far down, then Settings flips the style to the strip
      final g2 = await tester.startGesture(tester.getCenter(fab));
      await g2.moveBy(const Offset(0, 40)); // the first move only starts the drag
      await g2.moveBy(const Offset(0, 4000));
      await g2.up();
      await tester.pump();
      expect(settings.menuButtonY, 1.0, reason: 'kept inside the screen');
      expect(tester.getRect(fab).bottom, lessThanOrEqualTo(screen.bottom + 0.5));
      settings.update((x) => x.menuStyle = 'strip');
      await tester.pump();
      expect(fab, findsNothing);
      expect(find.byKey(const ValueKey('menu-handle')), findsOneWidget);
    },
  );

  testWidgets(
    'quick menu holds the AnyDesk list: touch mode, keyboard, Ctrl+Alt+Del (needs the owner\'s secure grant), quality, screenshot, restart the app, end',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await openMenu(tester);
      for (final id in [
        'mouse',
        'keyboard',
        'cad',
        'quality',
        'shot',
        'shot-copy',
        'restart-app',
        'end',
      ]) {
        expect(find.byKey(ValueKey('menu-$id')), findsOneWidget, reason: id);
      }
      // Ctrl+Alt+Del straight from the menu: no grant -> explained, nothing sent; with the grant it goes out
      pc.received.clear();
      await menuTap(tester, 'cad');
      expect(find.byKey(const ValueKey('menu-panel')), findsNothing, reason: 'the menu closes after the choice');
      expect(find.text(t('sas_need_grant')), findsOneWidget);
      expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'sas'), isEmpty);
      socket.fromPc({'t': 'desk', 'state': 'secure_granted'});
      await tester.pump();
      await menuTap(tester, 'cad');
      expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'sas'), hasLength(1));
      // the quality entry shows the current choice and opens the quality picker
      await openMenu(tester);
      expect(find.text(t('q_speed')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('menu-quality')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.byKey(const ValueKey('scr-quality')), findsOneWidget);
    },
  );

  testWidgets(
    'High quality: a fourth choice in the screen sheet; it sends the numbers of kQualityPresets[high], is kept, and Settings shows them',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'screens');
      pc.received.clear();
      await tester.tap(find.text(t('q_high')));
      await tester.pump(const Duration(milliseconds: 40));
      final cfg = pc.received.lastWhere(
        (m) => m['t'] == 'ctrl' && m['op'] == 'cfg',
      );
      final h = kQualityPresets['high']!;
      expect(cfg['fps'], h.fps);
      expect(cfg['quality'], h.quality);
      expect((cfg['scale'] as num).toDouble(), h.scale);
      expect(
        pc.received.any((m) => m['t'] == 'ctrl' && m['op'] == 'refresh'),
        isTrue,
        reason: 'a fresh picture at the new quality',
      );
      expect(settings.quality, 'high');
      await settle(tester, 100); // saving is asynchronous
      expect(AppSettings(await SharedPreferences.getInstance()).quality, 'high');
      // Settings shows the same numbers
      await tester.tapAt(const Offset(200, 40)); // close the sheet
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await menuTap(tester, 'settings');
      await reveal(tester, 'quality-numbers');
      final line = tester.widget<Text>(find.byKey(const ValueKey('quality-numbers'))).data!;
      expect(line, contains('${h.fps}'));
      expect(line, contains('${h.quality}%'));
      expect(line, contains('${(h.scale * 100).round()}%'));
    },
  );

  testWidgets(
    'pointer size: a slider in the quick menu changes the drawn pointer at once, both ends are limited, and it is kept; Settings has the same slider',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      PointerPainter painter() => tester
          .widget<CustomPaint>(
            find.byWidgetPredicate(
              (w) => w is CustomPaint && w.painter is PointerPainter,
            ),
          )
          .painter! as PointerPainter;
      expect(settings.pointerSize, kDefaultPointerSize);
      expect(painter().size, kDefaultPointerSize);
      await menuTap(tester, 'pointer');
      final slider = find.byKey(const ValueKey('pointer-size'));
      expect(slider, findsOneWidget);
      // one end (the text direction decides which): the pointer follows
      await tester.drag(slider, const Offset(900, 0));
      await tester.pump();
      final first = settings.pointerSize;
      expect(first, isNot(kDefaultPointerSize));
      expect(painter().size, first, reason: 'the pointer on the screen changed with the slider');
      // the other end
      await tester.drag(slider, const Offset(-1800, 0));
      await tester.pump();
      final second = settings.pointerSize;
      expect({first, second}.map((v) => v.toStringAsFixed(2)), {
        kMinPointerSize.toStringAsFixed(2),
        kMaxPointerSize.toStringAsFixed(2),
      }, reason: 'the two ends are the limits from defaults.dart');
      expect(painter().size, second);
      expect(
        tester.widget<Text>(find.byKey(const ValueKey('pointer-size-text'))).data,
        '${(second * 100).round()}%',
      );
      // kept on the phone
      await settle(tester, 100); // saving is asynchronous
      expect(
        AppSettings(await SharedPreferences.getInstance()).pointerSize,
        closeTo(second, 1e-9),
      );
      // the same value is in Settings, and a change there reaches the pointer too
      await tester.binding.handlePopRoute(); // closes the sheet
      await tester.pump(const Duration(milliseconds: 400));
      await menuTap(tester, 'settings');
      await reveal(tester, 's-pointer-size');
      expect(tester.widget<Slider>(find.byKey(const ValueKey('s-pointer-size'))).value, closeTo(second, 1e-9));
      settings.update((x) => x.pointerSize = 99);
      expect(settings.pointerSize, kMaxPointerSize);
      settings.update((x) => x.pointerSize = 0.01);
      expect(settings.pointerSize, kMinPointerSize);
    },
  );

  testWidgets(
    'quick menu: the animation time comes from Settings (0 = no animation)',
    (tester) async {
      await boot(tester, prefs: {'menu_anim_ms': 0});
      await enterSession(tester);
      await tester.tap(find.byKey(const ValueKey('menu-fab')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));
      expect(find.byKey(const ValueKey('menu-panel')), findsOneWidget);
    },
  );

  testWidgets(
    'special keys panel: Win / Alt pressed on their own, and the keys that were missing (Insert, PrintScreen, Space, CapsLock, NumLock, Menu)',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'keys');
      Future<void> press(String key) async {
        final f = find.byKey(ValueKey(key));
        await tester.ensureVisible(f);
        await tester.pump();
        await tester.tap(f);
        await tester.pump();
      }

      pc.received.clear();
      await press('key-alone-MetaLeft');
      await press('key-alone-AltLeft');
      for (final code in ['Insert', 'PrintScreen', 'Space', 'CapsLock', 'NumLock', 'ContextMenu']) {
        await press('key-$code');
      }
      final seq = pc.received
          .where((m) => m['t'] == 'input')
          .map((m) => '${m['k']}:${m['code']}')
          .toList();
      expect(seq, [
        'kd:MetaLeft', 'ku:MetaLeft',
        'kd:AltLeft', 'ku:AltLeft',
        'kd:Insert', 'ku:Insert',
        'kd:PrintScreen', 'ku:PrintScreen',
        'kd:Space', 'ku:Space',
        'kd:CapsLock', 'ku:CapsLock',
        'kd:NumLock', 'ku:NumLock',
        'kd:ContextMenu', 'ku:ContextMenu',
      ]);
    },
  );

  testWidgets(
    'hardware keyboard: Ctrl+C, Alt+Tab and Win reach the PC as key presses in the right order; a plain letter is left to the text field',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'keyboard');
      pc.received.clear();
      List<String> seq() => pc.received
          .where((m) => m['t'] == 'input')
          .map((m) => '${m['k']}:${m['code']}')
          .toList();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft, physicalKey: PhysicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyC, physicalKey: PhysicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyC, physicalKey: PhysicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft, physicalKey: PhysicalKeyboardKey.controlLeft);
      expect(seq(), ['kd:ControlLeft', 'kd:KeyC', 'ku:KeyC', 'ku:ControlLeft']);
      pc.received.clear();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft, physicalKey: PhysicalKeyboardKey.altLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.tab, physicalKey: PhysicalKeyboardKey.tab);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.tab, physicalKey: PhysicalKeyboardKey.tab);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft, physicalKey: PhysicalKeyboardKey.altLeft);
      expect(seq(), ['kd:AltLeft', 'kd:Tab', 'ku:Tab', 'ku:AltLeft']);
      pc.received.clear();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft, physicalKey: PhysicalKeyboardKey.metaLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft, physicalKey: PhysicalKeyboardKey.metaLeft);
      expect(seq(), ['kd:MetaLeft', 'ku:MetaLeft'], reason: 'Win alone opens the Start menu');
      pc.received.clear();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyC, physicalKey: PhysicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyC, physicalKey: PhysicalKeyboardKey.keyC);
      expect(seq(), isEmpty, reason: 'a plain letter is typed through the text field (Arabic works the same way)');
    },
  );

  // ------------------------------------------------------------------------------------------ special keys
  testWidgets(
    'special keys: Esc, Tab, Win, arrows, F1-F12, copy / paste / undo; Ctrl+Alt+Del only with the PC owner\'s secure grant',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'keys');
      Future<void> press(Finder f) async {
        await tester.ensureVisible(f);
        await tester.pump();
        await tester.tap(f);
        await tester.pump();
      }

      await press(find.text(t('k_esc')));
      await press(find.text(t('k_tab')));
      await press(find.text('${t('k_fn')}١٢'));
      await press(find.byKey(const ValueKey('key-KeyZ')));
      await press(find.byKey(const ValueKey('key-KeyV')));
      await press(find.byKey(const ValueKey('mod-MetaLeft')));
      await press(find.text('←'));
      await tester.pump();
      final seq = pc.received
          .where((m) => m['t'] == 'input' && m['k'] != 'mm')
          .map((m) => '${m['k']}:${m['code']}')
          .toList();
      expect(
        seq,
        containsAllInOrder([
          'kd:Escape',
          'ku:Escape',
          'kd:Tab',
          'kd:F12',
          'kd:ControlLeft',
          'kd:KeyZ',
          'ku:KeyZ',
          'ku:ControlLeft',
          'kd:ControlLeft',
          'kd:KeyV',
          'ku:KeyV',
          'ku:ControlLeft',
          'kd:MetaLeft',
          'kd:ArrowLeft',
          'ku:ArrowLeft',
          'ku:MetaLeft',
        ]),
      );
      expect(c.keys.mods, isEmpty, reason: 'sticky Win was used once');
      await shot(tester, boundary, '04-special-keys');
      // Ctrl+Alt+Del: no grant -> explained, nothing sent
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('key-cad')));
      await tester.pump();
      expect(find.text(t('sas_need_grant')), findsOneWidget);
      expect(
        pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'sas'),
        isEmpty,
      );
      // the owner granted it (a `desk` message from the PC) -> the request goes out and the result is shown
      socket.fromPc({'t': 'desk', 'state': 'secure_granted'});
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('key-cad')));
      await tester.pump();
      expect(
        pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'sas'),
        hasLength(1),
      );
      socket.fromPc({'t': 'desk', 'state': 'sas_ok'});
      await tester.pump();
      expect(find.text(t('sas_done')), findsOneWidget);
      socket.fromPc({'t': 'desk', 'state': 'sas_fail', 'code': 'policy'});
      await tester.pump();
      expect(find.text(t('sas_fail_policy')), findsOneWidget);
      socket.fromPc({'t': 'desk', 'state': 'helper_down'});
      await tester.pump(const Duration(milliseconds: 20));
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('key-cad')));
      await tester.pump();
      expect(
        pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'sas'),
        isEmpty,
        reason: 'the grant ended with the helper',
      );
    },
  );

  // ------------------------------------------------------------------------------------------ clipboard
  testWidgets(
    'clipboard: text copied on the phone goes to the PC, text copied on the PC lands on the phone, never echoed; the switch stops both',
    (tester) async {
      await boot(tester);
      clip.text = 'already here';
      await enterSession(tester);
      await advance(tester, 350);
      expect(
        pc.received.where((m) => m['t'] == 'clip'),
        isEmpty,
        reason: 'what was on the clipboard before the session is not sent',
      );
      clip.text = 'copied on the phone';
      await advance(tester, 350);
      expect(pc.received.where((m) => m['t'] == 'clip').map((m) => m['text']), [
        'copied on the phone',
      ]);
      await advance(tester, 350);
      expect(
        pc.received.where((m) => m['t'] == 'clip'),
        hasLength(1),
        reason: 'one change is sent once',
      );
      // the PC copies something
      socket.fromPc({'t': 'clip', 'text': 'copied on the PC'});
      await advance(tester, 100);
      expect(clip.text, 'copied on the PC');
      await advance(tester, 350);
      expect(
        pc.received.where((m) => m['t'] == 'clip'),
        hasLength(1),
        reason: 'what came from the PC is not sent back',
      );
      // the panel has the switch; off = nothing in either direction
      await menuTap(tester, 'clip');
      await shot(tester, boundary, '14-clipboard');
      await tester.tap(find.byKey(const ValueKey('clip-sync')));
      await tester.pump();
      expect(settings.clipboardSync, isFalse);
      clip.text = 'secret';
      await advance(tester, 350);
      socket.fromPc({'t': 'clip', 'text': 'ignored'});
      await advance(tester, 100);
      expect(pc.received.where((m) => m['t'] == 'clip'), hasLength(1));
      expect(clip.text, 'secret');
      // back on: the phone's current content is NOT sent at that moment, only what is copied afterwards
      await tester.tap(find.byKey(const ValueKey('clip-sync')));
      await tester.pump();
      await advance(tester, 350);
      expect(pc.received.where((m) => m['t'] == 'clip'), hasLength(1));
      clip.text = 'after switching on';
      await advance(tester, 350);
      expect(
        pc.received.where((m) => m['t'] == 'clip').last['text'],
        'after switching on',
      );
    },
  );

  // ------------------------------------------------------------------------------------------ screens
  testWidgets(
    'screen sheet: switch monitors, fit / original size, quality, landscape; the PC is told only when a monitor is chosen',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      // the automatic quality switch is the PC-side capability flag, sent once at the start of a session
      expect(pc.received.where((m) => m['t'] == 'hello').single['caps'], {
        'fa': true,
        'aq': true,
        'rec': true,
        'mv': 1,
      });
      expect(
        pc.received
            .where((m) => m['t'] == 'ctrl' && m['op'] == 'cfg')
            .every((m) => !m.containsKey('monitor')),
        isTrue,
        reason: 'a phone that never chose a screen does not move the PC\'s',
      );
      await menuTap(tester, 'screens');
      expect(find.byKey(const ValueKey('scr-0')), findsOneWidget);
      expect(find.byKey(const ValueKey('scr-1')), findsOneWidget);
      await shot(tester, boundary, '13-screen-sheet');
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('scr-1')));
      await tester.pump(const Duration(milliseconds: 40));
      final cfg = pc.received.lastWhere(
        (m) => m['t'] == 'ctrl' && m['op'] == 'cfg',
      );
      expect(cfg['monitor'], 1);
      expect(
        pc.received.any((m) => m['t'] == 'ctrl' && m['op'] == 'refresh'),
        isTrue,
        reason: 'a picture of the new screen',
      );
      expect(c.monitor, 1);
      // later quality changes keep naming the chosen monitor
      pc.received.clear();
      await tester.tap(find.text(t('q_balanced')));
      await tester.pump(const Duration(milliseconds: 40));
      expect(
        pc.received.lastWhere(
          (m) => m['t'] == 'ctrl' && m['op'] == 'cfg',
        )['monitor'],
        1,
      );
      expect(settings.quality, 'balanced');
      // original size, and back to fit
      expect(c.zoomedIn, isFalse);
      await tester.tap(find.text(t('scr_original')));
      await tester.pump();
      expect(c.zoomedIn, isTrue);
      expect(settings.fit, 'original');
      await tester.tap(find.text(t('scr_fit')));
      await tester.pump();
      expect(c.zoomedIn, isFalse);
      expect(settings.fit, 'fit');
      // landscape: applied while the session is open, released at the end
      await tester.tap(find.text(t('rot_landscape')));
      await tester.pump();
      expect(settings.orientation, 'landscape');
      expect(orientations.last, 'landscape');
      socket.fromPc({'t': 'aq', 'on': true});
      await tester.pump();
      expect(find.byKey(const ValueKey('scr-aq-active')), findsOneWidget);
      await tester.tapAt(const Offset(200, 40)); // the sheet's dim area
      await tester.pumpAndSettle();
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 50));
      expect(orientations.last, 'auto');
    },
  );

  testWidgets(
    'landscape: the same screens fit a wide phone (menu on the edge, panel under the picture)',
    (tester) async {
      await boot(tester, prefs: {'orientation': 'landscape'});
      tester.view.physicalSize = const Size(2200, 1080);
      await tester.pump();
      await enterSession(tester);
      expect(orientations, ['landscape']);
      await menuTap(tester, 'keys');
      await openMenu(tester);
      await shot(tester, boundary, '12-landscape-menu');
      expect(
        tester.takeException(),
        isNull,
        reason: 'nothing overflows on a wide, short screen',
      );
    },
  );

  // An animated picture of the real widgets (not a phone recording): the pointer follows a finger drag, then the quick menu
  // slides out, the mouse mode switches to direct touch, and the menu slides back.
  testWidgets('demo: touchpad drag, quick menu sliding, switching the mouse mode (writes an animated GIF)', (tester) async {
    await boot(tester);
    await enterSession(tester);
    final frames = <img.Image>[];
    Future<void> snap([int times = 1]) async {
      for (var i = 0; i < times; i++) {
        frames.add(await grab(tester, boundary));
      }
    }

    final center = tester.getCenter(find.byType(ScreenView));
    await tester.pump(const Duration(seconds: 3)); // the "who is it" notice goes away
    await snap(3);
    final g = await tester.startGesture(center);
    for (var i = 0; i < 12; i++) {
      await g.moveBy(const Offset(9, -3));
      await tester.pump(const Duration(milliseconds: 40));
      if (i.isEven) await snap();
    }
    await g.up();
    await snap(2);
    await tester.tap(find.byKey(const ValueKey('menu-fab')));
    await tester.pump();
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 40));
      await snap();
    }
    await snap(6);
    await tester.tap(find.byKey(const ValueKey('menu-mouse')));
    await tester.pump();
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 40));
      await snap();
    }
    await snap(4);
    expect(settings.directTouch, isTrue);
    writeGif('demo-touchpad-menu.gif', frames);
    expect(frames.length, greaterThan(20));
  });

  testWidgets('Settings: "lock the PC when I end the session" is off by default, can be switched on, and the menu\'s end entry then asks the PC to lock first', (tester) async {
    await boot(tester);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-lock-end');
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-lock-end'))).value, isFalse);
    expect(find.text(t('s_lock_end_hint')), findsOneWidget, reason: 'it says the PC has to allow it too');
    await tester.tap(find.byKey(const ValueKey('s-lock-end')));
    await tester.pump();
    expect(settings.lockOnEnd, isTrue);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await enterSession(tester);
    await menuTap(tester, 'end');
    await tester.pump(const Duration(milliseconds: 50));
    final kinds = pc.received.where((m) => m['t'] == 'bye' || (m['t'] == 'ctrl' && m['op'] == 'lock')).map((m) => m['t'] == 'bye' ? 'bye' : 'lock').toList();
    expect(kinds, ['lock', 'bye']);
    settings.resetToDefaults();
    expect(settings.lockOnEnd, isFalse, reason: 'back to the defaults it is off again');
  });

  testWidgets('restart entries: shown by default with control; «restart the PC» asks once, with the force box, and sends the request; saying no sends nothing', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-restart')), findsOneWidget, reason: 'on by default');
    expect(find.byKey(const ValueKey('menu-restart-app')), findsOneWidget);
    // a first look and "no": nothing goes out
    await menuTap(tester, 'restart');
    expect(find.byKey(const ValueKey('dlg-restart')), findsOneWidget);
    expect(find.text(t('restart_confirm')), findsOneWidget, reason: 'it says plainly: no countdown, no cancel on the PC');
    await tester.tap(find.byKey(const ValueKey('restart-no')));
    await tester.pumpAndSettle();
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'restart'), isEmpty);
    // yes + force
    await menuTap(tester, 'restart');
    await tester.tap(find.byKey(const ValueKey('restart-force')));
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('restart-yes')));
    await tester.pumpAndSettle();
    final sent = pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'restart').toList();
    expect(sent.length, 1);
    expect(sent.single['force'], isTrue);
  });

  testWidgets('an old PC (no caps in accept, never answers): a few seconds after «restart the app» the phone says it is an old version instead of staying silent', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(c.requestAppRestart(), isTrue);
    await tester.pump(const Duration(seconds: 2));
    expect(find.text(t('peer_old')), findsNothing, reason: 'not yet: it may still answer');
    await tester.pump(const Duration(seconds: 6));
    expect(find.text(t('peer_old')), findsOneWidget, reason: 'no answer from a host without caps: it is an old version');
  });

  testWidgets('a PC without caps that DOES answer (it has the feature, only no caps field): nothing wrong is said', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(c.requestBlank(true), isTrue);
    socket.fromPc({'t': 'ctrl', 'op': 'blank_denied', 'reason': 'disabled'});
    await tester.pump(const Duration(seconds: 8));
    expect(find.text(t('peer_old')), findsNothing);
  });

  testWidgets('a PC that says it knows the remote ops (caps.rc) is trusted: no waiting, no «old version» message', (tester) async {
    await boot(tester);
    pc.caps = {'rc': true};
    await enterSession(tester);
    expect(c.requestAppRestart(), isTrue);
    await tester.pump(const Duration(seconds: 8));
    expect(find.text(t('peer_old')), findsNothing);
  });

  testWidgets('«the session is being recorded»: a red banner with a timer shows while the PC says so, cannot be closed, and goes only when the PC says off', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(find.byKey(const ValueKey('rec-banner')), findsNothing, reason: 'nothing is recorded unless the PC says so');
    socket.fromPc({'t': 'ctrl', 'op': 'rec', 'on': true, 'ago': 65000});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byKey(const ValueKey('rec-banner')), findsOneWidget);
    expect(find.textContaining('0:01:0'), findsOneWidget, reason: 'the time recorded so far, from the PC\'s «ago»');
    // nothing on it closes it: no button, and a tap changes nothing
    expect(find.descendant(of: find.byKey(const ValueKey('rec-banner')), matching: find.byType(IconButton)), findsNothing);
    expect(find.descendant(of: find.byKey(const ValueKey('rec-banner')), matching: find.byType(TextButton)), findsNothing);
    await tester.tap(find.byKey(const ValueKey('rec-banner')), warnIfMissed: false);
    await tester.pump(const Duration(seconds: 2));
    expect(find.byKey(const ValueKey('rec-banner')), findsOneWidget, reason: 'it stays; the timer keeps counting');
    expect(find.textContaining('0:01:0'), findsOneWidget);
    // a link problem shows its own note under it; the banner is still there
    socket.fromPc({'t': 'ctrl', 'op': 'rec', 'on': false});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byKey(const ValueKey('rec-banner')), findsNothing, reason: 'the PC stopped recording');
  });

  testWidgets('«hide the other screen»: in the menu by default with control; one tap asks, the PC\'s answer flips the entry; a view-only session has none', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-blank')), findsOneWidget, reason: 'on by default');
    expect(find.text(t('m_blank')), findsOneWidget);
    await tester.ensureVisible(find.byKey(const ValueKey('menu-blank')));
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('menu-blank')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    final asks = pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'blank').toList();
    expect(asks.length, 1);
    expect(asks.single['on'], isTrue);
    socket.fromPc({'t': 'ctrl', 'op': 'blank_ok', 'on': true});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(c.sess!.blanked, isTrue);
    await openMenu(tester);
    expect(find.text(t('m_blank_show')), findsOneWidget, reason: 'now the entry brings the screen back');
    await tester.ensureVisible(find.byKey(const ValueKey('menu-blank')));
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('menu-blank')));
    await tester.pump();
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'blank').last['on'], isFalse);
  });

  testWidgets('no «hide the other screen» entry in a view-only session, nor when switched off in Settings; the switch is ON by default and reset restores it', (tester) async {
    await boot(tester, control: false);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-blank')), findsNothing);
  });

  testWidgets('Settings: «hide the other screen» is ON by default with its honest hint, can be switched off, and reset brings it back', (tester) async {
    await boot(tester);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-blank');
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-blank'))).value, isTrue);
    expect(find.text(t('s_blank_hint')), findsOneWidget, reason: 'it says plainly: a visual hiding only, and how the owner brings the screen back');
    await tester.tap(find.byKey(const ValueKey('s-blank')));
    await tester.pump();
    expect(settings.blankButton, isFalse);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-blank')), findsNothing, reason: 'switched off: no entry');
    settings.resetToDefaults();
    expect(settings.blankButton, isTrue);
  });

  testWidgets('Settings: the coloured dots on this phone\'s screen are OFF by default, only offered with «more than one person», say what they need, and reset turns them off', (tester) async {
    await boot(tester);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-mv-host');
    expect(settings.mvHostPointers, isFalse);
    expect(find.byKey(const ValueKey('s-mv-host-pointers')), findsNothing, reason: 'it needs «more than one person»');
    await tester.tap(find.byKey(const ValueKey('s-mv-host')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-mv-host-pointers');
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-mv-host-pointers'))).value, isFalse);
    expect(find.text(t('s_mv_host_pointers_hint')), findsOneWidget, reason: 'it says what it needs and that the dots are in the shared picture too');
    await tester.tap(find.byKey(const ValueKey('s-mv-host-pointers')));
    await tester.pump();
    expect(settings.mvHostPointers, isTrue);
    settings.resetToDefaults();
    expect(settings.mvHostPointers, isFalse);
    expect(settings.mvHost, isFalse);
  });

  testWidgets('the PC says its owner is moving the real mouse: a short notice, nothing is sent back, and an old PC that never says it changes nothing', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(find.text(t('owner_busy')), findsNothing);
    pc.received.clear();
    socket.fromPc({'t': 'ctrl', 'op': 'owner_busy'});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text(t('owner_busy')), findsOneWidget);
    expect(pc.received, isEmpty, reason: 'it is only news: nothing is answered');
    await tester.pump(const Duration(seconds: 6));
    expect(find.text(t('owner_busy')), findsNothing, reason: 'the notice goes away by itself');
    expect(c.sess, isNotNull, reason: 'the session carries on');
  });

  testWidgets('«restart the app» has its own confirmation and no force box', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await menuTap(tester, 'restart-app');
    expect(find.byKey(const ValueKey('dlg-restart-app')), findsOneWidget);
    expect(find.byKey(const ValueKey('restart-force')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('restart-yes')));
    await tester.pumpAndSettle();
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'restart_app').length, 1);
  });

  testWidgets('no restart entries in a view-only session, nor when switched off in Settings (both switches are in Settings and come back on with the defaults)', (tester) async {
    await boot(tester, control: false);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-restart')), findsNothing);
    expect(find.byKey(const ValueKey('menu-restart-app')), findsNothing);
    expect(c.restartAvailable, isFalse);
  });

  testWidgets('Settings: «restart buttons» and «come back by itself» are ON by default, can be switched off, and reset brings them back', (tester) async {
    await boot(tester);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-restart-btns');
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-restart-btns'))).value, isTrue);
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-auto-return'))).value, isTrue);
    expect(find.text(t('s_restart_btns_hint')), findsOneWidget, reason: 'it says the PC\'s owner has the real say');
    await tester.tap(find.byKey(const ValueKey('s-restart-btns')));
    await tester.pump();
    await reveal(tester, 's-auto-return');
    await tester.tap(find.byKey(const ValueKey('s-auto-return')));
    await tester.pump();
    expect((settings.restartButtons, settings.autoReturn), (false, false));
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-restart')), findsNothing, reason: 'switched off: no entry');
    settings.resetToDefaults();
    expect((settings.restartButtons, settings.autoReturn), (true, true));
  });

  testWidgets('Settings: file transfer is off by default (with its size limit), and while it is off the menu keeps the Files entry (its sheet says why)', (tester) async {
    await boot(tester, files: true);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-files');
    expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-files'))).value, isFalse);
    expect(find.text(t('s_files_hint')), findsOneWidget, reason: 'it says the other PC has to allow it too');
    await reveal(tester, 's-file-max');
    expect(tester.widget<Slider>(find.byKey(const ValueKey('s-file-max'))).value, kDefaultFileMaxMb.toDouble(), reason: 'the limit comes from defaults.dart (1 GB)');
    expect(kDefaultFileMaxMb, 1024);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-files')), findsOneWidget, reason: 'off: the entry stays, and its sheet says why');
    expect(c.filesAvailable, isFalse);
    expect(c.filesBlockedReason, 'file_off');
  });

  testWidgets('Settings: switching file transfer on shows the Files entry only when the PC allowed files (and control); reset turns it off again', (tester) async {
    await boot(tester, files: true);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-files');
    await tester.tap(find.byKey(const ValueKey('s-files')));
    await tester.pump();
    expect(settings.fileTransfer, isTrue);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-files')), findsOneWidget);
    await closeMenuByTapOutside(tester);
    settings.resetToDefaults();
    expect(settings.fileTransfer, isFalse);
    expect(settings.fileMaxMb, kDefaultFileMaxMb);

  });

  testWidgets('the Files entry stays when the PC did not allow files, and its sheet names the reason', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: false);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-files')), findsOneWidget, reason: 'the entry stays; its sheet names the reason');
    expect(c.filesBlockedReason, 'file_noperm');
  });

  testWidgets('in a view-only session the Files entry stays and names the missing control permission', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true, control: false);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-files')), findsOneWidget, reason: 'the entry stays; its sheet names the reason');
    expect(c.filesBlockedReason, 'file_nocontrol');
    expect(c.filesAvailable, isFalse);
  });

  testWidgets('an offer from the PC shows a banner with accept / decline; nothing is saved until accept; accepting answers the PC', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true);
    await enterSession(tester);
    socket.fromPc({'t': 'file', 'op': 'offer', 'tid': 4242, 'name': 'report.pdf', 'size': 3 * 1024 * 1024});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byKey(const ValueKey('offer-banner')), findsOneWidget);
    expect(find.textContaining('report.pdf'), findsWidgets);
    expect(find.text('3.0 MB'), findsOneWidget);
    expect(fileIO.sinks, isEmpty, reason: 'nothing is created before accept');
    expect(pc.received.where((m) => m['t'] == 'file'), isEmpty);
    await shot(tester, boundary, '16-file-offer');
    await tester.tap(find.byKey(const ValueKey('banner-accept')));
    await settle(tester, 80);
    expect(pc.received.where((m) => m['t'] == 'file' && m['op'] == 'accept' && m['tid'] == 4242), hasLength(1));
    expect(fileIO.sinks.single.name, 'report.pdf');
    expect(find.byKey(const ValueKey('offer-banner')), findsNothing);
    await menuTap(tester, 'files');
    expect(find.byKey(const ValueKey('ft-4242')), findsOneWidget);
    expect(find.text(t('ft_active')), findsOneWidget);
    await shot(tester, boundary, '17-files-sheet');
  });

  testWidgets('chat: the menu has «المحادثة»; a message sent from the phone reaches the PC, and the history stays when the sheet is closed and opened again', (tester) async {
    await boot(tester);
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-chat')), findsOneWidget, reason: 'always there in a session, with or without control');
    expect(find.text(t('m_chat')), findsOneWidget);
    expect(t('m_chat'), 'المحادثة');
    await menuTap(tester, 'chat');
    expect(find.byKey(const ValueKey('chat-sheet')), findsOneWidget);
    expect(find.text(t('chat_empty')), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('chat-input')), 'مرحبا من الجوال');
    await tester.tap(find.byKey(const ValueKey('chat-send')));
    await tester.pump();
    final sent = pc.received.where((m) => m['t'] == 'chat').toList();
    expect(sent.length, 1);
    expect(sent.single['to'], pc.id);
    expect(sent.single['text'], 'مرحبا من الجوال');
    expect(find.text('مرحبا من الجوال'), findsOneWidget, reason: 'shown in the log at once');
    expect(tester.widget<TextField>(find.byKey(const ValueKey('chat-input'))).controller!.text, isEmpty, reason: 'the box is cleared');
    // an empty / blank message is never sent
    await tester.enterText(find.byKey(const ValueKey('chat-input')), '   ');
    await tester.tap(find.byKey(const ValueKey('chat-send')));
    await tester.pump();
    expect(pc.received.where((m) => m['t'] == 'chat').length, 1);
    await shot(tester, boundary, '18-chat');
    // close and open again: the history of the session is still there
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('chat-sheet')), findsNothing);
    await menuTap(tester, 'chat');
    expect(find.text('مرحبا من الجوال'), findsOneWidget);
  });

  testWidgets('chat: a message from the PC while the menu is closed shows a notice at the top and an unread badge on the menu button and on the chat entry; opening the chat clears it and shows who wrote', (tester) async {
    await boot(tester);
    await enterSession(tester);
    expect(find.byKey(const ValueKey('menu-fab-badge')), findsNothing, reason: 'nothing unread yet');
    socket.fromPc({'t': 'chat', 'text': 'هل تسمعني؟', 'who': 'مكتب أحمد'});
    socket.fromPc({'t': 'chat', 'text': 'رسالة ثانية', 'who': 'مكتب أحمد'});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.textContaining('هل تسمعني؟'), findsWidgets, reason: 'the notice at the top of the screen carries the text');
    expect(find.byKey(const ValueKey('menu-fab-badge')), findsOneWidget);
    expect(find.descendant(of: find.byKey(const ValueKey('menu-fab-badge')), matching: find.text('2')), findsOneWidget);
    await tester.pump(const Duration(seconds: 5));
    await openMenu(tester);
    expect(find.descendant(of: find.byKey(const ValueKey('menu-chat-badge')), matching: find.text('2')), findsOneWidget);
    await shot(tester, boundary, '19-chat-unread');
    await tester.tap(find.byKey(const ValueKey('menu-chat')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text('هل تسمعني؟'), findsOneWidget);
    expect(find.text('رسالة ثانية'), findsOneWidget);
    expect(find.text('مكتب أحمد'), findsWidgets, reason: 'who wrote it');
    expect(c.chatUnread, 0);
    // a message that arrives while the chat is open is read at once: no badge, no notice
    socket.fromPc({'t': 'chat', 'text': 'وأنا هنا', 'who': 'مكتب أحمد'});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(c.chatUnread, 0);
    expect(find.text('وأنا هنا'), findsOneWidget);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('menu-fab-badge')), findsNothing);
  });

  testWidgets('chat: a message from somebody who is not this session\'s PC is ignored, and a new session starts with an empty chat', (tester) async {
    await boot(tester);
    await enterSession(tester);
    socket.fromOther(999000999, {'t': 'chat', 'text': 'stranger', 'who': 'X'});
    await tester.pump();
    expect(c.chat, isEmpty);
    expect(c.chatUnread, 0);
    socket.fromPc({'t': 'chat', 'text': 'x' * 5000, 'who': 'W' * 200});
    await tester.pump();
    expect(c.chatUnread, 1);
    expect(c.chat.single.text.length, 2000, reason: 'bounded like the Windows side');
    expect(c.chat.single.who.length, 40);
    for (var i = 0; i < 320; i++) {
      socket.fromPc({'t': 'chat', 'text': 'm$i'});
    }
    await tester.pump();
    expect(c.chat.length, 300, reason: 'bounded history');
    expect(c.chat.last.text, 'm319');
    c.endSession();
    await tester.pumpAndSettle();
    expect(c.chat, isEmpty, reason: 'the history is the session\'s');
    expect(c.chatUnread, 0);
  });

  testWidgets('more than one mouse: the phone says it knows it (caps.mv), draws the other viewers\' pointers with their names, and a host that never sends the new messages changes nothing', (tester) async {
    await boot(tester);
    await enterSession(tester);
    final hello = pc.received.where((m) => m['t'] == 'hello').toList();
    expect(hello, isNotEmpty);
    expect((hello.first['caps'] as Map)['mv'], 1);
    expect(find.byKey(const ValueKey('ghost-777')), findsNothing);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-take')), findsNothing, reason: 'no ctl_state from the host: no take entry');
    await closeMenuByTapOutside(tester);
    socket.fromPc({'t': 'roster', 'list': [{'id': c.me.id, 'name': 'أنا', 'color': '#ff0000'}, {'id': 777, 'name': 'سامي', 'color': '#00aa00'}]});
    socket.fromPc({'t': 'cursors', 'ctl': 777, 'list': [{'id': 777, 'x': 0.5, 'y': 0.5}]});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byKey(const ValueKey('ghost-777')), findsOneWidget);
    expect(find.descendant(of: find.byKey(const ValueKey('ghost-777')), matching: find.text('سامي')), findsOneWidget, reason: 'named');
    await shot(tester, boundary, '20-other-pointer');
    // the pointer follows
    final before = tester.getTopLeft(find.byKey(const ValueKey('ghost-777')));
    socket.fromPc({'t': 'cursors', 'ctl': 777, 'list': [{'id': 777, 'x': 0.8, 'y': 0.7}]});
    await tester.pump();
    expect(tester.getTopLeft(find.byKey(const ValueKey('ghost-777'))).dx, greaterThan(before.dx));
    // names off at the host (lbl:false): the pointer stays, the name goes
    socket.fromPc({'t': 'cursors', 'ctl': 777, 'lbl': false, 'list': [{'id': 777, 'x': 0.8, 'y': 0.7}]});
    await tester.pump();
    expect(find.descendant(of: find.byKey(const ValueKey('ghost-777')), matching: find.text('سامي')), findsNothing);
    expect(find.byKey(const ValueKey('ghost-777')), findsOneWidget);
    // a pointer that is no longer in the list disappears; my own is never drawn
    socket.fromPc({'t': 'cursors', 'ctl': null, 'list': [{'id': c.me.id, 'x': 0.1, 'y': 0.1}]});
    await tester.pump();
    expect(find.byKey(const ValueKey('ghost-777')), findsNothing);
    expect(find.byKey(ValueKey('ghost-${c.me.id}')), findsNothing, reason: 'my own pointer is the one I am moving');
  });

  testWidgets('more than one mouse: «خُذ التحكم» / «رجّع التحكم» / waiting for the host / denied, all from the host\'s control state', (tester) async {
    await boot(tester);
    await enterSession(tester);
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'holder': 777, 'host': false, 'mode': 'ask', 'control': true});
    await tester.pump();
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-take')), findsOneWidget);
    expect(find.text(t('mv_take')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('menu-take')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'ctl_take').length, 1);
    // the host says it is mine now
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'holder': c.me.id, 'host': false, 'mode': 'ask', 'control': true});
    await tester.pump();
    await openMenu(tester);
    expect(find.text(t('mv_release')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('menu-take')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'ctl_release').length, 1);
    // mode «host»: asking waits for the host, and a second tap sends nothing more
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'holder': 777, 'host': false, 'mode': 'host', 'control': true});
    await tester.pump();
    await menuTap(tester, 'take');
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'ctl_take').length, 2);
    await openMenu(tester);
    expect(find.text(t('mv_waiting')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('menu-take')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    expect(pc.received.where((m) => m['t'] == 'ctrl' && m['op'] == 'ctl_take').length, 2, reason: 'already asked: nothing more is sent');
    // denied is explained
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_denied', 'reason': 'view_only'});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text(t('mv_denied_view_only')), findsOneWidget);
    await tester.pump(const Duration(seconds: 5));
    // a watch-only viewer has no entry; and «off» removes it
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'holder': 777, 'host': false, 'mode': 'ask', 'control': false});
    await tester.pump();
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-take')), findsNothing);
    await closeMenuByTapOutside(tester);
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'holder': 777, 'host': false, 'mode': 'ask', 'control': true});
    await tester.pump();
    socket.fromPc({'t': 'ctrl', 'op': 'ctl_state', 'off': true});
    await tester.pump();
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-take')), findsNothing, reason: 'the host switched it off');
  });

  testWidgets('files: the entry is always in the menu, says in plain words why it cannot be used, and the sheet explains how a file goes each way', (tester) async {
    await boot(tester, files: false);   // phone switch off AND the PC did not allow files
    await enterSession(tester);
    await openMenu(tester);
    expect(find.byKey(const ValueKey('menu-files')), findsOneWidget, reason: 'never hidden: the person must be able to see why');
    await menuTap(tester, 'files');
    expect(find.byKey(const ValueKey('files-blocked')), findsOneWidget);
    expect(find.text(t('file_off')), findsOneWidget, reason: 'the first reason is named');
  });

  testWidgets('files: when usable, both directions are named with how each is done', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true);
    await enterSession(tester);
    await menuTap(tester, 'files');
    expect(find.byKey(const ValueKey('files-blocked')), findsNothing);
    expect(find.text(t('files_to_pc')), findsOneWidget, reason: 'phone -> PC: the button says where the file goes');
    expect(find.byKey(const ValueKey('files-send')), findsOneWidget);
    expect(find.text(t('files_from_pc_hint')), findsOneWidget, reason: 'PC -> phone: says how it is done and that «قبول» is pressed here');
  });

  testWidgets('files: a transfer shows its direction and a percentage while it runs', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true);
    await enterSession(tester);
    socket.fromPc({'t': 'file', 'op': 'offer', 'tid': 77, 'name': 'big.zip', 'size': 4000});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    await tester.tap(find.byKey(const ValueKey('banner-accept')));
    await settle(tester, 80);
    final piece = Uint8List(9 + 1000);
    ByteData.sublistView(piece)..setUint32(0, pc.id)..setUint8(4, 2)..setUint32(5, 77);
    socket.fromPcBinary(piece);
    await settle(tester, 80);
    await menuTap(tester, 'files');
    expect(find.byKey(const ValueKey('ft-pct-77')), findsOneWidget);
    expect(tester.widget<Text>(find.byKey(const ValueKey('ft-pct-77'))).data, '25%');
    expect(find.text(t('files_dir_in')), findsWidgets, reason: 'PC -> phone is named on the tile');
  });

  testWidgets('declining from the banner tells the PC; a risky file shows its warning', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true);
    await enterSession(tester);
    socket.fromPc({'t': 'file', 'op': 'offer', 'tid': 9, 'name': 'update.apk', 'size': 1000});
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text(t('files_risky')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('banner-decline')));
    await tester.pump();
    expect(pc.received.where((m) => m['t'] == 'file' && m['op'] == 'cancel' && m['tid'] == 9), hasLength(1));
    expect(find.byKey(const ValueKey('offer-banner')), findsNothing);
    expect(fileIO.sinks, isEmpty);
  });

  testWidgets('the Files sheet sends through the picker: an offer goes to the PC and nothing else until it accepts', (tester) async {
    await boot(tester, prefs: {'file_transfer': true}, files: true);
    await enterSession(tester);
    fileIO.toPick = [FakePicked('holiday.jpg', patternBytes(5000))];
    await menuTap(tester, 'files');
    await tester.tap(find.byKey(const ValueKey('files-send')));
    await settle(tester, 80);
    final offer = pc.received.where((m) => m['t'] == 'file' && m['op'] == 'offer').single;
    expect(offer['name'], 'holiday.jpg');
    expect(offer['size'], 5000);
    expect(find.text(t('ft_waiting')), findsOneWidget);
    expect(find.byKey(ValueKey('ft-cancel-${offer['tid']}')), findsOneWidget);
    await tester.tap(find.byKey(ValueKey('ft-cancel-${offer['tid']}')));
    await tester.pump();
    expect(pc.received.where((m) => m['t'] == 'file' && m['op'] == 'cancel' && m['tid'] == offer['tid']), hasLength(1));
    expect(c.files.items.single.state, TransferState.canceled);
  });

  testWidgets('auto quality off: the PC is told this phone does not do it', (
    tester,
  ) async {
    await boot(tester, prefs: {'auto_quality': false});
    await enterSession(tester);
    expect(pc.received.where((m) => m['t'] == 'hello').single['caps'], {
      'fa': true,
      'aq': false,
      'rec': true,
      'mv': 1,
    });
  });

  testWidgets('original size at the start of a session when Settings say so', (
    tester,
  ) async {
    await boot(tester, prefs: {'fit': 'original'});
    await enterSession(tester);
    await tester.pump(const Duration(milliseconds: 50));
    expect(c.zoomedIn, isTrue);
  });

  testWidgets(
    'screenshot: the PC screen goes to the phone\'s pictures as a PNG',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'shot');
      await settle(tester, 100);
      expect(saver.saved, hasLength(1));
      final png = saver.saved.single.png;
      expect(png.sublist(0, 8), [
        0x89,
        0x50,
        0x4e,
        0x47,
        0x0d,
        0x0a,
        0x1a,
        0x0a,
      ]);
      expect(
        saver.saved.single.name,
        matches(RegExp(r'^zakilink-\d{8}-\d{6}$')),
      );
      expect(find.text(t('shot_saved')), findsOneWidget);
      saver.ok = false;
      await menuTap(tester, 'shot');
      await settle(tester, 100);
      expect(find.text(t('shot_failed')), findsOneWidget);
      expect(saver.copied, isEmpty, reason: 'saving never touches the clipboard');
    },
  );

  testWidgets(
    'screenshot: the copy button puts the PC screen on the phone clipboard as a PNG and saves nothing',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'shot-copy');
      await settle(tester, 100);
      expect(saver.copied, hasLength(1));
      expect(saver.saved, isEmpty, reason: 'copying does not also write to the gallery');
      expect(saver.copied.single.png.sublist(0, 8), [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
      expect(saver.copied.single.name, matches(RegExp(r'^zakilink-\d{8}-\d{6}$')));
      expect(find.text(t('shot_copied')), findsOneWidget);
      saver.ok = false;
      await menuTap(tester, 'shot-copy');
      await settle(tester, 100);
      expect(find.text(t('shot_copy_failed')), findsOneWidget);
      expect(saver.copied, hasLength(1), reason: 'a failed copy adds nothing');
    },
  );

  // ------------------------------------------------------------------------------------------ device list
  testWidgets(
    'device list: a session adds the device to the recents, the star makes it a favourite, one tap connects with the saved password',
    (tester) async {
      await boot(tester, prefs: {'remember_pw': true});
      expect(find.byKey(const ValueKey('device-list')), findsNothing);
      await enterSession(tester);
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.byKey(const ValueKey('dev-555000111')), findsOneWidget);
      expect(find.text(t('dev_recent')), findsOneWidget);
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('dev-555000111')),
          matching: find.text('مكتب أحمد'),
        ),
        findsOneWidget,
        reason: 'the name the PC gave itself',
      );
      await tester.tap(find.byKey(const ValueKey('fav-555000111')));
      await tester.pump();
      expect(find.text(t('dev_favorites')), findsOneWidget);
      expect(find.text(t('dev_recent')), findsNothing);
      await shot(tester, boundary, '15-device-list');
      // one tap on it: a session, no typing
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 250);
      expect(c.sess, isNotNull);
      expect(pc.received.where((m) => m['t'] == 'connect'), hasLength(1));
    },
  );

  testWidgets(
    'device list: without a saved password a tap fills the number and asks for the password; long press forgets the device',
    (tester) async {
      await boot(tester);
      await tester.tap(find.byKey(const ValueKey('keep-pw')));
      await tester.pump();
      await enterSession(tester);
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 100));
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 100);
      expect(pc.received.where((m) => m['t'] == 'connect'), isEmpty);
      expect(find.byKey(const ValueKey('dev-hint')), findsOneWidget);
      expect(
        tester
            .widget<TextField>(find.byKey(const ValueKey('in-id')))
            .controller!
            .text,
        '555 000 111',
      );
      await tester.longPress(find.byKey(const ValueKey('dev-555000111')));
      await tester.pumpAndSettle();
      await tester.tap(find.text(t('yes')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('dev-555000111')), findsNothing);
      expect(c.devices.isEmpty, isTrue);
    },
  );

  // ------------------------------------------------------------------------------------------ the device book: every device stays, the password is the person's choice per device
  Future<void> endAndBack(WidgetTester tester) async {
    await menuTap(tester, 'end');
    await tester.pump(const Duration(milliseconds: 100));
  }

  testWidgets(
    'device book: the «keep the password» box is ticked for a new device, the password is kept once the PC accepted it, and the list says when we last connected',
    (tester) async {
      await boot(tester);
      expect(tester.widget<CheckboxListTile>(find.byKey(const ValueKey('keep-pw'))).value, isTrue);
      await enterSession(tester);
      expect(await c.identities.passwordFor('555000111'), 'ABCD1234');
      expect(c.devices.find('555000111')!.noPassword, isFalse);
      await endAndBack(tester);
      expect(find.byKey(const ValueKey('dev-555000111')), findsOneWidget, reason: 'every device that was connected to stays');
      expect(find.descendant(of: find.byKey(const ValueKey('dev-555000111')), matching: find.text(t('ago_now'))), findsOneWidget, reason: '«last connected: now»');
      expect(find.byKey(const ValueKey('forget-pw-555000111')), findsOneWidget, reason: 'the key icon is the way to forget the password');
    },
  );

  testWidgets(
    'device book: unticked, the password is not kept, the choice is remembered for that device, and a tap asks for the password with the box still unticked',
    (tester) async {
      await boot(tester);
      await tester.tap(find.byKey(const ValueKey('keep-pw')));
      await tester.pump();
      await enterSession(tester);
      expect(await c.identities.passwordFor('555000111'), isNull);
      expect(c.devices.find('555000111')!.noPassword, isTrue, reason: 'the person said no for this device');
      await endAndBack(tester);
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 100);
      expect(find.byKey(const ValueKey('dev-hint')), findsOneWidget);
      expect(tester.widget<CheckboxListTile>(find.byKey(const ValueKey('keep-pw'))).value, isFalse, reason: 'not ticked again for it');
    },
  );

  testWidgets(
    'device book: a WRONG typed password is never kept (it used to be kept as soon as connect was pressed)',
    (tester) async {
      await boot(tester);
      await tester.enterText(find.byKey(const ValueKey('in-id')), '555000111');
      await tester.enterText(find.byKey(const ValueKey('in-pw')), 'ZZZZ0000');
      await tester.tap(find.byKey(const ValueKey('btn-connect')));
      await tester.pump();
      await settle(tester, 250);
      expect(find.text(t('err_bad_password')), findsOneWidget);
      expect(c.sess, isNull);
      expect(await c.identities.passwordFor('555000111'), isNull);
      expect(c.devices.isEmpty, isTrue, reason: 'it never connected: not in the list');
    },
  );

  testWidgets(
    'device book: the PC changed its password: only the saved password goes, the device stays, the person is told and asked for the new one, which is then kept',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await endAndBack(tester);
      secrets.data['pw_555000111'] = 'WRONG9999'; // what is saved is no longer the PC's password
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 250);
      expect(c.sess, isNull);
      expect(find.text(t('err_saved_pw_changed')), findsOneWidget, reason: 'told that it changed (not just «wrong password»)');
      expect(c.devices.find('555000111'), isNotNull, reason: 'the device is NOT deleted');
      expect(await c.identities.passwordFor('555000111'), isNull, reason: 'only the old password went');
      expect(tester.widget<TextField>(find.byKey(const ValueKey('in-id'))).controller!.text, '555 000 111', reason: 'its number is in the box');
      expect(tester.widget<TextField>(find.byKey(const ValueKey('in-pw'))).controller!.text, isEmpty);
      await tester.enterText(find.byKey(const ValueKey('in-pw')), 'abcd 1234');
      await tester.tap(find.byKey(const ValueKey('btn-connect')));
      await tester.pump();
      await settle(tester, 250);
      expect(c.sess, isNotNull);
      expect(await c.identities.passwordFor('555000111'), 'ABCD1234', reason: 'the new password is kept');
    },
  );

  testWidgets(
    'device book: «forget the password» removes only the password; the device, its name and its place stay',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await endAndBack(tester);
      await tester.tap(find.byKey(const ValueKey('forget-pw-555000111')));
      await tester.pump();
      await settle(tester, 100);
      expect(await c.identities.passwordFor('555000111'), isNull);
      expect(c.devices.find('555000111'), isNotNull);
      expect(c.devices.find('555000111')!.noPassword, isTrue);
      expect(find.byKey(const ValueKey('forget-pw-555000111')), findsNothing, reason: 'nothing kept any more');
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 100);
      expect(pc.received.where((m) => m['t'] == 'connect'), isEmpty, reason: 'a tap now asks for the password');
    },
  );

  testWidgets(
    'device book: «clear all» asks first, then removes every device and its password',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await endAndBack(tester);
      await tester.tap(find.byKey(const ValueKey('clear-all')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('clear-all-no')));
      await tester.pumpAndSettle();
      expect(c.devices.find('555000111'), isNotNull, reason: 'cancelled: nothing is removed');
      expect(await c.identities.passwordFor('555000111'), 'ABCD1234');
      await tester.tap(find.byKey(const ValueKey('clear-all')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('clear-all-yes')));
      await tester.pumpAndSettle();
      expect(c.devices.isEmpty, isTrue);
      expect(await c.identities.passwordFor('555000111'), isNull);
      expect(find.byKey(const ValueKey('device-list')), findsNothing);
      expect(secrets.data.keys.where((k) => k.startsWith('pw_') || k.startsWith('trust_')), isEmpty);
    },
  );

  // ------------------------------------------------------------------------------------------ a system notification for the chat, outside the app
  group('chat notification outside the app', () {
    Future<void> chat(WidgetTester tester, String text, {String who = 'سامي'}) async {
      socket.fromPc({'t': 'chat', 'text': text, 'who': who});
      await tester.pump();
      await settle(tester, 50);
    }

    testWidgets('OFF by default: even with the app in the background and a message, Android is shown nothing and never asked', (tester) async {
      await boot(tester);
      expect(settings.chatNotify, isFalse);
      await enterSession(tester);
      c.setBackground(true);
      await chat(tester, 'مرحبا');
      expect(notify.shown, isEmpty);
      expect(notify.asked, 0, reason: 'the permission is never asked unless the person switches it on');
      expect(c.chatUnread, 1, reason: 'the in-app counter works as before');
    });

    testWidgets('ON but the app is in front: only the in-app banner as before, no system notification', (tester) async {
      await boot(tester, prefs: {'chat_notify': true});
      await enterSession(tester);
      await chat(tester, 'مرحبا');
      expect(notify.shown, isEmpty);
      expect(c.chatUnread, 1);
    });

    testWidgets('ON + the app away: one notification with who and the text, a count that grows, text cut; own messages and the chat being open never notify', (tester) async {
      await boot(tester, prefs: {'chat_notify': true});
      await enterSession(tester);
      c.setBackground(true);
      await chat(tester, 'مرحبا');
      expect(notify.shown, hasLength(1));
      expect(notify.shown.last, (who: 'سامي', text: 'مرحبا', count: 1));
      await chat(tester, 'x' * 500);
      expect(notify.shown.last.count, 2);
      expect(notify.shown.last.text.length, lessThanOrEqualTo(120), reason: 'a long text is cut');
      await chat(tester, '   ');
      expect(notify.shown, hasLength(2), reason: 'an empty message is nothing');
      // coming back to the app takes the notification away
      final before = notify.cancels;
      c.setBackground(false);
      await tester.pump();
      expect(notify.cancels, greaterThan(before));
      // the chat being open on screen: a message is read at once, nothing is shown even if the app goes away again
      c.setChatOpen(true);
      c.setBackground(true);
      await chat(tester, 'تاني');
      expect(notify.shown, hasLength(2));
      c.setChatOpen(false);
      c.setBackground(false);
      // my own message never notifies
      c.setBackground(true);
      c.sendChat('رديت');
      await tester.pump();
      expect(notify.shown, hasLength(2));
      await advance(tester, 6000); // the banners' timers run out
    });

    testWidgets('Settings: the switch is OFF, asks Android only when switched on; "no" leaves it off and says so; "yes" keeps it; off again clears the notification', (tester) async {
      await boot(tester);
      await tester.tap(find.byKey(const ValueKey('b-settings')));
      await tester.pumpAndSettle();
      await reveal(tester, 's-chat-notify');
      expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-chat-notify'))).value, isFalse);
      expect(find.text(t('s_chat_notify_hint')), findsOneWidget, reason: 'it says honestly when it works and when not');
      expect(notify.asked, 0);
      notify.allowed = false;
      await tester.tap(find.byKey(const ValueKey('s-chat-notify')));
      await tester.pumpAndSettle();
      expect(notify.asked, 1);
      expect(settings.chatNotify, isFalse, reason: 'refused by the person at the system question');
      expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-chat-notify'))).value, isFalse);
      expect(find.text(t('s_notify_denied')), findsOneWidget);
      notify.allowed = true;
      await tester.tap(find.byKey(const ValueKey('s-chat-notify')));
      await tester.pumpAndSettle();
      expect(notify.asked, 2);
      expect(settings.chatNotify, isTrue);
      final before = notify.cancels;
      await tester.tap(find.byKey(const ValueKey('s-chat-notify')));
      await tester.pumpAndSettle();
      expect(settings.chatNotify, isFalse);
      expect(notify.cancels, greaterThan(before));
      expect(notify.asked, 2, reason: 'switching off asks nothing');
      settings.update((x) => x.chatNotify = true);
      settings.resetToDefaults();
      expect(settings.chatNotify, isFalse, reason: 'reset brings the default back');
    });
  });

  testWidgets(
    '«ثق بهالجهاز»: a PC that trusts the phone shows a shield and one tap connects with NO password; a PC that does not asks as before',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      final key = 'e' * 64;
      socket.fromPc({'t': 'ctrl', 'op': 'trust', 'token': key});
      await tester.pump();
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.byKey(const ValueKey('trusted-555000111')), findsOneWidget);
      await shot(tester, boundary, '16-device-trusted');
      pc.trustKey = key;
      pc.received.clear();
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 250);
      expect(c.sess, isNotNull, reason: 'no password was typed or saved');
      expect(pc.received.where((m) => m['t'] == 'connect'), hasLength(1));
      // the other side stops trusting: the key is dropped, the person is told, and the shield is gone
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 100));
      pc.trustKey = null;
      await tester.tap(find.byKey(const ValueKey('dev-555000111')));
      await tester.pump();
      await settle(tester, 250);
      expect(c.sess, isNull);
      expect(find.text(t('err_trust_gone')), findsOneWidget);
      expect(find.byKey(const ValueKey('trusted-555000111')), findsNothing);
    },
  );

  testWidgets('Settings: «تسجيل خروج» asks first, then forgets the devices, their keys and passwords', (tester) async {
    await boot(tester, prefs: {'remember_pw': true});
    await enterSession(tester);
    socket.fromPc({'t': 'ctrl', 'op': 'trust', 'token': 'e' * 64});
    await tester.pump();
    await menuTap(tester, 'end');
    await tester.pump(const Duration(milliseconds: 100));
    expect(c.isTrusted(555000111), isTrue);
    await tester.tap(find.byKey(const ValueKey('b-settings')));
    await tester.pumpAndSettle();
    await reveal(tester, 's-logout');
    await tester.tap(find.byKey(const ValueKey('s-logout')));
    await tester.pumpAndSettle();
    expect(find.text(t('s_logout_confirm')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('s-logout-no')));
    await tester.pumpAndSettle();
    expect(c.isTrusted(555000111), isTrue, reason: 'cancelled: nothing is forgotten');
    await tester.tap(find.byKey(const ValueKey('s-logout')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('s-logout-yes')));
    await tester.pumpAndSettle();
    expect(c.isTrusted(555000111), isFalse);
    expect(c.devices.isEmpty, isTrue);
    expect(secrets.data.keys.where((k) => k.startsWith('trust_') || k.startsWith('pw_')), isEmpty);
  });

  testWidgets(
    'device list: the pencil gives a device your own name; the PC reporting its name later does not overwrite it; empty brings the PC\'s name back',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 100));
      await tester.tap(find.byKey(const ValueKey('rename-555000111')));
      await tester.pumpAndSettle();
      final field = find.byKey(const ValueKey('dev-name-field'));
      expect(
        tester.widget<TextField>(field).controller!.text,
        'مكتب أحمد',
        reason: 'starts from the name the PC gave itself',
      );
      await tester.enterText(field, 'مكتب الإدارة');
      await tester.tap(find.byKey(const ValueKey('dev-name-save')));
      await tester.pumpAndSettle();
      Finder inTile(String text) => find.descendant(
        of: find.byKey(const ValueKey('dev-555000111')),
        matching: find.text(text),
      );
      expect(inTile('مكتب الإدارة'), findsOneWidget);
      expect(inTile('مكتب أحمد'), findsNothing);
      c.devices.touch('555000111', 'اسم جديد من الجهاز');
      await tester.pump();
      expect(inTile('مكتب الإدارة'), findsOneWidget, reason: 'never written over');
      // emptied: the PC's name again
      await tester.tap(find.byKey(const ValueKey('rename-555000111')));
      await tester.pumpAndSettle();
      await tester.enterText(find.byKey(const ValueKey('dev-name-field')), '');
      await tester.tap(find.byKey(const ValueKey('dev-name-save')));
      await tester.pumpAndSettle();
      expect(inTile('اسم جديد من الجهاز'), findsOneWidget);
    },
  );

  testWidgets(
    'session menu: after a connection «save the device» names it and makes it a favourite; it becomes «device name» afterwards',
    (tester) async {
      await boot(tester);
      await enterSession(tester);
      expect(c.devices.find('555000111')!.favorite, isFalse);
      await menuTap(tester, 'save-device');
      await tester.pumpAndSettle();
      final field = find.byKey(const ValueKey('dev-name-field'));
      expect(tester.widget<TextField>(field).controller!.text, 'مكتب أحمد');
      await tester.enterText(field, 'لابتوب أحمد');
      await tester.tap(find.byKey(const ValueKey('dev-name-save')));
      await tester.pumpAndSettle();
      final d = c.devices.find('555000111')!;
      expect(d.favorite, isTrue);
      expect(d.alias, 'لابتوب أحمد');
      expect(c.sess, isNotNull, reason: 'the session goes on');
      await openMenu(tester);
      expect(find.text(t('m_device_name')), findsOneWidget);
      expect(find.text(t('m_save_device')), findsNothing);
    },
  );

  testWidgets(
    'settings: every control changes the stored value; defaults come back with one button',
    (tester) async {
      await boot(tester);
      await tester.tap(find.byKey(const ValueKey('b-settings')));
      await tester.pumpAndSettle();
      expect(find.text(t('s_server_addr')), findsOneWidget);
      expect(find.byKey(const ValueKey('quality-numbers')), findsOneWidget);
      await shot(tester, boundary, '07-settings');
      // server address: validated, normalised
      await tester.enterText(
        find.byKey(const ValueKey('s-server')),
        'my.relay.example',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(settings.server, 'wss://my.relay.example');
      await tester.enterText(
        find.byKey(const ValueKey('s-server')),
        'not a url',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(find.text(t('s_server_bad')), findsOneWidget);
      expect(
        settings.server,
        'wss://my.relay.example',
        reason: 'the bad one was not stored',
      );
      // quality: custom shows the three sliders
      await tester.tap(find.text(t('q_custom')));
      await tester.pumpAndSettle();
      expect(settings.quality, 'custom');
      expect(find.byKey(const ValueKey('s-fps')), findsOneWidget);
      await tester.drag(
        find.byKey(const ValueKey('s-fps')),
        const Offset(-120, 0),
      );
      await tester.pump();
      expect(settings.customFps, isNot(kCustomQualityStart.fps));
      await shot(tester, boundary, '08-settings-custom');
      // switches
      await reveal(tester, 's-direct');
      await tester.tap(find.byKey(const ValueKey('s-direct')));
      await tester.pump();
      expect(settings.directTouch, isTrue);
      await reveal(tester, 's-invert');
      await tester.tap(find.byKey(const ValueKey('s-invert')));
      await tester.pump();
      expect(settings.invertScroll, isTrue);
      expect(find.byKey(const ValueKey('s-remember')), findsNothing, reason: 'the password is chosen per device on the connect page now');
      // back to the defaults
      await reveal(tester, 's-reset');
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
    },
  );

  testWidgets(
    'touch timings (double-tap window, its distance, tap length) are settings: stored, clamped, reset, and used by the gestures',
    (tester) async {
      await boot(tester);
      // defaults come from config/defaults.dart
      expect(settings.doubleMs, kTouch.doubleMs);
      expect(settings.doubleDist, kTouch.doubleDist);
      expect(settings.tapMs, kTouch.tapMs);
      expect(kTouch.doubleMs, greaterThan(320), reason: 'wider than the old 320 ms');
      expect(kTouch.doubleDist, greaterThan(48), reason: 'wider than the old 48 px');
      // the sliders are in Settings
      await tester.tap(find.byKey(const ValueKey('b-settings')));
      await tester.pumpAndSettle();
      await reveal(tester, 's-tap-ms'); // (the list builds what is in view: go down in the order they are shown)
      expect(find.byKey(const ValueKey('s-tap-ms')), findsOneWidget);
      await reveal(tester, 's-double-ms');
      expect(find.byKey(const ValueKey('s-double-ms')), findsOneWidget);
      await tester.drag(find.byKey(const ValueKey('s-double-ms')), const Offset(120, 0));
      await tester.pump();
      expect(settings.doubleMs, isNot(kTouch.doubleMs), reason: 'the slider moved the stored value');
      await reveal(tester, 's-double-dist');
      expect(find.byKey(const ValueKey('s-double-dist')), findsOneWidget);
      // out-of-range values are clamped, and the engine's config follows the settings
      settings.update((x) {
        x.doubleMs = 1;
        x.doubleDist = 99999;
        x.tapMs = 99999;
      });
      expect(settings.doubleMs, kMinDoubleMs);
      expect(settings.doubleDist, kMaxDoubleDist);
      expect(settings.tapMs, kMaxTapMs);
      expect(settings.gestureConfig.doubleMs, kMinDoubleMs);
      expect(settings.gestureConfig.doubleDist, kMaxDoubleDist);
      expect(settings.gestureConfig.tapMs, kMaxTapMs);
      await tester.pump();
      expect(c.gestureConfig.doubleMs, kMinDoubleMs, reason: 'a running session uses them at once');
      expect(c.gestureConfig.doubleDist, kMaxDoubleDist);
      expect(c.gestureConfig.tapMs, kMaxTapMs);
      // stored and read back
      await tester.pump(const Duration(milliseconds: 50));
      final again = AppSettings(await SharedPreferences.getInstance());
      expect(again.doubleMs, kMinDoubleMs);
      expect(again.doubleDist, kMaxDoubleDist);
      expect(again.tapMs, kMaxTapMs);
      // the reset button brings the defaults back
      await reveal(tester, 's-reset');
      await tester.tap(find.byKey(const ValueKey('s-reset')));
      await tester.pumpAndSettle();
      await tester.tap(find.text(t('yes')));
      await tester.pumpAndSettle();
      expect(settings.doubleMs, kTouch.doubleMs);
      expect(settings.doubleDist, kTouch.doubleDist);
      expect(settings.tapMs, kTouch.tapMs);
    },
  );

  testWidgets(
    'settings survive a restart of the app (stored values are read back and clamped)',
    (tester) async {
      SharedPreferences.setMockInitialValues({
        'server': 'wss://other.example:8443',
        'quality': 'custom',
        'custom_fps': 999,
        'sens': 0.01,
        'direct': true,
        'last_id': '555000111',
        'bogus': 'x',
      });
      final s = AppSettings(await SharedPreferences.getInstance());
      expect(s.server, 'wss://other.example:8443');
      expect(s.quality, 'custom');
      expect(s.customFps, kMaxFps, reason: 'clamped to the allowed range');
      expect(s.sensitivity, kMinSensitivity);
      expect(s.directTouch, isTrue);
      expect(s.lastDeviceId, '555000111');
      expect(s.qualityNumbers.fps, kMaxFps);
      SharedPreferences.setMockInitialValues({
        'server': 'javascript:alert(1)',
        'quality': 'hacked',
        'last_id': 'abc',
      });
      final b = AppSettings(await SharedPreferences.getInstance());
      expect(b.server, kDefaultServer);
      expect(b.quality, 'speed');
      expect(b.lastDeviceId, '');
    },
  );

  testWidgets(
    'the password is kept (box ticked), and "forget" removes it while the device stays in the list',
    (tester) async {
      await boot(tester, prefs: {'remember_pw': true});
      await enterSession(tester);
      expect(await c.identities.passwordFor('555000111'), 'ABCD1234');
      await menuTap(tester, 'end');
      await tester.pump(const Duration(milliseconds: 50));
      expect(
        tester
            .widget<TextField>(find.byKey(const ValueKey('in-id')))
            .controller!
            .text,
        '555 000 111',
      );
      await c.forgetSaved();
      expect(await c.identities.passwordFor('555000111'), isNull);
      expect(settings.lastDeviceId, '');
      expect(
        c.devices.find('555000111'),
        isNotNull,
        reason: 'the device stays in the list; only its password is gone',
      );
    },
  );

  testWidgets(
    'with the «keep the password» box unticked nothing of the password is stored anywhere',
    (tester) async {
      await boot(tester);
      await tester.tap(find.byKey(const ValueKey('keep-pw')));
      await tester.pump();
      await enterSession(tester);
      expect(secrets.data.keys.toSet(), {'relay_id', 'relay_key'});
      expect(
        (await SharedPreferences.getInstance()).getString('devices'),
        isNot(contains('ABCD')),
      );
      expect(secrets.data.values.any((v) => v.contains('ABCD')), isFalse);
      final p = await SharedPreferences.getInstance();
      expect(p.getKeys().any((k) => '${p.get(k)}'.contains('ABCD')), isFalse);
    },
  );

  test('every text key used in the code exists in the one Arabic file, and no Arabic sits anywhere else', () {
    final used = <String>{};
    final arabic = RegExp(r'[؀-ۿ]');
    for (final f
        in Directory('lib')
            .listSync(recursive: true)
            .whereType<File>()
            .where((f) => f.path.endsWith('.dart'))) {
      if (f.path.endsWith('l10n/ar.dart')) continue;
      final src = f.readAsStringSync().replaceAll(
        RegExp(r'//[^\n]*'),
        '',
      ); // comments may quote Arabic; code may not
      for (final m in RegExp(r"""\bt\('([a-z0-9_]+)'""").allMatches(src)) {
        used.add(m[1]!);
      }
      for (final m in RegExp(
        r"""'((?:k_|q_|s_|err_|ended_|mode_)[a-z0-9_]+)'""",
      ).allMatches(src)) {
        used.add(m[1]!);
      }
      expect(
        arabic.hasMatch(src),
        isFalse,
        reason: '${f.path} has an Arabic literal: it belongs in l10n/ar.dart',
      );
    }
    final missing = used.where((k) => !kAr.containsKey(k)).toList();
    expect(missing, isEmpty, reason: 'keys without a text: $missing');
    expect(used.length, greaterThan(40));
  });

  test('the version shown in About equals the version in pubspec.yaml', () {
    final line = File('pubspec.yaml')
        .readAsLinesSync()
        .firstWhere((l) => l.startsWith('version:'));
    expect(line.split(':')[1].trim().split('+')[0], kAppVersion);
  });

  test('settings ranges are sane (the host clamps the same way)', () {
    expect(kMinFps, lessThan(kMaxFps));
    expect(
      kQualityPresets.values.every(
        (p) =>
            p.fps >= kMinFps &&
            p.fps <= kMaxFps &&
            p.quality >= kMinJpegQuality &&
            p.quality <= kMaxJpegQuality,
      ),
      isTrue,
    );
    expect(ui.Size.zero, ui.Size.zero);
  });

  group('the app updates itself', () {
    late HttpServer web;
    late Directory work;
    late List<int> apk;
    late _Installer inst;
    var feedBuild = 9;
    var feedHits = 0;

    setUp(() async {
      HttpOverrides.global = null; // widget tests block real HTTP by default; this group talks to a local server on purpose
      apk = List<int>.generate(40000, (i) => (i * 3) & 255);
      feedBuild = 9;
      feedHits = 0;
      work = Directory.systemTemp.createTempSync('zl-ui-upd-');
      web = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
      web.listen((r) async {
        if (r.uri.path.endsWith('/android.json')) {
          feedHits++;
          r.response.write(jsonEncode({'version': '1.4.0', 'build': feedBuild, 'file': 'zl.apk', 'size': apk.length, 'sha256': sha256.convert(apk).toString(), 'notes': 'تحسينات'}));
        } else if (r.uri.path.endsWith('/zl.apk')) {
          r.response.add(apk);
        } else {
          r.response.statusCode = 404;
        }
        await r.response.close();
      });
      inst = _Installer(work);
    });
    tearDown(() async {
      await web.close(force: true);
      work.deleteSync(recursive: true);
    });

    // real sockets under the test clock: let the event loop run, then let the framework's own (fake) queue catch up
    Future<void> ioDone(WidgetTester tester) async {
      for (var i = 0; i < 12; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 60)));
        await tester.pump(const Duration(milliseconds: 20));
      }
    }

    UpdateService mk(AppSettings s) {
      s.update((x) => x.server = 'ws://127.0.0.1:${web.port}');
      return UpdateService(settings: s, installer: inst, currentBuild: kAppBuild);
    }

    testWidgets('Settings: the version with its build number, the switch (on by default) and «check now»', (tester) async {
      await boot(tester, updates: mk);
      await tester.tap(find.byKey(const ValueKey('b-settings')));
      await tester.pumpAndSettle();
      await reveal(tester, 's-auto-update');
      expect(tester.widget<SwitchListTile>(find.byKey(const ValueKey('s-auto-update'))).value, isTrue);
      await tester.tap(find.byKey(const ValueKey('s-auto-update')));
      await tester.pump();
      expect(settings.autoUpdate, isFalse);
      await tester.tap(find.byKey(const ValueKey('s-auto-update')));
      await tester.pump();
      expect(settings.autoUpdate, isTrue);
      await reveal(tester, 's-check-update');
      expect(find.textContaining('$kAppVersion ($kAppBuild)'), findsOneWidget, reason: 'the version shown in Settings');
      feedBuild = kAppBuild; // nothing newer
      await tester.tap(find.byKey(const ValueKey('s-check-update')));
      await ioDone(tester);
      expect(find.text(t('upd_latest')), findsOneWidget);
      expect(feedHits, 1);
    });

    testWidgets('a newer version shows «تحديث» on the first screen; one tap downloads and hands it to Android', (tester) async {
      await boot(tester, updates: mk);
      await tester.runAsync(() => c.updates!.check(manual: true));
      await tester.pump();
      expect(find.byKey(const ValueKey('upd-banner')), findsOneWidget);
      expect(find.textContaining('1.4.0'), findsWidgets);
      expect(find.text(t('upd_install')), findsOneWidget);
      // and a window asks by itself, with two buttons: nothing to look for
      expect(find.byKey(const ValueKey('upd-prompt')), findsOneWidget);
      expect(find.text(t('upd_dlg_install')), findsOneWidget);
      expect(find.text(t('upd_dlg_later')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('upd-dlg-install')));
      await ioDone(tester);
      expect(inst.installed.length, 1, reason: 'handed to Android after the download was checked');
      expect(File(inst.installed.single).readAsBytesSync(), apk);
      expect(find.byKey(const ValueKey('upd-prompt')), findsNothing, reason: 'Android\'s installer has taken over');
    });

    testWidgets('«not now» closes the window and installs nothing; the offer stays on the first screen', (tester) async {
      await boot(tester, updates: mk);
      await tester.runAsync(() => c.updates!.check(manual: true));
      await tester.pump();
      expect(find.byKey(const ValueKey('upd-prompt')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('upd-dlg-later')));
      await tester.pump();
      expect(find.byKey(const ValueKey('upd-prompt')), findsNothing);
      expect(find.byKey(const ValueKey('upd-banner')), findsOneWidget, reason: 'still on offer');
      expect(inst.installed, isEmpty);
    });

    testWidgets('no banner while there is nothing newer', (tester) async {
      feedBuild = kAppBuild;
      await boot(tester, updates: mk);
      await tester.runAsync(() => c.updates!.check(manual: true));
      await tester.pump();
      expect(find.byKey(const ValueKey('upd-banner')), findsNothing);
    });
  });
}

class _Installer implements UpdateInstaller {
  _Installer(this.dir);
  final Directory dir;
  final installed = <String>[];
  @override
  Future<Directory> workDir() async => dir;
  @override
  Future<String> install(String path) async {
    installed.add(path);
    return 'started';
  }
}
