// The app's viewer against the REAL relay (desklink/server/server.js) and a fake host: handshake, rejection reasons,
// pictures + flow acknowledgements, mouse and keyboard messages, quality config, link loss and resume, ending.
@TestOn('vm')
library;

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' show Rect;

import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/platform_io.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/relay.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';
import 'package:zaki_link_mobile/l10n/ar.dart';

import 'support/fake_host.dart';
import 'support/relay_process.dart';

Future<void> until(bool Function() cond, {Duration timeout = const Duration(seconds: 8), String what = 'condition'}) async {
  final end = DateTime.now().add(timeout);
  while (!cond()) {
    if (DateTime.now().isAfter(end)) throw TimeoutException('timed out waiting for $what');
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  HttpOverrides.global = null; // the test binding fakes HTTP (status 400); these tests talk to a real relay on loopback
  final skip = RelayProcess.available ? null : 'node is not installed';
  late RelayProcess relay;
  late FakeHost host;
  late ViewerController v;
  late AppSettings settings;
  late SharedPreferences prefs;
  late MemorySecretStore secrets;
  final notices = <Notice>[];
  WebSocket? lastSocket;
  var hostCounter = 0;

  Future<ViewerController> makeViewer({Duration? updateRetryEvery}) async {
    SharedPreferences.setMockInitialValues({'server': relay.url});
    prefs = await SharedPreferences.getInstance();
    settings = AppSettings(prefs);
    secrets = MemorySecretStore();
    final c = ViewerController(
      settings: settings,
      identities: IdentityStore(secrets),
      prefs: prefs,
      connector: (url) async => lastSocket = await WebSocket.connect(url),
      updateRetryEvery: updateRetryEvery ?? const Duration(milliseconds: 150),
      pasteDelay: const Duration(milliseconds: 20),
    );
    c.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    c.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    c.notices.listen(notices.add);
    await c.start();
    await until(() => c.online, what: 'registered at the relay');
    return c;
  }

  Future<void> connected() async {
    v.connect(fmtId(host.id), ' abcd 1234 ');
    await until(() => v.sess != null, what: 'a session');
  }

  setUpAll(() async {
    if (skip == null) relay = await RelayProcess.start();
  });
  tearDownAll(() async {
    if (skip == null) await relay.stop();
  });
  setUp(() async {
    if (skip != null) return;
    notices.clear();
    host = FakeHost(relay.url, id: 555000000 + (++hostCounter)); // a new id per test: sessions left by an earlier test must not leak into this one
    await host.start();
    v = await makeViewer();
  });
  tearDown(() async {
    if (skip != null) return;
    v.dispose();
    await host.close();
  });

  test('the relay assigns nothing to the phone: it registers with its own stored identity', () async {
    expect(validRelayId(v.me.id), isTrue);
    expect(v.me.key, matches(RegExp(r'^[0-9a-f]{32}$')));
    expect(secrets.data['relay_key'], v.me.key, reason: 'the key is in the secret store, not in plain preferences');
    expect(prefs.getKeys().any((k) => (prefs.get(k) ?? '').toString().contains(v.me.key)), isFalse);
  }, skip: skip);

  test('handshake: challenge -> HMAC -> accept -> hello with caps -> cfg + refresh', () async {
    await connected();
    expect(v.sess!.id, host.id);
    expect(v.sess!.info.control, isTrue);
    expect(v.sess!.info.screens.length, 2);
    expect(v.sess!.info.monitor, 0, reason: 'the primary screen');
    final hello = await host.next((m) => m['t'] == 'hello', fromStart: true);
    expect(hello['caps'], {'fa': true, 'aq': true}, reason: 'JPEG with flow control only: no h264 / voice / files in phase 1');
    expect(hello['name'], t('device_name'));
    final cfg = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg', fromStart: true);
    expect(cfg['fps'], 15);
    expect(cfg['quality'], 40);
    expect(cfg['scale'], 0.5);
    expect(cfg.containsKey('monitor'), isFalse, reason: 'the phone never moves the host capture monitor');
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'refresh', fromStart: true);
    expect(v.pending, isNull);
    expect(settings.lastDeviceId, '${host.id}');
  }, skip: skip);

  test('the password is checked by the HOST: a wrong one is rejected with its reason and the app says so in Arabic', () async {
    v.connect('${host.id}', 'WRONGWRONG');
    await until(() => v.error.isNotEmpty, what: 'an error');
    expect(v.error, t('err_bad_password'));
    expect(v.sess, isNull);
    expect(v.pending, isNull);
  }, skip: skip);

  test('other reject reasons map to their Arabic texts', () async {
    host.rejectWith = 'busy';
    v.connect('${host.id}', 'ABCD1234');
    await until(() => v.error.isNotEmpty);
    expect(v.error, t('err_busy'));
    host.rejectWith = 'denied';
    v.connect('${host.id}', 'ABCD1234');
    await until(() => v.error == t('err_denied'));
  }, skip: skip);

  test('input validation happens before anything is sent', () async {
    v.connect('12345', 'x');
    expect(v.error, t('err_invalid_id'));
    v.connect('${host.id}', '   ');
    expect(v.error, t('err_no_password'));
    v.connect('${v.me.id}', 'x');
    expect(v.error, t('err_self'));
    expect(host.got.where((m) => m['t'] == 'incoming'), isEmpty);
  }, skip: skip);

  test('a host that is offline: the relay says so', () async {
    v.connect('999000999', 'ABCD1234');
    await until(() => v.error.isNotEmpty);
    expect(v.error, t('err_offline'));
  }, skip: skip);

  test('pictures: a JPEG frame is decoded, shown, and acknowledged with its length (flow control)', () async {
    await connected();
    final jpeg = sampleJpeg(w: 64, h: 48);
    await host.next((m) => m['op'] == 'refresh', fromStart: true);
    host.sendJpeg(jpeg);
    final ack = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'fa');
    expect(ack['l'], jpeg.length + 5, reason: 'the whole frame, header included, like the phone page');
    await until(() => v.frame != null, what: 'a decoded picture');
    expect(v.frame!.width, 64);
    expect(v.frame!.height, 48);
  }, skip: skip);

  test('latest frame wins and an oversize frame is dropped with a notice', () async {
    await connected();
    host.sendJpeg(sampleJpeg(w: 30, h: 20));
    await until(() => v.frame != null);
    // a JPEG header claiming 9000 x 9000
    final big = Uint8List.fromList([0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0x23, 0x28, 0x23, 0x28, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xd9]);
    host.sendJpeg(big);
    await until(() => notices.any((n) => n.text == t('err_frame') && n.error), what: 'the oversize notice');
    expect(v.frame!.width, 30, reason: 'the old picture stays');
  }, skip: skip);

  test('a tap becomes mouse messages; moves are coalesced; a long press is a right click', () async {
    await connected();
    final g = v.gestures;
    g.pointerDown(1, 200, 150, 1000);
    g.pointerUp(1, 200, 150, 1080);
    await host.next((m) => m['t'] == 'input' && m['k'] == 'mu');
    final ks = host.inputs().map((m) => m['k']).toList();
    expect(ks, containsAllInOrder(['mm', 'md', 'mu']));
    expect(host.inputs('md').single['b'], 0);
    expect(host.inputs('mm').first['x'], 0.5);
    g.pointerDown(2, 100, 100, 5000);
    g.tick(5600);
    await until(() => host.inputs('md').length == 2);
    expect(host.inputs('md').last['b'], 2, reason: 'long press = right button');
    g.pointerUp(2, 100, 100, 5700);
  }, skip: skip);

  test('two-finger drag scrolls (natural direction) and a view-only host gets no input at all', () async {
    await connected();
    final g = v.gestures;
    g.pointerDown(1, 150, 100, 0);
    g.pointerDown(2, 250, 100, 0);
    g.pointerMove(1, 150, 120, 20);
    g.pointerMove(2, 250, 120, 20);
    g.pointerMove(1, 150, 160, 40);
    g.pointerMove(2, 250, 160, 40);
    g.pointerMove(1, 150, 200, 60);
    g.pointerMove(2, 250, 200, 60);
    await host.next((m) => m['t'] == 'input' && m['k'] == 'wh');
    expect(host.inputs('wh').every((m) => (m['dy'] as int) > 0), isTrue, reason: 'fingers down = scroll up (dy > 0)');
    g.pointerUp(1, null, null, 100);
    g.pointerUp(2, null, null, 100);
    v.endSession();
    await host.next((m) => m['t'] == 'bye');
    // view only
    host.control = false;
    host.got.clear();
    await connected();
    v.gestures.pointerDown(1, 10, 10, 0);
    v.gestures.pointerUp(1, 10, 10, 50);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(host.inputs(), isEmpty);
    expect(v.canControl, isFalse);
  }, skip: skip);

  test('typed text: ASCII as key presses with Shift, Arabic through the host clipboard + Ctrl+V', () async {
    await connected();
    v.keys.typeText('Hi');
    await host.next((m) => m['t'] == 'input' && m['k'] == 'ku' && m['code'] == 'KeyI');
    final codes = host.inputs().where((m) => m['k'] == 'kd' || m['k'] == 'ku').map((m) => '${m['k']}:${m['code']}').toList();
    expect(codes, ['kd:ShiftLeft', 'kd:KeyH', 'ku:KeyH', 'ku:ShiftLeft', 'kd:KeyI', 'ku:KeyI']);
    host.got.clear();
    v.keys.typeText('مرحبا');
    final clip = await host.next((m) => m['t'] == 'clip');
    expect(clip['text'], 'مرحبا');
    await until(() => host.inputs('ku').any((m) => m['code'] == 'ControlLeft'));
    final seq = host.got.where((m) => m['t'] == 'clip' || m['t'] == 'input').map((m) => m['t'] == 'clip' ? 'clip' : '${m['k']}:${m['code']}').toList();
    expect(seq, containsAllInOrder(['clip', 'kd:ControlLeft', 'kd:KeyV', 'ku:KeyV', 'ku:ControlLeft']));
    expect(notices.any((n) => n.text == t('arabic_hint')), isTrue, reason: 'told once what Arabic typing needs');
  }, skip: skip);

  test('sticky modifier + special keys', () async {
    await connected();
    v.keys.toggleMod('ControlLeft');
    v.keys.tap('KeyC');
    await host.next((m) => m['t'] == 'input' && m['k'] == 'ku' && m['code'] == 'ControlLeft');
    final seq = host.inputs().map((m) => '${m['k']}:${m['code']}').toList();
    expect(seq, ['kd:ControlLeft', 'kd:KeyC', 'ku:KeyC', 'ku:ControlLeft']);
    expect(v.keys.mods, isEmpty, reason: 'sticky modifiers are used once');
    v.switchRemoteLanguage();
    await host.next((m) => m['t'] == 'input' && m['k'] == 'lang');
  }, skip: skip);

  test('changing the quality in Settings sends cfg + refresh at once; custom numbers are used', () async {
    await connected();
    await host.next((m) => m['op'] == 'refresh', fromStart: true);
    host.got.clear();
    settings.update((s) => s.quality = 'balanced');
    var cfg = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect((cfg['fps'], cfg['quality'], cfg['scale']), (24, 55, 0.75));
    settings.update((s) {
      s.quality = 'custom';
      s.customFps = 12;
      s.customJpeg = 33;
      s.customScale = 0.4;
    });
    cfg = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect((cfg['fps'], cfg['quality'], cfg['scale']), (12, 33, 0.4));
  }, skip: skip);

  test('settings that do not touch the picture (haptics, pointer speed) do not make the PC resend anything', () async {
    await connected();
    await host.next((m) => m['op'] == 'refresh', fromStart: true);
    host.got.clear();
    settings.update((s) {
      s.haptics = false;
      s.sensitivity = 2.5;
      s.invertScroll = true;
    });
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(host.ctrls(), isEmpty);
    expect(v.gestureConfig.sens, 2.5, reason: 'the new speed is used at once');
    expect(v.gestureConfig.invertScroll, isTrue);
  }, skip: skip);

  test('background: nothing stays pressed, the frame rate drops, and back in front it is restored', () async {
    await connected();
    v.gestures.pointerDown(1, 200, 150, 0);
    v.gestures.pointerMove(1, 260, 180, 10);
    v.gestures.pointerMove(1, 280, 190, 20);
    v.gestures.cancel();
    host.got.clear();
    v.setBackground(true);
    final bg = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect(bg['fps'], 2);
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'release', fromStart: true);
    v.setBackground(false);
    final fg = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg');
    expect(fg['fps'], 15);
  }, skip: skip);

  test('the other side says bye: session ends with the Arabic reason; ours tells it bye', () async {
    await connected();
    host.send({'t': 'bye', 'to': host.viewerId, 'reason': 'closed'});
    await until(() => v.sess == null);
    expect(v.error, t('ended_peer'));
    await connected();
    v.endSession();
    final bye = await host.next((m) => m['t'] == 'bye');
    expect(bye['reason'], 'closed');
    expect(v.sess, isNull);
    expect(v.error, '');
  }, skip: skip);

  test('peer down / up and the lock-screen notice', () async {
    await connected();
    host.send({'t': 'desk', 'to': host.viewerId, 'state': 'secure'});
    await until(() => v.sess!.protectedDesk);
    host.send({'t': 'desk', 'to': host.viewerId, 'state': 'user'});
    await until(() => !v.sess!.protectedDesk);
    host.send({'t': 'aq', 'to': host.viewerId, 'on': true});
    await until(() => notices.any((n) => n.text == t('aq_on')));
  }, skip: skip);

  test('a file offer is declined politely', () async {
    await connected();
    host.send({'t': 'file', 'to': host.viewerId, 'op': 'offer', 'tid': 7, 'name': 'a.txt', 'size': 3});
    final c = await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
    expect(c['tid'], 7);
    expect(notices.any((n) => n.text == t('file_declined')), isTrue);
  }, skip: skip);

  test('the other PC is installing an update: the app waits and asks again by itself, then connects', () async {
    host.updating = true;
    v.connect('${host.id}', 'ABCD1234');
    await until(() => v.error == t('err_updating_wait'), what: 'the waiting text');
    expect(v.pending, isNotNull, reason: 'still connecting');
    await Future<void>.delayed(const Duration(milliseconds: 400));
    host.updating = false;
    await until(() => v.sess != null, what: 'the session after the update');
    expect(v.error, '');
  }, skip: skip);

  test('the socket drops mid-session: "reconnecting", then the relay grace brings it back with cfg + refresh', () async {
    await connected();
    await host.next((m) => m['op'] == 'refresh', fromStart: true);
    host.got.clear();
    await lastSocket!.close(); // a dead connection, nobody said bye
    await until(() => v.linkDown, what: 'link down');
    await host.next((m) => m['t'] == 'peer' && m['state'] == 'down', fromStart: true);
    await until(() => !v.linkDown && v.online, timeout: const Duration(seconds: 6), what: 'back online');
    expect(v.sess, isNotNull, reason: 'the session survived');
    await host.next((m) => m['t'] == 'peer' && m['state'] == 'up', fromStart: true);
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg', fromStart: true);
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'refresh', fromStart: true);
    expect(host.got.where((m) => m['t'] == 'bye'), isEmpty, reason: 'nobody ended the session');
    expect(notices.any((n) => n.text == t('link_back')), isTrue);
    host.sendJpeg(sampleJpeg());
    await until(() => v.frame != null, what: 'pictures flow again');
  }, skip: skip);

  test('resume after a restart of the app with the SAME identity', () async {
    await connected();
    await host.next((m) => m['op'] == 'refresh', fromStart: true);
    final saved = Map<String, String>.from(secrets.data);
    final id = v.me.id;
    v.dispose();
    await until(() => host.got.any((m) => m['t'] == 'peer' && m['state'] == 'down'), what: 'the host being told the phone dropped');
    host.got.clear();
    SharedPreferences.setMockInitialValues({'server': relay.url, 'sess': prefs.getString('sess')!});
    prefs = await SharedPreferences.getInstance();
    settings = AppSettings(prefs);
    secrets = MemorySecretStore()..data.addAll(saved);
    v = ViewerController(settings: settings, identities: IdentityStore(secrets), prefs: prefs);
    v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    await v.start();
    await until(() => v.sess != null, what: 'the resumed session');
    expect(v.me.id, id);
    expect(v.sess!.id, host.id);
    await host.next((m) => m['t'] == 'peer' && m['state'] == 'up', fromStart: true);
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'cfg', fromStart: true);
  }, skip: skip);

  test('clipboard text goes both ways through the real relay, never echoed, and only while the switch is on', () async {
    final clip = _MemClip()..text = 'before';
    v.dispose();
    SharedPreferences.setMockInitialValues({'server': relay.url});
    prefs = await SharedPreferences.getInstance();
    settings = AppSettings(prefs);
    v = ViewerController(
      settings: settings,
      identities: IdentityStore(MemorySecretStore()),
      prefs: prefs,
      connector: (url) async => lastSocket = await WebSocket.connect(url),
      clipboard: clip,
      clipPoll: const Duration(milliseconds: 40),
      pasteDelay: const Duration(milliseconds: 20),
    );
    v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    v.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    v.notices.listen(notices.add);
    await v.start();
    await until(() => v.online);
    await connected();
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(
      host.got.where((m) => m['t'] == 'clip'),
      isEmpty,
      reason: 'the clipboard of before the session stays on the phone',
    );
    clip.text = 'من الهاتف';
    final got = await host.next((m) => m['t'] == 'clip');
    expect(got['text'], 'من الهاتف');
    host.send({'t': 'clip', 'to': v.me.id, 'text': 'من الكمبيوتر'});
    await until(
      () => clip.text == 'من الكمبيوتر',
      what: 'the PC text on the phone clipboard',
    );
    await Future<void>.delayed(const Duration(milliseconds: 250));
    expect(
      host.got.where((m) => m['t'] == 'clip').length,
      1,
      reason: 'what came from the PC is not sent back',
    );
    v.setClipboardSync(false);
    clip.text = 'private';
    host.send({'t': 'clip', 'to': v.me.id, 'text': 'ignored'});
    await Future<void>.delayed(const Duration(milliseconds: 250));
    expect(host.got.where((m) => m['t'] == 'clip').length, 1);
    expect(clip.text, 'private');
  }, skip: skip);

  test('monitor: named in cfg only after the person picked one; Ctrl+Alt+Del needs the owner\'s grant and its result is shown', () async {
    await connected();
    await host.next(
      (m) => m['t'] == 'ctrl' && m['op'] == 'cfg',
      fromStart: true,
    );
    v.switchMonitor(1);
    final cfg = await host.next(
      (m) => m['t'] == 'ctrl' && m['op'] == 'cfg' && m['monitor'] == 1,
    );
    expect(cfg['monitor'], 1);
    v.switchMonitor(7); // not one of the host's screens: nothing happens
    expect(v.monitor, 1);
    // Ctrl+Alt+Del
    expect(v.sendCtrlAltDel(), isFalse, reason: 'no grant yet');
    host.send({'t': 'desk', 'to': v.me.id, 'state': 'secure_granted'});
    await until(() => v.sess!.secure, what: 'the grant');
    expect(v.sendCtrlAltDel(), isTrue);
    await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'sas');
    host.send({'t': 'desk', 'to': v.me.id, 'state': 'sas_ok'});
    await until(() => notices.any((n) => n.text == t('sas_done')));
    host.send({
      't': 'desk',
      'to': v.me.id,
      'state': 'sas_fail',
      'code': 'rate',
    });
    await until(
      () => notices.any((n) => n.text == t('sas_fail_rate') && n.error),
    );
  }, skip: skip);

  test('the device list learns the PC\'s name at accept; auto quality off is told in hello', () async {
    settings.update((s) => s.autoQuality = false);
    await connected();
    final hello = await host.next((m) => m['t'] == 'hello', fromStart: true);
    expect((hello['caps'] as Map)['aq'], isFalse);
    final d = v.devices.find('${host.id}');
    expect(d, isNotNull);
    expect(d!.name, host.name);
    expect(v.devices.recents.map((e) => e.id), ['${host.id}']);
  }, skip: skip);

  test('lock the PC at the end: off by default (nothing extra is sent); on = ctrl lock goes out BEFORE the bye, only when the person ends the session', () async {
    await connected();
    v.endSession();
    await host.next((m) => m['t'] == 'bye');
    expect(host.ctrls('lock'), isEmpty, reason: 'the option is off by default');

    // on: a stored choice, as if switched in Settings
    SharedPreferences.setMockInitialValues({'server': relay.url, 'lock_on_end': true});
    prefs = await SharedPreferences.getInstance();
    v.dispose();
    settings = AppSettings(prefs);
    v = ViewerController(
      settings: settings,
      identities: IdentityStore(MemorySecretStore()),
      prefs: prefs,
      connector: (url) async => lastSocket = await WebSocket.connect(url),
    );
    v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    v.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    await v.start();
    await until(() => v.online);
    host.got.clear();
    await connected();
    v.endSession();
    await host.next((m) => m['t'] == 'bye');
    final order = host.got.where((m) => m['t'] == 'bye' || (m['t'] == 'ctrl' && m['op'] == 'lock')).map((m) => m['t'] == 'bye' ? 'bye' : 'lock').toList();
    expect(order, ['lock', 'bye'], reason: 'lock first, then bye');

    // the PC ends it (bye from the host) or the line is lost: the phone never asks for a lock then
    host.got.clear();
    await connected();
    host.send({'t': 'bye', 'to': v.me.id, 'reason': 'closed'});
    await until(() => v.sess == null, what: 'the session to end');
    await Future<void>.delayed(const Duration(milliseconds: 150));
    expect(host.ctrls('lock'), isEmpty);

    // a view-only session never asks
    host.control = false;
    host.got.clear();
    await connected();
    v.endSession();
    await host.next((m) => m['t'] == 'bye');
    expect(host.ctrls('lock'), isEmpty, reason: 'no control = the PC would refuse anyway');
  }, skip: skip);

  test('relay link: a server that is not there keeps trying and reports off; the pause grows', () async {
    final states = <WsState>[];
    final link = RelayLink(
      url: () => 'ws://127.0.0.1:1',
      register: () => {'t': 'register'},
      onText: (_) {},
      onBinary: (_) {},
      onState: states.add,
      onClosed: () {},
    );
    await link.connect();
    expect(states, containsAllInOrder([WsState.wait, WsState.off]));
    await link.close();
  }, skip: skip);

  test('settings: an unusable server address falls back, wss is enforced, a bare name gets wss://', () {
    expect(normalizeServer('link.zakiai.io'), 'wss://link.zakiai.io');
    expect(normalizeServer(' wss://my.host:8443 '), 'wss://my.host:8443');
    expect(normalizeServer('ws://my.host'), isNull, reason: 'not encrypted');
    expect(normalizeServer('ws://127.0.0.1:9', allowInsecure: true), 'ws://127.0.0.1:9');
    expect(normalizeServer('wss://a b'), isNull);
    expect(normalizeServer('wss://user:pw@host'), isNull);
    expect(normalizeServer('wss://host/path?x=1'), isNull);
    expect(normalizeServer(''), isNull);
  });
}

class _MemClip implements ClipboardIO {
  String? text;
  @override
  Future<String?> readText() async => text;
  @override
  Future<void> writeText(String t) async => text = t;
}
