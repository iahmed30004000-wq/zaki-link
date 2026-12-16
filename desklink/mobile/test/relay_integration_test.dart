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
import 'package:zaki_link_mobile/config/defaults.dart';
import 'package:zaki_link_mobile/core/audio/audio_hub.dart';
import 'package:zaki_link_mobile/core/audio/voice_call.dart';
import 'package:zaki_link_mobile/core/file_transfer.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/platform_io.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/relay.dart';
import 'package:zaki_link_mobile/core/return_token.dart';
import 'package:zaki_link_mobile/core/trust_token.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';
import 'package:zaki_link_mobile/l10n/ar.dart';

import 'support/fake_audio_device.dart';
import 'support/fake_file_io.dart';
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

  Future<ViewerController> makeViewer({Duration? updateRetryEvery, Map<String, Object> extraPrefs = const {}, FileIO? fileIO}) async {
    SharedPreferences.setMockInitialValues({'server': relay.url, ...extraPrefs});
    prefs = await SharedPreferences.getInstance();
    settings = AppSettings(prefs);
    secrets = MemorySecretStore();
    final c = ViewerController(
      settings: settings,
      identities: IdentityStore(secrets),
      prefs: prefs,
      connector: (url) async => lastSocket = await WebSocket.connect(url),
      updateRetryEvery: updateRetryEvery ?? const Duration(milliseconds: 150),
      returnEvery: const Duration(milliseconds: 150),
      pasteDelay: const Duration(milliseconds: 20),
      fileIO: fileIO,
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
    expect(hello['caps'], {'fa': true, 'aq': true, 'rec': true, 'mv': 1}, reason: 'JPEG with flow control only (no h264 / voice / files in phase 1); rec = this app shows the permanent «recording» banner, which is what lets a PC record at all; mv = it knows the control state / take-control messages of «more than one mouse»');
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

  test('a file offer is declined politely while file transfer is off (the default)', () async {
    await connected();
    host.send({'t': 'file', 'to': host.viewerId, 'op': 'offer', 'tid': 7, 'name': 'a.txt', 'size': 3});
    final c = await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
    expect(c['tid'], 7);
    await until(() => notices.any((n) => n.text == t('file_off')), what: 'the notice');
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

  // ---------------------------------------------------------------- restart the PC / its app from the phone, and come back
  group('restart and return', () {
    final secretRe = RegExp(r'^[0-9a-f]{64}$');
    String? stored() => ReturnToken.parse(secrets.data['return_token'])?.token;
    Future<void> switchTo({Map<String, Object> prefsExtra = const {}}) async {
      v.dispose();
      v = await makeViewer(extraPrefs: prefsExtra);
    }

    test('the PC hands the phone a one-time token after the accept: kept in the secure store only, never in preferences or the log', () async {
      await connected();
      await until(() => stored() != null, what: 'the token to be stored');
      expect(stored(), host.returnToken);
      expect(secretRe.hasMatch(stored()!), isTrue);
      expect(prefs.getKeys().any((k) => (prefs.get(k) ?? '').toString().contains(host.returnToken!)), isFalse, reason: 'not in plain preferences');
    });

    test('«restart»: one request with force; the PC confirms; the phone waits, then walks back in with the token and nobody types a password', () async {
      await connected();
      await until(() => stored() != null);
      final firstToken = host.returnToken!;
      expect(v.restartAvailable, isTrue, reason: 'shown by default (Ahmed: on by default)');
      expect(v.requestRestart(force: true), isTrue);
      final ask = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'restart');
      expect(ask['force'], isTrue);
      await until(() => v.sess?.restarting == true, what: 'the PC to confirm');
      expect(ReturnToken.parse(secrets.data['return_token'])!.restarting, isTrue, reason: 'remembered across a closing of the app');
      expect(notices.map((n) => n.text), contains(t('restart_ok_pc')));

      // the PC goes down: the phone ends the session on its side and keeps asking
      await host.close();
      await until(() => v.sess == null && v.pending?.returning == true, what: 'the phone to wait for the PC');
      expect(v.connectingLabel, t('return_waiting'));

      // the PC is back (a new app instance that remembers the token) -> accepted by the token, no password typed
      final back = FakeHost(relay.url, id: host.id)..acceptToken = firstToken;
      await back.start();
      await until(() => v.sess != null, what: 'the phone to be let back in');
      expect(back.usedToken, isTrue);
      expect(v.sess!.info.control, isTrue);
      expect(v.pending, isNull);
      expect(notices.map((n) => n.text), contains(t('return_back')));
      await until(() => stored() == back.returnToken && stored() != firstToken, what: 'a NEW token');
      expect(back.got.where((m) => m['t'] == 'auth').single['mac'], hmacHex('RT:$firstToken', back.lastNonce!), reason: 'the answer is the token MAC, not the password');
      await back.close();
    });

    test('the token is one-time: a PC that no longer knows it refuses, the phone stops after three tries and says so', () async {
      await connected();
      await until(() => stored() != null);
      v.requestRestart();
      await until(() => v.sess?.restarting == true);
      await host.close();
      await until(() => v.pending?.returning == true);
      final back = FakeHost(relay.url, id: host.id); // knows no token
      await back.start();
      await until(() => v.pending == null, what: 'the phone to give up');
      expect(v.sess, isNull);
      expect(v.error, t('return_refused'));
      expect(back.got.where((m) => m['t'] == 'auth').length, kLink.returnBadMax);
      expect(secrets.data['return_token'], isNull, reason: 'a refused token is thrown away');
      await back.close();
    });

    test('a restart the PC refuses (its owner switched it off) changes nothing and says why', () async {
      host.restartAnswer = 'denied';
      await connected();
      v.requestRestart();
      await until(() => notices.any((n) => n.text == t('restart_denied_disabled')), what: 'the refusal');
      expect(v.sess, isNotNull);
      expect(v.sess!.restarting, isFalse);
      expect(v.pending, isNull);
    });

    test('a restart that fails on the PC (or could not save the return) is reported and the session carries on', () async {
      host.restartAnswer = 'save';
      await connected();
      v.requestRestart();
      await until(() => notices.any((n) => n.text == t('restart_failed_save')));
      expect(v.sess!.restarting, isFalse);
    });

    test('«restart the app» asks for the process kill; the watcher brings it back, the phone returns by itself', () async {
      await connected();
      await until(() => stored() != null);
      final tok = host.returnToken!;
      expect(v.requestAppRestart(), isTrue);
      expect(await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'restart_app'), isNotNull);
      await until(() => v.sess?.restarting == true);
      expect(notices.map((n) => n.text), contains(t('restart_ok_app')));
      await host.close();
      await until(() => v.pending?.returning == true);
      final back = FakeHost(relay.url, id: host.id)..acceptToken = tok;
      await back.start();
      await until(() => v.sess != null);
      expect(back.usedToken, isTrue);
      await back.close();
    });

    test('the buttons obey the phone\'s own switch and the control permission; nothing is sent otherwise', () async {
      await connected();
      await until(() => stored() != null);
      host.got.clear();
      settings.update((s) => s.restartButtons = false);
      expect(v.restartAvailable, isFalse);
      expect(v.requestRestart(), isFalse);
      expect(v.requestAppRestart(), isFalse);
      await Future<void>.delayed(const Duration(milliseconds: 150));
      expect(host.ctrls('restart'), isEmpty);
      expect(host.ctrls('restart_app'), isEmpty);
      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      host.control = false;
      settings.update((s) => s.restartButtons = true);
      await connected();
      expect(v.restartAvailable, isFalse, reason: 'a view-only session has no restart');
      expect(v.requestRestart(), isFalse);
    });

    test('with «come back by itself» off no token is kept and a restart does not make the phone wait', () async {
      await switchTo(prefsExtra: {'auto_return': false});
      await connected();
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(secrets.data['return_token'], isNull);
      v.requestRestart();
      await until(() => notices.any((n) => n.text == t('restart_ok_notoken')));
      expect(v.sess!.restarting, isFalse);
    });

    test('ending the session yourself throws the token away; so does the PC ending it on purpose', () async {
      await connected();
      await until(() => stored() != null);
      v.endSession();
      await until(() => secrets.data['return_token'] == null, what: 'the token to be dropped');

      await connected();
      await until(() => stored() != null);
      host.send({'t': 'bye', 'to': v.me.id, 'reason': 'closed'});
      await until(() => v.sess == null);
      expect(v.pending, isNull, reason: 'the PC ended it on purpose: no walking back in');
      await until(() => secrets.data['return_token'] == null);
    });

    test('the PC\'s app was restarted (by its watcher): bye restarted -> the phone returns by itself', () async {
      await connected();
      await until(() => stored() != null);
      host.acceptToken = host.returnToken;
      host.send({'t': 'bye', 'to': v.me.id, 'reason': 'restarted'});
      await until(() => host.usedToken, what: 'the token to be used');
      await until(() => v.sess != null);
      expect(v.sess!.info.control, isTrue);
    });

    test('after a closing of the app the wait goes on: a stored restart is picked up at start', () async {
      await connected();
      await until(() => stored() != null);
      v.requestRestart();
      await until(() => v.sess?.restarting == true);
      final saved = secrets.data['return_token']!;
      final tok = host.returnToken!;
      await host.close();
      await until(() => v.pending?.returning == true);
      // the phone app is closed and opened again (same secure store)
      v.dispose();
      SharedPreferences.setMockInitialValues({'server': relay.url});
      prefs = await SharedPreferences.getInstance();
      settings = AppSettings(prefs);
      final keep = secrets;
      v = ViewerController(
        settings: settings,
        identities: IdentityStore(keep),
        prefs: prefs,
        connector: (url) async => lastSocket = await WebSocket.connect(url),
        returnEvery: const Duration(milliseconds: 150),
      );
      v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
      v.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
      await v.start();
      expect(keep.data['return_token'], saved);
      expect(v.pending?.returning, isTrue, reason: 'still waiting for the PC');
      final back = FakeHost(relay.url, id: host.id)..acceptToken = tok;
      await back.start();
      await until(() => v.sess != null, what: 'the reopened app to be let in');
      await back.close();
    });

    test('cancelling the wait stops the attempts and throws the token away', () async {
      await connected();
      await until(() => stored() != null);
      v.requestRestart();
      await until(() => v.sess?.restarting == true);
      await host.close();
      await until(() => v.pending?.returning == true);
      v.cancelConnect();
      expect(v.pending, isNull);
      await until(() => secrets.data['return_token'] == null);
    });
  }, skip: skip);

  // ---------------------------------------------------------------- «ثق بهالجهاز»: the session stays across closing and opening the app
  group('trust this device', () {
    String? stored([int? id]) => TrustToken.parse(secrets.data['trust_${id ?? host.id}'])?.token;
    Future<void> reopen({Map<String, Object> prefsExtra = const {}}) async {
      v.dispose();
      final keep = secrets;
      SharedPreferences.setMockInitialValues({'server': relay.url, ...prefsExtra});
      prefs = await SharedPreferences.getInstance();
      settings = AppSettings(prefs);
      v = ViewerController(
        settings: settings,
        identities: IdentityStore(keep),
        prefs: prefs,
        connector: (url) async => lastSocket = await WebSocket.connect(url),
        returnEvery: const Duration(milliseconds: 150),
      );
      v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
      v.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
      await v.start();
      await until(() => v.online, what: 'registered again');
    }

    test('OFF at the PC (the default) = as today: no key is offered, nothing is stored, the password is still needed', () async {
      await connected();
      expect(host.trustToken, isNull);
      expect(secrets.data.keys.where((k) => k.startsWith('trust_')), isEmpty);
      expect(v.isTrusted(host.id), isFalse);
      v.endSession();
      v.connect(fmtId(host.id), '');
      expect(v.error, t('err_no_password'), reason: 'with no key an empty password is still refused');
      expect(v.pending, isNull);
    });

    test('ON at the PC: the key is kept in the secure store only (per PC), never in preferences or the log', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null, what: 'the key to be stored');
      expect(stored(), host.trustToken);
      expect(v.isTrusted(host.id), isTrue);
      expect(prefs.getKeys().any((k) => (prefs.get(k) ?? '').toString().contains(host.trustToken!)), isFalse, reason: 'not in plain preferences');
    });

    test('a trusted PC: connect with no password, the challenge is answered with the key, the PC lets it in with no dialog', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null);
      v.endSession();
      await until(() => v.sess == null);
      host.offerTrust = false;
      v.connect(fmtId(host.id), '');
      await until(() => v.sess != null, what: 'a session with no password typed');
      expect(host.trustUses, 1);
      expect(v.sess!.info.control, isTrue);
      expect(stored(), host.trustToken, reason: 'a trusted entry is not used up');
    });

    test('the session stays across closing and opening the app: still trusted, and a reopened app connects again with no password', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null);
      v.endSession();
      await until(() => v.sess == null);
      await reopen();
      expect(v.isTrusted(host.id), isTrue);
      v.connect(fmtId(host.id), '');
      await until(() => v.sess != null);
      expect(host.trustUses, greaterThan(0));
    });

    test('the app was closed in the middle of a session (not ended by the person): reopened, it walks back in by itself', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null);
      await until(() => prefs.getString('sess') != null, what: 'the session to be remembered');
      host.send({'t': 'bye', 'to': v.me.id, 'reason': 'closed'}); // the relay no longer lists it as live (the app was away too long)
      await until(() => v.sess == null);
      await reopen(prefsExtra: {'sess': '{"id":${host.id},"control":true,"files":false,"name":"x","monitor":0,"screens":[]}'});
      await until(() => v.sess != null, what: 'the reopened app to be let in by the key');
      expect(host.trustUses, greaterThan(0));
    });

    test('...but with no key it does NOT connect by itself (as today), and the stale memory of the session is dropped', () async {
      await reopen(prefsExtra: {'sess': '{"id":${host.id},"control":true,"files":false,"name":"x","monitor":0,"screens":[]}'});
      await Future<void>.delayed(const Duration(milliseconds: 400));
      expect(v.sess, isNull);
      expect(v.pending, isNull);
      await until(() => prefs.getString('sess') == null, what: 'the stale session memory to go');
    });

    test('the owner revoked it (or switched trust off): refused, the key is thrown away, the person is told, the password works again', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null);
      v.endSession();
      await until(() => v.sess == null);
      host.acceptTrust = null; // revoked at the PC
      v.connect(fmtId(host.id), '');
      await until(() => v.error.isNotEmpty, what: 'the refusal');
      expect(v.error, t('err_trust_gone'));
      expect(stored(), isNull);
      expect(v.isTrusted(host.id), isFalse);
      expect(v.pending, isNull);
      v.connect(fmtId(host.id), ' abcd 1234 ');
      await until(() => v.sess != null, what: 'the password path is unchanged');
    });

    test('«انسى هالجهاز» removes the key too', () async {
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null);
      v.endSession();
      await v.forgetDevice('${host.id}');
      expect(stored(), isNull);
      expect(v.isTrusted(host.id), isFalse);
    });

    test('«تسجيل خروج»: every key, every saved password, the last device, the return token and the session memory are gone; a live session is ended', () async {
      v.settings.update((s) => s.rememberPassword = true);
      host.offerTrust = true;
      await connected();
      await until(() => stored() != null && secrets.data['return_token'] != null);
      expect(secrets.data['pw_${host.id}'], isNotNull);
      await v.logout();
      expect(v.sess, isNull);
      expect(secrets.data.keys.where((k) => k.startsWith('trust_') || k.startsWith('pw_') || k == 'return_token'), isEmpty);
      expect(v.isTrusted(host.id), isFalse);
      expect(settings.lastDeviceId, '');
      expect(v.devices.ids, isEmpty, reason: 'the saved devices go too');
      expect(prefs.getString('sess'), isNull);
      expect(secrets.data['relay_id'], isNotNull, reason: 'the phone number at the relay is not an account: logging out keeps it');
    });

    test('a key offered by a PC that is not the one in the session is ignored', () async {
      await connected();
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'trust', 'token': 'c' * 64});
      await Future<void>.delayed(const Duration(milliseconds: 300));
      expect(stored(), 'c' * 64, reason: 'from the PC in the session: kept');
      final other = FakeHost(relay.url, id: host.id + 777)..offerTrust = false;
      await other.start();
      other.send({'t': 'ctrl', 'to': v.me.id, 'op': 'trust', 'token': 'd' * 64});
      await Future<void>.delayed(const Duration(milliseconds: 300));
      expect(stored(other.id), isNull, reason: 'a PC we are not in a session with cannot plant a key');
      await other.close();
    });
  }, skip: skip);

  // ---------------------------------------------------------------- hiding the other PC's screen from the room
  group('hide the other screen', () {
    test('on by default with control: «hide» is asked, the PC confirms, the phone knows; «show» undoes it', () async {
      await connected();
      expect(v.blankAvailable, isTrue, reason: 'shown by default (Ahmed: on by default)');
      expect(v.requestBlank(true), isTrue);
      expect((await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'blank'))['on'], isTrue);
      await until(() => v.sess?.blanked == true, what: 'the PC to confirm');
      expect(notices.map((n) => n.text), contains(t('blank_on')));
      expect(host.blankOn, isTrue);
      expect(v.requestBlank(false), isTrue);
      await until(() => v.sess?.blanked == false, what: 'the screen to be shown again');
      expect(host.blankOn, isFalse);
      expect(notices.map((n) => n.text), contains(t('blank_off')));
    });

    test('a PC whose owner switched it off (or that is too old) refuses, the phone says why in Arabic and nothing is hidden', () async {
      for (final reason in ['disabled', 'unsupported', 'hotkey', 'no_control', 'rate', 'down', 'failed']) {
        notices.clear();
        host.blankDeny = reason;
        await connected();
        v.requestBlank(true);
        await until(() => notices.any((n) => n.text == t('blank_denied_$reason')), what: 'the refusal «$reason»');
        expect(v.sess!.blanked, isFalse);
        expect(host.blankOn, isFalse);
        v.endSession();
        await host.next((m) => m['t'] == 'bye');
      }
    });

    test('the owner brings the screen back (hotkey) or switches the option off: the phone is told, the entry flips back', () async {
      await connected();
      v.requestBlank(true);
      await until(() => v.sess?.blanked == true);
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'blank_state', 'on': false, 'by': 'local'});
      await until(() => v.sess?.blanked == false);
      expect(notices.map((n) => n.text), contains(t('blank_state_local')));
      v.requestBlank(true);
      await until(() => v.sess?.blanked == true);
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'blank_state', 'on': false, 'by': 'owner'});
      await until(() => v.sess?.blanked == false);
      expect(notices.map((n) => n.text), contains(t('blank_state_owner')));
    });

    test('the PC lifts it the moment the phone is gone, so the phone forgets it too (link down, peer down)', () async {
      await connected();
      v.requestBlank(true);
      await until(() => v.sess?.blanked == true);
      lastSocket!.close(); // the phone's own line drops
      await until(() => v.linkDown, what: 'the line to be seen as down');
      expect(v.sess!.blanked, isFalse, reason: 'the PC lifts it at once when the link is lost');
    });

    test('the phone\'s own switch and the control permission decide: nothing is sent otherwise', () async {
      await connected();
      host.got.clear();
      settings.update((s) => s.blankButton = false);
      expect(v.blankAvailable, isFalse);
      expect(v.requestBlank(true), isFalse);
      await Future<void>.delayed(const Duration(milliseconds: 150));
      expect(host.ctrls('blank'), isEmpty);
      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      host.control = false;
      settings.update((s) => s.blankButton = true);
      await connected();
      expect(v.blankAvailable, isFalse, reason: 'a view-only session cannot hide anything');
      expect(v.requestBlank(true), isFalse);
    });
  }, skip: skip);


  // ---------------------------------------------------------------- the PC records the session: the phone shows it, always
  group('recording banner', () {
    test('the PC says it records: the phone shows it (since = now - ago), says so once, and keeps it until the PC says off', () async {
      await connected();
      expect(v.sess!.recording, isFalse);
      final t0 = DateTime.now();
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': true, 'since': 1, 'ago': 65000});
      await until(() => v.sess?.recording == true, what: 'the banner state');
      final shown = v.sess!.recSince!;
      expect(shown.isBefore(t0.subtract(const Duration(seconds: 64))), isTrue, reason: 'the timer counts from when the PC started, not from now');
      expect(shown.isAfter(t0.subtract(const Duration(seconds: 90))), isTrue);
      expect(notices.where((n) => n.text == t('rec_started_note')).length, 1);
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': true, 'ago': 70000}); // the PC repeats it now and then
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(notices.where((n) => n.text == t('rec_started_note')).length, 1, reason: 'a repeat is not announced again');
      expect(v.sess!.recording, isTrue);
      // the line to the PC drops and returns: the banner stays (the PC repeats the state when we are back)
      lastSocket!.close();
      await until(() => v.linkDown, what: 'the line to be seen as down');
      expect(v.sess!.recording, isTrue, reason: 'never hide it just because the line is down');
    });

    test('only the PC of this session can turn it on or off; the PC\'s off removes it', () async {
      await connected();
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': true, 'ago': 0});
      await until(() => v.sess?.recording == true);
      // junk is not an «off»
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': 'false'});
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec'});
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(v.sess!.recording, isTrue);
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': false});
      await until(() => v.sess?.recording == false, what: 'the off message');
      expect(notices.map((n) => n.text), contains(t('rec_stopped_note')));
    });

    test('a new session starts without the banner (the PC says it again if it records)', () async {
      await connected();
      host.send({'t': 'ctrl', 'to': v.me.id, 'op': 'rec', 'on': true, 'ago': 0});
      await until(() => v.sess?.recording == true);
      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      await connected();
      expect(v.sess!.recording, isFalse);
    });
  }, skip: skip);

  // ---------------------------------------------------------------- file transfer (the desktop protocol, nothing new on the wire)
  group('files', () {
    late FakeFileIO io;
    Future<void> filesViewer({bool on = true, Map<String, Object> more = const {}}) async {
      v.dispose();
      io = FakeFileIO();
      v = await makeViewer(extraPrefs: {if (on) 'file_transfer': true, ...more}, fileIO: io);
    }

    const tid = 0x1234abcd;
    Future<void> offer({String name = 'report.pdf', int size = 1000, Map<String, Object?> extra = const {}}) async {
      host.send({'t': 'file', 'to': v.me.id, 'op': 'offer', 'tid': tid, 'name': name, 'size': size, ...extra});
    }

    test('off by default: an offer from the PC is declined, nothing is opened, and the person is told why', () async {
      host.files = true;
      await connected();
      expect(settings.fileTransfer, isFalse);
      expect(v.filesAvailable, isFalse, reason: 'no Files entry in the menu while the setting is off');
      await offer();
      final c = await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(c['tid'], tid);
      expect(v.files.offers, isEmpty);
      expect(notices.map((n) => n.text), contains(t('file_off')));
    }, skip: skip);

    test('on, but the PC did not allow files: declined; allowed files but not control: declined too (both are required)', () async {
      await filesViewer();
      host.files = false;
      await connected();
      expect(v.filesAvailable, isFalse);
      await offer();
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(notices.map((n) => n.text), contains(t('file_noperm')));
      await v.files.sendPicked();
      expect(io.pickCalls, 0, reason: 'the picker is not even opened');

      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      host.files = true;
      host.control = false;
      host.got.clear();
      notices.clear();
      await connected();
      expect(v.filesAvailable, isFalse);
      await offer();
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(notices.map((n) => n.text), contains(t('file_nocontrol')));
      expect(io.sinks, isEmpty);
    }, skip: skip);

    test('receiving: nothing is written before the person accepts; then the bytes arrive complete, acknowledged, saved under a safe name', () async {
      await filesViewer();
      host.files = true;
      await connected();
      final body = patternBytes(300000);
      await offer(name: r'..\sub/evil?.txt', size: body.length);
      await until(() => v.files.offers.length == 1, what: 'the offer to show');
      expect(v.files.offers.single.name, 'evil_.txt', reason: 'folders and forbidden characters are removed');
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(io.sinks, isEmpty, reason: 'no file is created before "accept"');
      expect(host.fileMsgs('accept'), isEmpty);

      await v.files.accept(tid);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'accept', fromStart: true);
      for (var off = 0; off < body.length; off += 65536) {
        host.sendPiece(tid, Uint8List.sublistView(body, off, off + 65536 > body.length ? body.length : off + 65536));
      }
      host.send({'t': 'file', 'to': v.me.id, 'op': 'done', 'tid': tid});
      await until(() => v.files.items.single.state == TransferState.saved, what: 'the file to be saved');
      final sink = io.sinks.single;
      expect(sink.name, 'evil_.txt');
      expect(sink.data, body, reason: 'every byte, in order');
      expect(sink.finished, isTrue);
      expect(sink.aborted, isFalse);
      await until(() => host.fileMsgs('ack').isNotEmpty && (host.fileMsgs('ack').last['done'] as int) >= 262144, what: 'the acknowledgements to reach the PC');
      final acks = host.fileMsgs('ack');
      expect(acks, isNotEmpty, reason: 'the sender is told what arrived, so its window moves');
      expect(acks.last['done'], greaterThanOrEqualTo(262144));
    }, skip: skip);

    test('«Share -> Zaki Link»: files shared by another app wait for THIS phone owner\'s yes (names shown), then go to the connected PC (it still accepts each); no session or «no»: they are let go', () async {
      await filesViewer();
      host.files = true;
      // nobody is connected yet
      final lonely = FakePicked('lonely.txt', patternBytes(5));
      io.shared = [lonely];
      await v.takeShared();
      await until(() => notices.any((n) => n.text == t('share_no_session')), what: 'the notice share_no_session');
      expect(lonely.released, isTrue, reason: 'nothing waits behind the scenes');
      expect(v.shareAsk, isNull);
      await connected();
      final a = FakePicked('shared.txt', patternBytes(10)), b = FakePicked('b.bin', patternBytes(20));
      io.shared = [a, b];
      await v.takeShared();
      expect(v.shareAsk, hasLength(2), reason: 'the owner is asked first');
      await Future<void>.delayed(const Duration(milliseconds: 150));
      expect(host.fileMsgs('offer'), isEmpty, reason: 'nothing reached the PC before the yes');
      // a second share while the question is open is not stacked
      final c = FakePicked('c.txt', patternBytes(3));
      io.shared = [c];
      await v.takeShared();
      expect(c.released, isTrue);
      await until(() => notices.any((n) => n.text == t('share_busy')), what: 'the notice share_busy');
      v.confirmShare();
      await until(() => host.fileMsgs('offer').length == 2, what: 'two offers');
      expect(host.fileMsgs('offer').map((m) => m['name']), ['shared.txt', 'b.bin']);
      await until(() => notices.any((n) => n.text == t('share_offered', {'n': '2'})), what: 'the notice share_offered');
      expect(v.shareAsk, isNull);
      // «no»
      final d = FakePicked('d.txt', patternBytes(4));
      io.shared = [d];
      await v.takeShared();
      v.cancelShare();
      expect(d.released, isTrue);
      expect(v.shareAsk, isNull);
      expect(host.fileMsgs('offer'), hasLength(2), reason: 'nothing more was sent');
    }, skip: skip);

    test('declining: the PC is told, nothing is created', () async {
      await filesViewer();
      host.files = true;
      await connected();
      await offer(size: 10);
      await until(() => v.files.offers.isNotEmpty);
      v.files.decline(tid);
      final c = await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(c['tid'], tid);
      expect(io.sinks, isEmpty);
      expect(v.files.offers, isEmpty);
    }, skip: skip);

    test('limits: too big, a whole set of files, a duplicate id and a full inbox are all declined', () async {
      await filesViewer(more: {'file_max_mb': 16});
      host.files = true;
      await connected();
      await offer(size: 17 * 1024 * 1024);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(notices.map((n) => n.text), contains(t('file_too_big_in', {'name': 'report.pdf'})));

      host.got.clear();
      await offer(extra: {'set': 2, 'items': [{'p': 'a.txt', 's': 1000, 'd': false}]});
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(notices.map((n) => n.text), contains(t('file_set_declined')));

      host.got.clear();
      for (var i = 0; i < 7; i++) {
        host.send({'t': 'file', 'to': v.me.id, 'op': 'offer', 'tid': 100 + i, 'name': 'f$i.txt', 'size': 5});
      }
      await until(() => host.fileMsgs('cancel').length >= 2, what: 'the extra offers to be declined');
      expect(v.files.offers.length, 5);
      expect(io.sinks, isEmpty);
    }, skip: skip);

    test('a file bigger than the free space is refused on accept, and the PC is told', () async {
      await filesViewer();
      io.free = 1000;
      host.files = true;
      await connected();
      await offer(size: 5000);
      await until(() => v.files.offers.isNotEmpty);
      await v.files.accept(tid);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      expect(notices.map((n) => n.text), contains(t('file_no_space', {'name': 'report.pdf'})));
      expect(io.sinks, isEmpty);
    }, skip: skip);

    test('the PC cancels, sends too much, or the session ends: the half-written file is thrown away', () async {
      await filesViewer();
      host.files = true;
      await connected();
      await offer(size: 100000);
      await until(() => v.files.offers.isNotEmpty);
      await v.files.accept(tid);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'accept', fromStart: true);
      host.sendPiece(tid, patternBytes(40000));
      await until(() => io.sinks.single.data.length == 40000);
      host.send({'t': 'file', 'to': v.me.id, 'op': 'cancel', 'tid': tid});
      await until(() => io.sinks.single.aborted, what: 'the partial file to be removed');
      expect(v.files.items.single.state, TransferState.canceled);

      // more bytes than it offered
      host.got.clear();
      await offer(size: 1000);
      await until(() => v.files.offers.isNotEmpty);
      await v.files.accept(tid);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'accept', fromStart: true);
      host.sendPiece(tid, patternBytes(2000));
      await host.next((m) => m['t'] == 'file' && m['op'] == 'cancel');
      await until(() => io.sinks.last.aborted);
      expect(io.sinks.last.finished, isFalse);

      // the person ends the session in the middle of a transfer
      host.got.clear();
      await offer(size: 100000);
      await until(() => v.files.offers.isNotEmpty);
      await v.files.accept(tid);
      await host.next((m) => m['t'] == 'file' && m['op'] == 'accept', fromStart: true);
      host.sendPiece(tid, patternBytes(1000));
      await until(() => io.sinks.last.data.length == 1000);
      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      expect(host.fileMsgs('cancel'), isNotEmpty, reason: 'the PC is told before the bye');
      await until(() => io.sinks.last.aborted);
    }, skip: skip);

    test('sending: the PC\'s owner must accept first; then every byte goes in order, never more than one window ahead of the acknowledgements', () async {
      await filesViewer();
      host.files = true;
      await connected();
      final body = patternBytes(2 * 1024 * 1024 + 4321);
      io.toPick = [FakePicked('photo.jpg', body)];
      await v.files.sendPicked();
      final off = await host.next((m) => m['t'] == 'file' && m['op'] == 'offer');
      expect(off['name'], 'photo.jpg');
      expect(off['size'], body.length);
      final id = off['tid'] as int;
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(host.pieces(), isEmpty, reason: 'not a single byte before the PC accepted');

      host.send({'t': 'file', 'to': v.me.id, 'op': 'accept', 'tid': id});
      await until(() => host.pieces().isNotEmpty, what: 'the first piece');
      await Future<void>.delayed(const Duration(milliseconds: 400));
      final window = kFile.windowBytes;
      final sent = host.pieces().fold<int>(0, (n, p) => n + p.data.length);
      expect(sent, lessThanOrEqualTo(window + kFile.chunkBytes), reason: 'no acknowledgements yet: it stops at the window');
      expect(sent, greaterThanOrEqualTo(window - kFile.chunkBytes), reason: 'and it did fill the window');
      expect(host.fileMsgs('done'), isEmpty);

      // the PC acknowledges as it receives (like the desktop app, every 128 KB)
      var acked = 0;
      final end = DateTime.now().add(const Duration(seconds: 20));
      while (host.fileMsgs('done').isEmpty) {
        if (DateTime.now().isAfter(end)) fail('the transfer did not finish');
        final got = host.pieces().fold<int>(0, (n, p) => n + p.data.length);
        if (got - acked >= kFile.ackEveryBytes) {
          acked = got;
          host.send({'t': 'file', 'to': v.me.id, 'op': 'ack', 'tid': id, 'done': got});
        }
        await Future<void>.delayed(const Duration(milliseconds: 5));
      }
      final all = BytesBuilder();
      for (final p in host.pieces()) {
        expect(p.tid, id);
        all.add(p.data);
      }
      expect(all.toBytes(), body, reason: 'the same file, byte for byte');
      expect(v.files.items.single.state, TransferState.done);
      expect(io.toPick, isEmpty);
    }, skip: skip);

    test('sending: refused when off, too big, or the PC says no; a cancel from the PC stops the pieces', () async {
      await filesViewer(on: false);
      host.files = true;
      await connected();
      io.toPick = [FakePicked('a.txt', patternBytes(10))];
      await v.files.sendPicked();
      expect(io.pickCalls, 0);
      expect(host.fileMsgs('offer'), isEmpty);

      v.endSession();
      await host.next((m) => m['t'] == 'bye');
      await filesViewer(more: {'file_max_mb': 16});
      host.files = true;
      host.got.clear();
      await connected();
      final big = FakePicked('big.bin', Uint8List(17 * 1024 * 1024));
      io.toPick = [big];
      await v.files.sendPicked();
      await Future<void>.delayed(const Duration(milliseconds: 30));
      expect(host.fileMsgs('offer'), isEmpty, reason: 'over the limit from Settings');
      expect(notices.map((n) => n.text), contains(t('file_too_big', {'name': 'big.bin'})));
      expect(big.released, isTrue);

      final body = patternBytes(500000);
      final f = FakePicked('ok.bin', body);
      io.toPick = [f];
      await v.files.sendPicked();
      final off = await host.next((m) => m['t'] == 'file' && m['op'] == 'offer');
      host.send({'t': 'file', 'to': v.me.id, 'op': 'cancel', 'tid': off['tid']});
      await until(() => v.files.items.last.state == TransferState.canceled);
      expect(f.released, isTrue);
      expect(host.pieces(), isEmpty);
    }, skip: skip);
  });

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

  test('sound while the phone looks at a PC: the ask goes out, kind 3 plays only after it, voice rings and needs our yes, the end closes everything', () async {
    final dev = FakeAudioDevice();
    final hub = AudioHub(device: dev);
    await hub.init();
    v.dispose();
    SharedPreferences.setMockInitialValues({'server': relay.url});
    prefs = await SharedPreferences.getInstance();
    settings = AppSettings(prefs);
    v = ViewerController(
      settings: settings,
      identities: IdentityStore(MemorySecretStore()),
      prefs: prefs,
      connector: (url) async => lastSocket = await WebSocket.connect(url),
      audio: hub,
    );
    v.pictureBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    v.viewportBox = () => const Rect.fromLTWH(0, 0, 400, 300);
    await v.start();
    await until(() => v.online);
    await connected();
    Uint8List bin(int kind, List<int> p) {
      final b = Uint8List(5 + p.length);
      ByteData.sublistView(b)
        ..setUint32(0, v.me.id)
        ..setUint8(4, kind);
      b.setRange(5, b.length, p);
      return b;
    }

    // device sound: nothing plays before we ask
    host.ws!.add(bin(3, [1, 1]));
    await Future<void>.delayed(const Duration(milliseconds: 150));
    expect(dev.played, isEmpty);
    await hub.setSound(host.id, true);
    final ask = await host.next((m) => m['t'] == 'ctrl' && m['op'] == 'audio');
    expect(ask['on'], true);
    host.ws!.add(bin(3, [2, 2]));
    await until(() => dev.played.isNotEmpty, what: 'the PC sound');
    expect(dev.played.single.sound, isTrue);
    host.send({'t': 'audio', 'to': v.me.id, 'state': 'err'});
    await until(() => !hub.listening(host.id), what: 'the PC saying it cannot');

    // voice: the PC rings, nothing opens until the person says yes
    host.send({'t': 'voice', 'to': v.me.id, 'op': 'req'});
    await until(() => hub.ringing == host.id, what: 'the ring');
    expect(dev.mic, isFalse);
    await hub.answer(true);
    expect((await host.next((m) => m['t'] == 'voice' && m['op'] == 'ok'))['op'], 'ok');
    await until(() => dev.mic, what: 'the microphone after our yes');
    dev.micPacket([5, 6]);
    await until(() => host.gotBinary.any((b) => b[4] == 6), what: 'our voice');
    expect(hub.stateOf(host.id), VoiceState.on);
    v.endSession();
    await until(() => !dev.mic, what: 'the microphone closing with the session');
  }, skip: skip);
}

class _MemClip implements ClipboardIO {
  String? text;
  @override
  Future<String?> readText() async => text;
  @override
  Future<void> writeText(String t) async => text = t;
}
