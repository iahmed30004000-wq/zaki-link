// The phone as a HOST against the REAL relay (desklink/server/server.js) and a stand-in for another device (a PC or a phone looking at this one).
// What it proves: nothing is open until the person switched it on; the password AND the person's tap are both needed, every time;
// a viewer-only session cannot touch the phone; closing the switch ends everything at once; the phone's user name works while sharing.
@TestOn('vm')
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/core/host/host_controller.dart';
import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';

import 'support/fake_host_device.dart';
import 'support/relay_process.dart';

Future<void> until(bool Function() cond, {Duration timeout = const Duration(seconds: 8), String what = 'condition'}) async {
  final end = DateTime.now().add(timeout);
  while (!cond()) {
    if (DateTime.now().isAfter(end)) throw TimeoutException('timed out waiting for $what');
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
}

/// Another device that looks at the phone: it speaks the relay's protocol the way the Windows app's viewer does.
class OtherDevice {
  OtherDevice(this.id);
  final int id;
  late final WebSocket ws;
  final List<Map<String, dynamic>> texts = [];
  final List<Uint8List> binaries = [];

  Future<void> open(String url, {String? alias}) async {
    ws = await WebSocket.connect(url);
    ws.listen((d) {
      if (d is String) {
        texts.add(jsonDecode(d) as Map<String, dynamic>);
      } else if (d is List<int>) {
        binaries.add(Uint8List.fromList(d));
      }
    });
    send({'t': 'register', 'id': id, 'key': 'k' * 32, if (alias != null) 'alias': alias});
    await until(() => texts.any((m) => m['t'] == 'registered'), what: 'registered');
  }

  void send(Map<String, Object?> m) => ws.add(jsonEncode(m));
  Map<String, dynamic>? last(String t) {
    for (final m in texts.reversed) {
      if (m['t'] == t) return m;
    }
    return null;
  }

  Future<Map<String, dynamic>> wait(String t, {int after = 0}) async {
    await until(() => texts.skip(after).any((m) => m['t'] == t), what: 'a "$t" message');
    return texts.skip(after).firstWhere((m) => m['t'] == t);
  }

  /// knock, answer the challenge with [password]; resolves with the host's final answer: accept or reject
  /// (a phone that is switched off or busy rejects at once, before any challenge)
  Future<Map<String, dynamic>> knock(int host, String password) async {
    final n = texts.length;
    send({'t': 'connect', 'to': host});
    await until(() => texts.skip(n).any((m) => m['t'] == 'challenge' || m['t'] == 'reject'), what: 'a challenge or a reject');
    final first = texts.skip(n).firstWhere((m) => m['t'] == 'challenge' || m['t'] == 'reject');
    if (first['t'] == 'reject') return first;
    send({'t': 'auth', 'to': host, 'mac': hmacHex(normPw(password), first['nonce'] as String)});
    await until(() => texts.skip(n).any((m) => m['t'] == 'accept' || m['t'] == 'reject'), what: 'accept or reject');
    return texts.skip(n).firstWhere((m) => m['t'] == 'accept' || m['t'] == 'reject');
  }

  Future<void> close() async => ws.close();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  HttpOverrides.global = null;
  final skip = RelayProcess.available ? null : 'node is not installed';
  late RelayProcess relay;
  late ViewerController phone;
  late HostController host;
  late FakeHostDevice device;
  late OtherDevice other;
  var counter = 0;

  setUpAll(() async {
    if (skip == null) relay = await RelayProcess.start();
  });
  tearDownAll(() async {
    if (skip == null) await relay.stop();
  });
  setUp(() async {
    if (skip != null) return;
    SharedPreferences.setMockInitialValues({'server': relay.url});
    final prefs = await SharedPreferences.getInstance();
    final identities = IdentityStore(MemorySecretStore());
    device = FakeHostDevice();
    host = HostController(device: device, identities: identities);
    phone = ViewerController(
      settings: AppSettings(prefs),
      identities: identities,
      prefs: prefs,
      connector: (url) => WebSocket.connect(url),
      host: host,
    );
    await host.load();
    await phone.start();
    await until(() => phone.online, what: 'the phone registered');
    other = OtherDevice(700000000 + (++counter));
    await other.open(relay.url);
  });
  tearDown(() async {
    if (skip != null) return;
    await host.turnOff();
    phone.dispose();
    await other.close();
  });

  test('the password is 12 letters or digits that cannot be mixed up, and the switch starts OFF', () {
    expect(host.password, matches(RegExp('^[$kHostPasswordChars]{12}\$')));
    expect(host.on, isFalse);
    expect(device.captureRequests, 0, reason: 'Android is not asked anything until the switch is turned on');
  }, skip: skip);

  test('switched off: even the right password is refused, nothing is asked on the screen', () async {
    final r = await other.knock(phone.me.id, host.password);
    expect(r['t'], 'reject');
    expect(r['reason'], 'denied');
    expect(host.ask, isNull);
  }, skip: skip);

  test('on, wrong password: refused with no question; right password + «no»: refused', () async {
    await host.turnOn();
    expect((await other.knock(phone.me.id, 'WRONGPW2'))['reason'], 'bad_password');
    expect(host.ask, isNull);
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question on the phone');
    host.answer(HostGrant.deny);
    expect((await f)['reason'], 'denied');
    expect(host.core.hasSession, isFalse);
  }, skip: skip);

  test('on, right password, «view only»: accepted without control; pictures arrive; touches are ignored', () async {
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    expect(host.ask!.canControl, isTrue);
    host.answer(HostGrant.view);
    final a = await f;
    expect(a['t'], 'accept');
    expect((a['perms'] as Map)['control'], false);
    expect((a['perms'] as Map)['files'], false);
    expect(((a['screens'] as List).first as Map)['width'], 1080);
    other.send({'t': 'hello', 'to': phone.me.id, 'caps': {'fa': true}, 'name': 'Other'});
    device.screen([0xff, 0xd8, 9, 9]);
    await until(() => other.binaries.isNotEmpty, what: 'a picture');
    final b = other.binaries.first;
    expect(ByteData.sublistView(b).getUint32(0), phone.me.id, reason: 'the frame carries the host id');
    expect(b[4], 1);
    expect(b.sublist(5), [0xff, 0xd8, 9, 9]);
    other.send({'t': 'input', 'to': phone.me.id, 'k': 'kd', 'code': 'Escape'});
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(device.cmds, isEmpty, reason: 'a viewer who was only allowed to look cannot touch');
  }, skip: skip);

  test('«view and control»: touches reach the screen; the switch OFF ends the session at once', () async {
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    host.answer(HostGrant.control);
    expect(((await f)['perms'] as Map)['control'], true);
    other.send({'t': 'input', 'to': phone.me.id, 'k': 'kd', 'code': 'Escape'});
    await until(() => device.cmds.isNotEmpty, what: 'the touch');
    expect(device.cmds.single, {'op': 'global', 'a': 'back'});
    final n = other.texts.length;
    await host.turnOff();
    await other.wait('bye', after: n);
    expect(host.core.hasSession, isFalse);
    expect((await other.knock(phone.me.id, host.password))['reason'], 'denied');
  }, skip: skip);

  test('control is not offered while the accessibility service is off', () async {
    device.control = false;
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    expect(host.ask!.canControl, isFalse);
    host.answer(HostGrant.control); // even a «control» answer cannot give what the phone cannot do
    expect(((await f)['perms'] as Map)['control'], false);
  }, skip: skip);

  test('the person says «no» to Android: nothing opens, the reason is shown', () async {
    device.captureAnswer = false;
    expect(await host.turnOn(), isFalse);
    expect(host.on, isFalse);
    expect(host.error, 'host_err_capture');
    expect((await other.knock(phone.me.id, host.password))['reason'], 'denied');
  }, skip: skip);

  test('the recording ending from Android (the status bar) switches sharing off and says why', () async {
    await host.turnOn();
    device.systemStops();
    await until(() => !host.on, what: 'the switch going off');
    expect(host.error, 'host_stopped');
  }, skip: skip);

  test('the user name: found while sharing, gone after the switch is turned off; the password check is the same', () async {
    await host.turnOn();
    // the phone's name reaches the relay a moment after the switch: ask until it is known (bounded)
    var n = other.texts.length;
    for (var i = 0; i < 40 && !other.texts.skip(n).any((m) => m['t'] == 'found'); i++) {
      other.send({'t': 'lookup', 'alias': host.alias});
      await Future<void>.delayed(const Duration(milliseconds: 150));
    }
    final found = await other.wait('found', after: n);
    expect(found['id'], phone.me.id);
    n = other.texts.length;
    await host.turnOff();
    for (var i = 0; i < 40 && !other.texts.skip(n).any((m) => m['t'] == 'notfound'); i++) {
      await Future<void>.delayed(const Duration(milliseconds: 150));
      other.send({'t': 'lookup', 'alias': host.alias});
    }
    await other.wait('notfound', after: n);
  }, skip: skip);
}
