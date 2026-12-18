// The phone as a host: the whole conversation with a viewer, without a phone or a relay.
import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/host/frame_flow.dart';
import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/host/host_input.dart';
import 'package:zaki_link_mobile/core/host/host_trust.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

class FakePlatform implements HostPlatform {
  bool control = true;
  final List<String> calls = [];
  final List<HostCmd> cmds = [];
  HostCfg? cfg;
  @override
  bool get controlReady => control;
  @override
  ({int w, int h}) get screenSize => (w: 1080, h: 2400);
  @override
  void startFrames(HostCfg c) {
    calls.add('start');
    cfg = c;
  }

  @override
  void setFrames(HostCfg c) {
    calls.add('set');
    cfg = c;
  }

  @override
  void stopFrames() => calls.add('stop');
  @override
  void requestFrame() => calls.add('request');
  @override
  void input(List<HostCmd> c) => cmds.addAll(c);
}

class Rig {
  Rig({this.answer = HostGrant.control}) {
    now = 1000000;
    core = HostCore(
      send: sent.add,
      sendBinary: bin.add,
      platform: platform,
      consent: (ask) {
        asked.add(ask);
        return gate?.future ?? Future.value(answer);
      },
      now: () => now,
      rand: (n) => Uint8List.fromList(List<int>.generate(n, (i) => i + 1)),
    )
      ..enabled = true
      ..password = 'ABCD2345';
  }
  late int now;
  final platform = FakePlatform();
  final List<Map<String, Object?>> sent = [];
  final List<Uint8List> bin = [];
  final List<HostAsk> asked = [];
  Completer<HostGrant>? gate;
  HostGrant answer;
  late HostCore core;

  Map<String, Object?> last(String t) => sent.lastWhere((m) => m['t'] == t);
  Future<void> settle() => Future<void>.delayed(Duration.zero);

  /// a viewer connects with the right password and the person allows
  Future<void> join(int v) async {
    core.onIncoming(v);
    final nonce = last('challenge')['nonce'] as String;
    core.onText({'t': 'auth', 'from': v, 'mac': hmacHex('ABCD2345', nonce)});
    await settle();
  }
}

