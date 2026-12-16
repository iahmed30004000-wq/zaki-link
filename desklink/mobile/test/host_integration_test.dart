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
import 'package:zaki_link_mobile/core/audio/audio_hub.dart';
import 'package:zaki_link_mobile/core/host/host_controller.dart';
import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/settings.dart';
import 'package:zaki_link_mobile/core/viewer.dart';

import 'support/fake_audio_device.dart';
import 'support/fake_file_io.dart';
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
    send({'t': 'register', 'id': id, 'key': 'k' * 32, 'alias': ?alias});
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
  late FakeAudioDevice audioDev;
  late FakeFileIO fileIO;
  late AudioHub audio;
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
    audioDev = FakeAudioDevice();
    audio = AudioHub(device: audioDev);
    fileIO = FakeFileIO();
    await audio.init();
    phone = ViewerController(
      settings: AppSettings(prefs),
      identities: identities,
      prefs: prefs,
      connector: (url) => WebSocket.connect(url),
      host: host,
      audio: audio,
      fileIO: fileIO,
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
    expect(r['reason'], 'host_off', reason: 'the other side is told why: sharing is off on the phone');
    expect(host.ask, isNull);
    expect(host.missed.single.viewer, other.id, reason: 'the phone remembers who knocked and what was missing');
    expect(host.missed.single.why, 'off');
  }, skip: skip);

  test('screen recording refused: the person sees why and can try again; the second try asks Android again and opens', () async {
    device.captureAnswer = false;
    expect(await host.turnOn(), isFalse);
    expect(host.error, 'host_err_capture');
    expect(host.on, isFalse);
    device.captureAnswer = true; // this time the person presses «start now»
    expect(await host.turnOn(), isTrue);
    expect(host.on, isTrue);
    expect(host.error, isNull, reason: 'the old complaint is gone');
    expect(device.captureRequests, 2);
  }, skip: skip);

  test('the same device knocking again while off: one entry, one notice (no flood on the screen)', () async {
    var notices = 0;
    host.onMissedNotice = (_) => notices++;
    expect((await other.knock(phone.me.id, host.password))['reason'], 'host_off');
    expect((await other.knock(phone.me.id, host.password))['reason'], 'host_off');
    expect(host.missed, hasLength(1));
    expect(notices, 1);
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
    expect((await other.knock(phone.me.id, host.password))['reason'], 'host_off');
  }, skip: skip);

  test('«trust this device» over the real relay: the key arrives after hello; the next visit needs no password and no question; taking the trust away closes the door', () async {
    await host.turnOn();
    var f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    host.setAskTrust(true); // the person ticks the box
    host.answer(HostGrant.control);
    expect((await f)['t'], 'accept');
    var n = other.texts.length;
    other.send({'t': 'hello', 'to': phone.me.id, 'name': 'Laptop', 'caps': <String, Object?>{}});
    final offer = await other.wait('ctrl', after: n);
    expect(offer['op'], 'trust');
    final token = offer['token'] as String;
    expect(host.core.trust.byViewer(other.id), isNotNull);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(await host.identities.hostTrust(), contains(token), reason: 'kept in the secure store');
    other.send({'t': 'bye', 'to': phone.me.id, 'reason': 'closed'});
    await until(() => !host.core.hasSession, what: 'the session closing');
    // the next visit: the key instead of the password, and nobody is asked
    n = other.texts.length;
    other.send({'t': 'connect', 'to': phone.me.id});
    final ch = await other.wait('challenge', after: n);
    other.send({'t': 'auth', 'to': phone.me.id, 'mac': hmacHex('TT:$token', ch['nonce'] as String)});
    expect((await other.wait('accept', after: n))['t'], 'accept');
    expect(host.ask, isNull, reason: 'no question for a trusted device');
    other.send({'t': 'bye', 'to': phone.me.id, 'reason': 'closed'});
    await until(() => !host.core.hasSession, what: 'the session closing');
    host.core.revokeTrust(other.id);
    n = other.texts.length;
    other.send({'t': 'connect', 'to': phone.me.id});
    final ch2 = await other.wait('challenge', after: n);
    other.send({'t': 'auth', 'to': phone.me.id, 'mac': hmacHex('TT:$token', ch2['nonce'] as String)});
    expect((await other.wait('reject', after: n))['reason'], 'bad_password');
    f = other.knock(phone.me.id, host.password); // the password still works, with the usual question
    await until(() => host.ask != null, what: 'the question again');
    host.answer(HostGrant.deny);
    expect((await f)['reason'], 'denied');
  }, skip: skip);

  Future<void> letOtherIn() async {
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    host.answer(HostGrant.view);
    expect((await f)['t'], 'accept');
    other.send({'t': 'hello', 'to': phone.me.id, 'name': 'Laptop', 'caps': <String, Object?>{}});
    await until(() => host.core.sessions.single.hello, what: 'hello');
  }

  test('chat with the viewer that is in, both ways: what arrives is counted and noticed while the page is closed; the history goes with the session', () async {
    await letOtherIn();
    final notices = <String>[];
    host.onChatNotice = (who, text) => notices.add('$who|$text');
    other.send({'t': 'chat', 'to': phone.me.id, 'text': '  hello phone  '});
    await until(() => host.chat.isNotEmpty, what: 'the line');
    expect(host.chat.single.text, 'hello phone');
    expect(host.chat.single.mine, isFalse);
    expect(host.chatUnread, 1);
    expect(notices, ['Laptop|hello phone']);
    host.setChatOpen(true);
    expect(host.chatUnread, 0, reason: 'opening the chat reads it');
    final n = other.texts.length;
    host.sendChat('hi laptop');
    final m = await other.wait('chat', after: n);
    expect(m['text'], 'hi laptop');
    expect(host.chat.last.mine, isTrue);
    other.send({'t': 'chat', 'to': phone.me.id, 'text': '   '});
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(host.chat, hasLength(2), reason: 'an empty line is nothing');
    other.send({'t': 'bye', 'to': phone.me.id, 'reason': 'closed'});
    await until(() => !host.core.hasSession, what: 'the session ending');
    expect(host.chat, isEmpty);
    other.send({'t': 'chat', 'to': phone.me.id, 'text': 'after the end'});
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(host.chat, isEmpty, reason: 'a chat line from somebody who is not in is dropped');
  }, skip: skip);

  test('files off on this phone: the viewer is told «no files», and an offer is answered «cancel»', () async {
    await letOtherIn();
    expect(host.core.sessions.single.files, isFalse);
    final n = other.texts.length;
    other.send({'t': 'file', 'to': phone.me.id, 'op': 'offer', 'tid': 5, 'name': 'a.txt', 'size': 3});
    final r = await other.wait('file', after: n);
    expect(r['op'], 'cancel');
    expect(phone.hostFiles.offers, isEmpty);
    expect(phone.hostFilesBlockedReason, 'file_off', reason: 'the phone\'s own switch is off');
  }, skip: skip);

  test('files on: an offer from the viewer waits for the person\'s «accept», the pieces are saved, and the phone can send one back', () async {
    phone.settings.update((s) => s.fileTransfer = true);
    await letOtherIn();
    expect(host.core.sessions.single.files, isTrue);
    // viewer -> phone
    other.send({'t': 'file', 'to': phone.me.id, 'op': 'offer', 'tid': 7, 'name': 'note.txt', 'size': 3});
    await until(() => phone.hostFiles.offers.isNotEmpty, what: 'the offer');
    expect(fileIO.sinks, isEmpty, reason: 'nothing is written before «accept»');
    var n = other.texts.length;
    await phone.hostFiles.accept(7);
    expect((await other.wait('file', after: n))['op'], 'accept');
    final frame = Uint8List.fromList([0, 0, 0, 0, 2, 0, 0, 0, 7, 1, 2, 3]);
    ByteData.sublistView(frame).setUint32(0, phone.me.id);
    other.ws.add(frame);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    other.send({'t': 'file', 'to': phone.me.id, 'op': 'done', 'tid': 7});
    await until(() => fileIO.sinks.isNotEmpty && fileIO.sinks.single.finished, what: 'the file saved');
    expect(fileIO.sinks.single.data, [1, 2, 3]);
    // phone -> viewer
    fileIO.toPick = [FakePicked('back.bin', patternBytes(10))];
    n = other.texts.length;
    await phone.hostFiles.sendPicked();
    final offer = await other.wait('file', after: n);
    expect(offer['op'], 'offer');
    expect(offer['name'], 'back.bin');
    expect(offer['size'], 10);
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
    expect((await other.knock(phone.me.id, host.password))['reason'], 'host_off');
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

  test('by USER NAME, the way the Windows app does it: lookup -> found (online) -> connect to that number -> password -> the question -> accept', () async {
    await host.turnOn();
    var n = other.texts.length;
    for (var i = 0; i < 40 && !other.texts.skip(n).any((m) => m['t'] == 'found'); i++) {
      other.send({'t': 'lookup', 'alias': host.alias.toLowerCase()});
      await Future<void>.delayed(const Duration(milliseconds: 150));
    }
    final found = await other.wait('found', after: n);
    expect(found['online'], isTrue, reason: 'the relay knows the phone is on');
    expect(found['id'], phone.me.id);
    n = other.texts.length;
    final f = other.knock(found['id'] as int, host.password);
    await until(() => host.ask != null, what: 'the question on the phone');
    expect(host.ask!.viewer, other.id);
    host.answer(HostGrant.view);
    expect((await f)['t'], 'accept');
  }, skip: skip);

  test('nobody answers the question: the other side gets «no_answer» (not «refused») and the phone remembers the knock', () async {
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    host.answer(HostGrant.noAnswer); // what the phone does by itself after a minute
    final r = await f;
    expect(r['t'], 'reject');
    expect(r['reason'], 'no_answer');
    expect(host.missed.single.why, 'no_answer');
  }, skip: skip);

  // ---------------------------------------------------------------- sound (voice call + device sound) on the real relay
  Future<void> letIn(HostGrant g) async {
    await host.turnOn();
    final f = other.knock(phone.me.id, host.password);
    await until(() => host.ask != null, what: 'the question');
    host.answer(g);
    expect((await f)['t'], 'accept');
  }

  void binTo(int to, int kind, List<int> p) {
    final b = Uint8List(5 + p.length);
    ByteData.sublistView(b)
      ..setUint32(0, to)
      ..setUint8(4, kind);
    b.setRange(5, b.length, p);
    other.ws.add(b);
  }

  test('a stranger who only knocked (no password yet) cannot ring the phone or ask for its sound', () async {
    await host.turnOn();
    other.send({'t': 'connect', 'to': phone.me.id});
    await other.wait('challenge');
    other.send({'t': 'voice', 'to': phone.me.id, 'op': 'req'});
    other.send({'t': 'ctrl', 'to': phone.me.id, 'op': 'audio', 'on': true});
    await Future<void>.delayed(const Duration(milliseconds: 300));
    expect(audio.ringing, isNull);
    expect(audioDev.permissionAsks, 0);
    expect(other.texts.where((m) => m['t'] == 'voice' || m['t'] == 'audio'), isEmpty);
  }, skip: skip);

  test('a viewer calls: the phone only rings; the microphone opens after the person\'s yes; voice flows both ways; the end closes it', () async {
    await letIn(HostGrant.view);
    final n = other.texts.length;
    other.send({'t': 'voice', 'to': phone.me.id, 'op': 'req'});
    await until(() => audio.ringing == other.id, what: 'the ring');
    await Future<void>.delayed(const Duration(milliseconds: 150));
    expect(audioDev.mic, isFalse, reason: 'ringing opens nothing');
    expect(other.texts.skip(n).where((m) => m['t'] == 'voice'), isEmpty, reason: 'no answer until the person answers');
    await audio.answer(true);
    final ok = await other.wait('voice', after: n);
    expect(ok['op'], 'ok');
    await until(() => audioDev.mic, what: 'the microphone');
    audioDev.micPacket([1, 2, 3]);
    await until(() => other.binaries.any((b) => b[4] == 6), what: 'the voice');
    expect(other.binaries.firstWhere((b) => b[4] == 6).sublist(5), [1, 2, 3]);
    binTo(phone.me.id, 6, [4, 5]);
    await until(() => audioDev.played.isNotEmpty, what: 'the voice of the viewer');
    expect(audioDev.played.single.b, [4, 5]);
    other.send({'t': 'voice', 'to': phone.me.id, 'op': 'end'});
    await until(() => !audioDev.mic, what: 'the microphone closing');
  }, skip: skip);

  test('the person says no to the call: «no» goes back and the microphone never opened', () async {
    await letIn(HostGrant.view);
    final n = other.texts.length;
    other.send({'t': 'voice', 'to': phone.me.id, 'op': 'req'});
    await until(() => audio.ringing != null, what: 'the ring');
    await audio.answer(false);
    expect((await other.wait('voice', after: n))['op'], 'no');
    expect(audioDev.mic, isFalse);
  }, skip: skip);

  test('the phone\'s sound: OFF means «err» and nothing leaves; ON (the person\'s switch) sends it only to who asked; ending the session stops it', () async {
    await letIn(HostGrant.view);
    var n = other.texts.length;
    other.send({'t': 'ctrl', 'to': phone.me.id, 'op': 'audio', 'on': true});
    expect((await other.wait('audio', after: n))['state'], 'err');
    expect(audioDev.capture, isFalse);
    expect(await audio.setShare(true), isTrue);
    other.send({'t': 'ctrl', 'to': phone.me.id, 'op': 'audio', 'on': true});
    await until(() => audioDev.capture, what: 'the capture');
    audioDev.soundPacket([7, 8]);
    await until(() => other.binaries.any((b) => b[4] == 3), what: 'the sound');
    expect(other.binaries.firstWhere((b) => b[4] == 3).sublist(5), [7, 8]);
    n = other.texts.length;
    await host.turnOff();
    await other.wait('bye', after: n);
    await until(() => !audioDev.capture, what: 'the capture stopping with the session');
  }, skip: skip);
}