void main() {
  test('a viewer with the right password and a «yes» gets in, with the screen size and no files', () async {
    final r = Rig();
    await r.join(7);
    final a = r.last('accept');
    expect(a['to'], 7);
    expect((a['perms'] as Map)['control'], true);
    expect((a['perms'] as Map)['files'], false);
    expect(((a['screens'] as List).first as Map)['width'], 1080);
    expect(r.platform.calls, ['start']);
    expect(r.asked.single.viewer, 7);
  });

  test('a viewer let in and no picture sent for a while: the phone says its screen capture is silent; the first picture clears it', () async {
    final r = Rig();
    await r.join(7);
    final s = r.core.sessions.single;
    expect(r.core.noPictures(s), isFalse, reason: 'too early to say');
    r.now += 6000;
    expect(r.core.noPictures(s), isFalse, reason: 'the other side has not even said hello: not the capture\'s fault');
    r.core.onText({'t': 'hello', 'from': 7, 'caps': <String, Object?>{}});
    expect(r.core.noPictures(s), isTrue, reason: 'nothing was sent for more than 5 seconds');
    r.core.onFrame(Uint8List.fromList([1, 2, 3]));
    expect(s.sent, 1);
    expect(r.core.noPictures(s), isFalse);
  });

  group('chat and files', () {
    test('files off (the default): the viewer is told «no files» and an offer is answered «cancel»', () async {
      final r = Rig();
      await r.join(7);
      expect((r.last('accept')['perms'] as Map)['files'], false);
      expect(r.core.fileChunkOk(7), isFalse);
      r.core.onText({'t': 'file', 'from': 7, 'op': 'offer', 'tid': 3, 'name': 'a', 'size': 1});
      expect(r.last('file')['op'], 'cancel');
      expect(r.last('file')['tid'], 3);
    });

    test('files on: the viewer is told so, its messages go to the transfer engine, its pieces are taken; nobody else\'s', () async {
      final r = Rig();
      r.core.filesAllowed = () => true;
      final got = <Map<String, dynamic>>[];
      r.core.onFile = (from, m) => got.add(m);
      await r.join(7);
      expect((r.last('accept')['perms'] as Map)['files'], true);
      expect(r.core.fileChunkOk(7), isTrue);
      expect(r.core.fileChunkOk(8), isFalse, reason: 'a device that is not in cannot push pieces');
      r.core.onText({'t': 'file', 'from': 7, 'op': 'offer', 'tid': 3, 'name': 'a', 'size': 1});
      r.core.onText({'t': 'file', 'from': 8, 'op': 'offer', 'tid': 4, 'name': 'b', 'size': 1});
      expect(got.map((m) => m['tid']), [3], reason: 'only the viewer that is in reaches the transfer engine');
    });

    test('chat: only from a viewer that is in, trimmed, empty lines dropped, long ones cut', () async {
      final r = Rig();
      final lines = <String>[];
      r.core.onChat = (from, text) => lines.add('$from:${text.length}');
      r.core.onText({'t': 'chat', 'from': 7, 'text': 'before'});
      await r.join(7);
      r.core.onText({'t': 'chat', 'from': 7, 'text': '   '});
      r.core.onText({'t': 'chat', 'from': 7, 'text': 5});
      r.core.onText({'t': 'chat', 'from': 7, 'text': ' hi '});
      r.core.onText({'t': 'chat', 'from': 7, 'text': 'a\nb\u202ec'}); // one line, no override character
      r.core.onText({'t': 'chat', 'from': 7, 'text': 'x' * 5000});
      r.core.onText({'t': 'chat', 'from': 9, 'text': 'stranger'});
      expect(lines, ['7:2', '7:5', '7:2000']);
    });
  });

  group('trust this device', () {
    Future<String> trustOnce(Rig r, int v, {HostGrant g = HostGrant.control}) async {
      r.gate = Completer<HostGrant>(); // the question stays open while the person ticks the box
      await r.join(v);
      r.core.trustNext(v); // the person ticked «trust this device» in the question
      r.gate!.complete(g);
      await r.settle();
      r.gate = null;
      r.core.onText({'t': 'hello', 'from': v, 'name': 'لابتوب', 'caps': <String, Object?>{}});
      final m = r.sent.lastWhere((x) => x['t'] == 'ctrl' && x['op'] == 'trust');
      expect(m['to'], v);
      return m['token'] as String;
    }

    Future<void> leave(Rig r, int v) async {
      r.core.onText({'t': 'bye', 'from': v});
      await r.settle();
      expect(r.core.hasSession, isFalse);
    }

    test('ticked: the key goes out once after hello, is kept, and carries the control that was allowed', () async {
      final r = Rig();
      var saved = 0;
      r.core.onTrustChanged = () => saved++;
      final token = await trustOnce(r, 7);
      expect(RegExp(r'^[0-9a-f]{64}$').hasMatch(token), isTrue);
      expect(r.core.trust.byViewer(7)!.control, isTrue);
      expect(saved, 1);
      r.core.onText({'t': 'hello', 'from': 7, 'caps': <String, Object?>{}});
      expect(r.sent.where((m) => m['t'] == 'ctrl' && m['op'] == 'trust'), hasLength(1), reason: 'handed out once');
    });

    test('not ticked: no key at all', () async {
      final r = Rig();
      await r.join(7);
      r.core.onText({'t': 'hello', 'from': 7, 'caps': <String, Object?>{}});
      expect(r.sent.where((m) => m['op'] == 'trust'), isEmpty);
      expect(r.core.trust.isEmpty, isTrue);
    });

    test('a trusted device comes back with its key: in with NO question and no password, with the same control', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      r.asked.clear();
      r.core.onIncoming(7);
      final nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('TT:$token', nonce)});
      await r.settle();
      expect(r.asked, isEmpty, reason: 'nobody was asked');
      expect(r.core.hasSession, isTrue);
      expect((r.last('accept')['perms'] as Map)['control'], isTrue);
      expect((r.last('accept')['perms'] as Map)['secure'], false, reason: 'trust never opens the secure screen');
    });

    test('control that is not available now is not granted: view only', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      r.platform.control = false;
      r.core.onIncoming(7);
      final nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('TT:$token', nonce)});
      await r.settle();
      expect((r.last('accept')['perms'] as Map)['control'], false);
    });

    test('another device cannot use the key of a trusted one; a wrong key falls back to the password and is refused', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      r.core.onIncoming(8);
      var nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 8, 'mac': hmacHex('TT:$token', nonce)});
      await r.settle();
      expect(r.last('reject')['reason'], 'bad_password');
      expect(r.core.hasSession, isFalse);
      r.core.onIncoming(7);
      nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('TT:${'0' * 64}', nonce)});
      await r.settle();
      expect(r.last('reject')['reason'], 'bad_password');
      expect(r.last('reject')['to'], 7, reason: 'the refusal is device 7\'s own, not the old one of device 8');
      expect(r.core.hasSession, isFalse);
    });

    test('the person takes the trust away: the key stops working at once (one device, then all)', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      r.core.revokeTrust(7);
      expect(r.core.trust.isEmpty, isTrue);
      r.core.onIncoming(7);
      final nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('TT:$token', nonce)});
      await r.settle();
      expect(r.last('reject')['reason'], 'bad_password');
      final r2 = Rig();
      await trustOnce(r2, 7);
      await leave(r2, 7);
      await trustOnce(r2, 9);
      r2.core.revokeAllTrust();
      expect(r2.core.trust.isEmpty, isTrue);
    });

    test('the trusted device is inside when the person takes the trust away: it is put out at once, and a trusted entry is announced', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      final came = <int>[];
      r.core.onTrustedIn = came.add;
      r.core.onIncoming(7);
      final nonce = r.last('challenge')['nonce'] as String;
      r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('TT:$token', nonce)});
      await r.settle();
      expect(r.core.hasSession, isTrue);
      expect(came, [7], reason: 'the person is told a trusted device came in');
      r.core.revokeTrust(7);
      expect(r.core.hasSession, isFalse, reason: 'revoked means out');
      expect(r.sent.last['t'], 'bye');
    });

    test('sharing off: even a trusted device is refused; the book survives a save and a load, and a damaged one is dropped', () async {
      final r = Rig();
      final token = await trustOnce(r, 7);
      await leave(r, 7);
      final saved = r.core.trust.encode();
      r.core.enabled = false;
      r.core.onIncoming(7);
      expect(r.last('reject')['reason'], 'host_off');
      final book = HostTrustBook()..load(saved);
      expect(book.byViewer(7)!.token, token);
      expect(book.byViewer(7)!.name, 'لابتوب');
      final bad = HostTrustBook()..load('[{"v":7,"t":"nothex"},{"v":"x"},5]');
      expect(bad.isEmpty, isTrue);
      expect((HostTrustBook()..load('not json')).isEmpty, isTrue);
    });
  });

  test('nothing is accepted before the person says yes (even with the right password)', () async {
    final r = Rig()..gate = Completer<HostGrant>();
    await r.join(7);
    expect(r.sent.where((m) => m['t'] == 'accept'), isEmpty);
    expect(r.core.hasSession, false);
    r.gate!.complete(HostGrant.view);
    await r.settle();
    expect((r.last('accept')['perms'] as Map)['control'], false);
  });

  test('«no» from the person rejects, and the screen is never started', () async {
    final r = Rig(answer: HostGrant.deny);
    await r.join(7);
    expect(r.last('reject')['reason'], 'denied');
    expect(r.platform.calls, isEmpty);
  });

  test('control is only given while the accessibility service is on', () async {
    final r = Rig();
    r.platform.control = false;
    await r.join(7);
    expect((r.last('accept')['perms'] as Map)['control'], false);
  });

  test('nobody answers the question in time: the other side is told «no_answer» (not «refused») and the person sees what he missed', () async {
    final r = Rig(answer: HostGrant.noAnswer);
    final missed = <String>[];
    r.core.onMissed = (v, why) => missed.add('$v:$why');
    await r.join(7);
    expect(r.last('reject')['reason'], 'no_answer');
    expect(missed, ['7:no_answer']);
    expect(r.platform.calls, isEmpty);
  });

  test('«view only» because the accessibility service is off: the accept says why (note: no_control); with control available there is no note', () async {
    final r = Rig(answer: HostGrant.view);
    r.platform.control = false;
    await r.join(7);
    expect(r.last('accept')['note'], 'no_control');
    final q = Rig(answer: HostGrant.view);
    await q.join(7);
    expect(q.last('accept').containsKey('note'), isFalse);
  });

  test('switched off (the default): every request is refused with «host_off», no challenge is sent, and the knock is remembered', () async {
    final r = Rig();
    r.core.enabled = false;
    final missed = <String>[];
    r.core.onMissed = (v, why) => missed.add('$v:$why');
    r.core.onIncoming(7);
    expect(r.last('reject')['reason'], 'host_off');
    expect(missed, ['7:off']);
    expect(r.sent.where((m) => m['t'] == 'challenge'), isEmpty);
    expect(HostCore(send: (_) {}, sendBinary: (_) {}, platform: FakePlatform(), consent: (_) async => HostGrant.deny).enabled, false);
  });

  test('a wrong password is refused; five wrong ones from ONE device shut that device out for a minute, the others can still come', () async {
    final r = Rig();
    for (var i = 0; i < 5; i++) {
      r.core.onIncoming(7);
      r.core.onText({'t': 'auth', 'from': 7, 'mac': 'bad'});
      expect(r.last('reject')['reason'], 'bad_password');
    }
    r.core.onIncoming(7);
    expect(r.last('reject')['reason'], 'locked');
    await r.join(8); // a stranger guessing cannot lock the real person out
    expect(r.last('accept')['to'], 8);
    r.core.endSession(8);
    r.now += 61000;
    await r.join(7);
    expect(r.last('accept')['to'], 7);
  });

  test('guesses from many devices together stop the phone answering for a minute', () async {
    final r = Rig();
    for (var i = 0; i < 25; i++) {
      r.core.onIncoming(100 + i);
      r.core.onText({'t': 'auth', 'from': 100 + i, 'mac': 'bad'});
    }
    r.core.onIncoming(8);
    expect(r.last('reject')['reason'], 'locked');
    r.now += 61000;
    await r.join(8);
    expect(r.last('accept')['to'], 8);
  });

  test('a flood of knocks cannot fill the table: at most 8 handshakes open', () {
    final r = Rig();
    for (var i = 0; i < 20; i++) {
      r.core.onIncoming(200 + i);
    }
    expect(r.sent.where((m) => m['t'] == 'challenge').length, 8);
    expect(r.last('reject')['reason'], 'busy');
  });

  test('two strangers who both know the password: the second is refused while the first is inside', () async {
    final r = Rig()..gate = Completer<HostGrant>();
    r.core.onIncoming(7);
    r.core.onIncoming(8);
    final n7 = r.sent.firstWhere((m) => m['t'] == 'challenge' && m['to'] == 7)['nonce'] as String;
    final n8 = r.sent.firstWhere((m) => m['t'] == 'challenge' && m['to'] == 8)['nonce'] as String;
    r.core.onText({'t': 'auth', 'from': 7, 'mac': hmacHex('ABCD2345', n7)});
    r.core.onText({'t': 'auth', 'from': 8, 'mac': hmacHex('ABCD2345', n8)});
    expect(r.last('reject')['to'], 8, reason: 'only one question at a time');
    r.gate!.complete(HostGrant.control);
    await r.settle();
    expect(r.core.sessions.map((s) => s.id), [7]);
  });

  test('an accepted viewer that never says hello is let go after 30 s', () async {
    final r = Rig();
    await r.join(7);
    r.now += 31000;
    r.core.tick();
    expect(r.core.hasSession, false);
  });

  test('ending a session with control clears the clipboard the other side filled', () async {
    final r = Rig();
    await r.join(7);
    r.core.endSession(7);
    expect(r.platform.cmds.any((c) => c['op'] == 'clipClear'), true);
  });

  test('a second viewer is told «busy»; one question at a time', () async {
    final r = Rig();
    await r.join(7);
    r.core.onIncoming(8);
    expect(r.last('reject')['reason'], 'busy');
  });

  test('the device this phone is itself looking at cannot also look at the phone (the relay keeps one session per pair)', () async {
    final r = Rig();
    r.core.isViewerPeer = (id) => id == 7;
    r.core.onIncoming(7);
    expect(r.last('reject')['reason'], 'busy');
    r.core.onIncoming(8);
    expect(r.last('challenge')['to'], 8);
  });

  test('the same viewer asking again replaces its old session', () async {
    final r = Rig();
    await r.join(7);
    await r.join(7);
    expect(r.core.sessions.length, 1);
  });

  test('a picture that arrives after the last viewer left is not kept for the next one', () async {
    final r = Rig();
    await r.join(7);
    r.core.endSession(7);
    r.core.onFrame(Uint8List.fromList([5, 5, 5])); // late, still on its way from Android
    await r.join(8);
    expect(r.bin, isEmpty, reason: 'no old screen is sent to a new viewer');
  });

  test('a handshake nobody finishes dies after two minutes', () {
    final r = Rig();
    r.core.onIncoming(7);
    r.now += 121000;
    r.core.tick();
    expect(r.last('reject')['reason'], 'timeout');
    expect(r.core.owns(7), false);
  });

  test('a viewer who leaves while the person is thinking is not accepted afterwards', () async {
    final r = Rig()..gate = Completer<HostGrant>();
    await r.join(7);
    expect(r.core.askingFor, 7);
    r.core.onText({'t': 'bye', 'from': 7});
    expect(r.core.askingFor, isNull, reason: 'the question on the screen must go away when the person who knocked leaves');
    r.gate!.complete(HostGrant.control);
    await r.settle();
    expect(r.sent.where((m) => m['t'] == 'accept'), isEmpty);
    expect(r.core.hasSession, false);
  });

  test('pictures: [viewer id][1][jpeg]; with acks only a few are in the air', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'hello', 'from': 7, 'caps': {'fa': true}});
    final jpeg = Uint8List.fromList([0xff, 0xd8, 1, 2, 3]);
    r.core.onFrame(jpeg);
    expect(r.bin.length, 1);
    final f = r.bin.first;
    expect(ByteData.sublistView(f).getUint32(0), 7);
    expect(f[4], 1);
    expect(f.sublist(5), jpeg);
    r.core.onFrame(jpeg);
    r.core.onFrame(jpeg);
    expect(r.bin.length, 2, reason: 'window of two pictures, the third waits');
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'fa', 'l': f.length});
    expect(r.bin.length, 3, reason: 'the picture that had to wait goes out when room appears (the one already held, no new trip to Android)');
  });

  test('without acks (an old viewer) every picture goes out', () async {
    final r = Rig();
    await r.join(7);
    for (var i = 0; i < 6; i++) {
      r.now += 200; // slower than its own frame rate: all of them go
      r.core.onFrame(Uint8List.fromList([1, 2, 3]));
    }
    expect(r.bin.length, 6);
    r.now += 200;
    for (var i = 0; i < 6; i++) {
      r.core.onFrame(Uint8List.fromList([1, 2, 3])); // all in the same instant: only one gets through, nothing piles up in the socket
    }
    expect(r.bin.length, 7);
  });

  test('several viewers: a slower one gets pictures at its own rate, not the fastest one\'s; the one it skipped still arrives when the screen stops changing', () async {
    final r = Rig();
    r.core.mvOn = true;
    await r.join(7);
    await r.join(8);
    for (final v in [7, 8]) {
      r.core.onText({'t': 'hello', 'from': v, 'caps': {'fa': true}});
    }
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'cfg', 'fps': 5, 'quality': 55, 'scale': 0.75});
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'cfg', 'fps': 20, 'quality': 55, 'scale': 0.75});
    expect(r.platform.cfg!.fps, 20, reason: 'the capture runs at the fastest viewer\'s rate');
    int count(int v) => r.bin.where((b) => ByteData.sublistView(b).getUint32(0) == v).length;
    var last = Uint8List(0);
    for (var i = 0; i < 20; i++) {
      r.now += 50; // 20 pictures a second for one second
      last = Uint8List.fromList([0xff, 0xd8, i, 9]);
      r.core.onFrame(last);
      for (final b in r.bin.toList()) {
        r.core.onText({'t': 'ctrl', 'from': ByteData.sublistView(b).getUint32(0), 'op': 'fa', 'l': b.length}); // everything arrives at once
      }
    }
    expect(count(8), 20, reason: 'the fast viewer gets every picture');
    expect(count(7), inInclusiveRange(4, 7), reason: 'the 5 fps viewer is not sent 20 a second');
    // the screen stops changing; the last picture (at 1000 ms) came 150 ms after the one before it, too soon for the 5 fps viewer: it was held
    final before = count(7);
    r.now += 300;
    r.core.flush();
    expect(count(7), before + 1, reason: 'the held picture goes out when it is due, without any new picture from the capture');
    expect(r.bin.where((b) => ByteData.sublistView(b).getUint32(0) == 7).last.sublist(5), last);
    r.core.flush();
    expect(count(7), before + 1, reason: 'and nothing is sent twice');
  });

  test('one viewer: pictures are not paced by the host at all (as before)', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'hello', 'from': 7, 'caps': {'fa': true}});
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'cfg', 'fps': 5, 'quality': 55, 'scale': 0.75});
    r.core.onFrame(Uint8List.fromList([1]));
    r.core.onFrame(Uint8List.fromList([2]));
    expect(r.bin.length, 2, reason: 'a lone viewer: only its own flow window limits it');
  });

  test('cfg is clamped and drives the capture', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'cfg', 'fps': 500, 'quality': 1, 'scale': 9});
    expect(r.platform.cfg, const HostCfg(60, 10, 1.0));
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'cfg', 'fps': 0, 'quality': 200, 'scale': 0});
    expect(r.platform.cfg, const HostCfg(1, 95, 0.25));
  });

  test('refresh resends the last picture', () async {
    final r = Rig();
    await r.join(7);
    r.core.onFrame(Uint8List.fromList([9, 9]));
    final n = r.bin.length;
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'refresh'});
    expect(r.bin.length, n + 1);
  });

  test('a viewer that stops acknowledging for 45 s is let go', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'hello', 'from': 7, 'caps': {'fa': true}});
    r.core.onFrame(Uint8List.fromList([1]));
    r.now += 46000;
    r.core.tick();
    expect(r.core.hasSession, false);
    expect(r.platform.calls.last, 'stop');
    expect(r.last('bye')['reason'], 'timeout');
  });

  test('input reaches the screen only with control; a view-only viewer touches nothing', () async {
    final r = Rig(answer: HostGrant.view);
    await r.join(7);
    r.core.onText({'t': 'input', 'from': 7, 'k': 'kd', 'code': 'Escape'});
    expect(r.platform.cmds, isEmpty);
    final c = Rig();
    await c.join(7);
    c.core.onText({'t': 'input', 'from': 7, 'k': 'kd', 'code': 'Escape'});
    expect(c.platform.cmds.single, {'op': 'global', 'a': 'back'});
  });

  test('input from somebody who is not a session is ignored', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'input', 'from': 99, 'k': 'kd', 'code': 'Escape'});
    expect(r.platform.cmds, isEmpty);
  });

  test('what a phone cannot do is answered «no», never silence', () async {
    final r = Rig();
    await r.join(7);
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'restart'});
    expect(r.last('ctrl')['op'], 'restart_denied');
    r.core.onText({'t': 'voice', 'from': 7, 'op': 'req'});
    expect(r.last('voice')['op'], 'no');
    r.core.onText({'t': 'file', 'from': 7, 'op': 'offer', 'tid': 5});
    expect(r.last('file')['op'], 'cancel');
  });

  test('ending: the person ends it, the switch goes off, or the relay forgot the session', () async {
    final r = Rig();
    await r.join(7);
    r.core.endSession(7);
    expect(r.last('bye')['to'], 7);
    expect(r.core.hasSession, false);
    await r.join(7);
    r.core.stopAll();
    expect(r.core.hasSession, false);
    expect(r.platform.calls.last, 'stop');
    await r.join(7);
    r.core.onRegistered([]);
    expect(r.core.hasSession, false);
  });

  test('peer down stops pictures and touches; peer up sends the picture again', () async {
    final r = Rig();
    await r.join(7);
    r.core.onFrame(Uint8List.fromList([1]));
    final n = r.bin.length;
    r.core.onText({'t': 'peer', 'from': 7, 'state': 'down'});
    expect(r.platform.calls.last, 'stop', reason: 'nobody receives: the capture rests');
    r.core.onFrame(Uint8List.fromList([2]));
    r.core.onText({'t': 'input', 'from': 7, 'k': 'kd', 'code': 'Escape'});
    expect(r.bin.length, n);
    expect(r.platform.cmds, isEmpty);
    r.core.onText({'t': 'peer', 'from': 7, 'state': 'up'});
    expect(r.bin.length, n + 1);
    expect(r.platform.calls.last, 'set');
  });

  group('HostInput', () {
    test('a short press is a tap, a long one a long press, a drag a swipe', () {
      var t = 0;
      final i = HostInput(now: () => t);
      i.handle({'k': 'mm', 'x': 0.5, 'y': 0.5});
      i.handle({'k': 'md', 'b': 0});
      t = 100;
      expect(i.handle({'k': 'mu', 'b': 0}).single['op'], 'tap');
      t = 1000;
      i.handle({'k': 'md', 'b': 0});
      t = 1700;
      expect(i.handle({'k': 'mu', 'b': 0}).single['op'], 'long');
      t = 3000;
      i.handle({'k': 'md', 'b': 0});
      t = 3100;
      i.handle({'k': 'mm', 'x': 0.5, 'y': 0.9});
      t = 3300;
      final s = i.handle({'k': 'mu', 'b': 0}).single;
      expect(s['op'], 'swipe');
    });

    test('typing: letters become text, Backspace and Enter are keys, Escape is back', () {
      final i = HostInput();
      final out = <HostCmd>[
        ...i.handle({'k': 'kd', 'code': 'KeyA'}),
        ...i.handle({'k': 'ku', 'code': 'KeyA'}),
        ...i.handle({'k': 'kd', 'code': 'Escape'}),
      ];
      expect(out.any((c) => c['op'] == 'text' && (c['s'] as String).contains('a')), true);
      expect(out.any((c) => c['op'] == 'global' && c['a'] == 'back'), true);
    });
  });

  group('FrameFlow', () {
    test('two pictures in the air, then it waits; an ack opens a place', () {
      var t = 0;
      final f = FrameFlow(now: () => t);
      expect(f.canSend(), true);
      f.onSent(100);
      f.onSent(100);
      expect(f.canSend(), false);
      t = 20;
      f.onAck(100);
      expect(f.canSend(), true);
    });
    test('a picture that never comes back does not block for ever', () {
      var t = 0;
      final f = FrameFlow(now: () => t);
      f.onSent(100);
      f.onSent(100);
      t = 60000;
      expect(f.canSend(), true);
    });
  });
}
