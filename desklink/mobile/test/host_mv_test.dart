// «More than one person on this phone»: who touches it, what everybody is told, and that OFF changes nothing.
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/host/host_input.dart';
import 'package:zaki_link_mobile/core/host/host_mv.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

class _Platform implements HostPlatform {
  bool control = true;
  final List<HostCmd> cmds = [];
  @override
  bool get controlReady => control;
  @override
  ({int w, int h}) get screenSize => (w: 1080, h: 2400);
  @override
  void startFrames(HostCfg c) {}
  @override
  void setFrames(HostCfg c) {}
  @override
  void stopFrames() {}
  @override
  void requestFrame() {}
  @override
  void input(List<HostCmd> c) => cmds.addAll(c);
}

class _Rig {
  _Rig({bool mv = true, String mode = 'ask', int max = 4}) {
    core = HostCore(
      send: sent.add,
      sendBinary: (_) {},
      platform: platform,
      consent: (ask) => Future.value(HostGrant.control),
      now: () => now,
      rand: (n) => Uint8List.fromList(List<int>.generate(n, (i) => i + 1)),
    )
      ..enabled = true
      ..password = 'ABCD2345'
      ..mvOn = mv
      ..mvMode = mode
      ..mvMax = max;
  }
  int now = 1000000;
  final platform = _Platform();
  final List<Map<String, Object?>> sent = [];
  late HostCore core;

  List<Map<String, Object?>> to(int v, String t, [String? op]) => [
    for (final m in sent)
      if (m['to'] == v && m['t'] == t && (op == null || m['op'] == op)) m,
  ];

  Future<void> join(int v, {bool hello = true, String name = ''}) async {
    core.onIncoming(v);
    final ch = sent.where((m) => m['t'] == 'challenge' && m['to'] == v);
    if (ch.isEmpty) return; // refused at the door («busy»)
    final nonce = ch.last['nonce'] as String;
    core.onText({'t': 'auth', 'from': v, 'mac': hmacHex('ABCD2345', nonce)});
    await Future<void>.delayed(Duration.zero);
    if (hello) core.onText({'t': 'hello', 'from': v, 'name': name.isEmpty ? 'dev$v' : name, 'caps': {'fa': false, 'mv': 1}});
  }

  void tap(int v, double x, double y) {
    now += 100;
    core.onText({'t': 'input', 'from': v, 'k': 'mm', 'x': x, 'y': y});
    core.onText({'t': 'input', 'from': v, 'k': 'md', 'b': 0});
    core.onText({'t': 'input', 'from': v, 'k': 'mu', 'b': 0});
  }

  Map<String, Object?> state(int v) => to(v, 'ctrl', 'ctl_state').last;
}

void main() {
  test('OFF (the default): a second viewer is «busy», nothing about control or pointers is ever sent, caps carry no mv', () async {
    final r = _Rig(mv: false);
    await r.join(7);
    await r.join(8, hello: false);
    expect(r.to(8, 'reject').single['reason'], 'busy');
    expect(((r.to(7, 'accept').single['caps']) as Map).containsKey('mv'), isFalse);
    r.tap(7, 0.5, 0.5);
    expect(r.platform.cmds.single['op'], 'tap', reason: 'one viewer: its touch is made as always');
    expect(r.sent.where((m) => m['t'] == 'roster' || m['t'] == 'cursors' || m['op'] == 'ctl_state'), isEmpty);
  });

  test('OFF: «take the control» is answered «denied: off»', () async {
    final r = _Rig(mv: false);
    await r.join(7);
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'ctl_take'});
    expect(r.to(7, 'ctrl', 'ctl_denied').single['reason'], 'off');
  });

  test('ON: two people get in, the accept says mv, each has its own colour, a lone viewer holds the touch until somebody joins', () async {
    final r = _Rig();
    await r.join(7);
    expect((r.to(7, 'accept').single['caps'] as Map)['mv'], 1);
    expect(r.state(7)['holder'], 7, reason: 'alone: it holds it');
    await r.join(8);
    final roster = r.to(7, 'roster').last['list'] as List;
    expect(roster.length, 2);
    final colors = {for (final e in roster) (e as Map)['color']};
    expect(colors.length, 2, reason: 'two different colours');
    expect(colors.every((c) => kMvPalette.contains(c)), isTrue);
    expect(r.state(8)['holder'], 7, reason: 'the second one joining takes nothing');
    expect(r.state(8)['control'], true);
  });

  test('ON: only the holder\'s touches are made; the other one\'s pointer is shown to everybody else', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8, name: 'سامر');
    r.tap(8, 0.2, 0.3);
    expect(r.platform.cmds, isEmpty, reason: 'not the holder: nothing is touched');
    final cur = r.to(7, 'cursors').last;
    expect(cur['ctl'], 7);
    final list = (cur['list'] as List).cast<Map>();
    expect(list.single['id'], 8);
    expect(list.single['x'], 0.2);
    expect(list.single['y'], 0.3);
    expect(r.to(8, 'cursors').where((m) => (m['list'] as List).any((e) => (e as Map)['id'] == 8)), isEmpty, reason: 'nobody is shown its own pointer');
    r.tap(7, 0.5, 0.5);
    expect(r.platform.cmds.single['op'], 'tap');
  });

  test('ON, mode «ask»: pressing «take» gives the touch at once; the previous holder is told and its touches are dropped', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    expect(r.core.holder, 8);
    expect(r.state(7)['holder'], 8);
    expect(r.state(8)['holder'], 8);
    r.platform.cmds.clear();
    r.tap(7, 0.5, 0.5);
    expect(r.platform.cmds, isEmpty);
    r.tap(8, 0.4, 0.4);
    expect(r.platform.cmds.single['op'], 'tap');
  });

  test('ON, mode «host»: the request waits (asked: true) until the person gives the touch', () async {
    final r = _Rig(mode: 'host');
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    expect(r.core.holder, 7);
    expect(r.core.asked, {8});
    expect(r.state(8)['asked'], true);
    r.core.mvGive(8);
    expect(r.core.holder, 8);
    expect(r.core.asked, isEmpty);
    expect(r.state(8).containsKey('asked'), isFalse);
  });

  test('a viewer lets the touch go: nobody holds it (the phone says so), and the person can take it for themselves', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'ctl_release'});
    expect(r.core.holder, isNull);
    expect(r.state(8)['host'], true);
    r.platform.cmds.clear();
    r.tap(7, 0.5, 0.5);
    r.tap(8, 0.5, 0.5);
    expect(r.platform.cmds, isEmpty, reason: 'nobody holds it');
    r.core.mvGive(8);
    expect(r.core.holder, 8);
    r.core.mvHostTake();
    expect(r.core.holder, isNull);
    expect(r.core.hostHeld, isTrue);
  });

  test('the holder leaves: the one who is left holds the touch; the roster shrinks', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.endSession(7);
    expect(r.core.holder, 8);
    expect((r.to(8, 'roster').last['list'] as List).length, 1);
  });

  test('the person makes one viewer watch-only: it loses the touch if it held it and cannot take it again', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.mvSetControl(7, false);
    expect(r.core.holder, isNull);
    expect(r.state(7)['control'], false);
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'ctl_take'});
    expect(r.to(7, 'ctrl', 'ctl_denied').last['reason'], 'view_only');
    r.core.mvSetControl(7, true);
    expect(r.state(7)['control'], true);
  });

  test('the number of people is the one in Settings (3rd is «busy» with max 2)', () async {
    final r = _Rig(max: 2);
    await r.join(7);
    await r.join(8);
    await r.join(9, hello: false);
    expect(r.to(9, 'reject').single['reason'], 'busy');
    expect(r.core.sessions.length, 2);
  });

  test('turning it OFF: viewers are told, the first stays, the others are ended, nothing stays held', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.mvOn = false;
    r.core.mvApply(was: true);
    expect(r.to(7, 'ctrl', 'ctl_state').last['off'], true);
    expect(r.core.sessions.map((s) => s.id), [7]);
    expect(r.core.holder, isNull);
    expect(r.to(8, 'bye').single['reason'], 'closed');
  });

  test('an old viewer that never says «mv» in its hello is sent no new message', () async {
    final r = _Rig();
    await r.join(7);
    r.core.onText({'t': 'hello', 'from': 9, 'caps': {'fa': false}}); // not a session: ignored
    await r.join(8, hello: false);
    r.core.onText({'t': 'hello', 'from': 8, 'name': 'old', 'caps': {'fa': false}});
    expect(r.to(8, 'roster'), isEmpty);
    expect(r.to(8, 'cursors'), isEmpty);
    expect(r.to(8, 'ctrl', 'ctl_state'), isEmpty);
  });


  test('only the holder fills the phone clipboard', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'clip', 'from': 8, 'text': 'not yours'});
    expect(r.platform.cmds.where((c) => c['op'] == 'clip'), isEmpty);
    r.core.onText({'t': 'clip', 'from': 7, 'text': 'mine'});
    expect(r.platform.cmds.where((c) => c['op'] == 'clip').length, 1);
  });

  test('mode «ask» while the person holds the touch: a viewer\'s «take» waits for the person', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.mvHostTake();
    r.now += 1000;
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    expect(r.core.holder, isNull);
    expect(r.core.asked, {8});
  });

  test('turning it OFF when the first viewer was not the one touching: it stays, but only watching', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    r.core.mvOn = false;
    r.core.mvApply(was: true);
    expect(r.core.sessions.single.id, 7);
    expect(r.core.sessions.single.control, isFalse);
  });

  test('names off: nobody is sent another person\'s name; a name with control characters is cleaned', () async {
    final r = _Rig();
    r.core.mvLabels = false;
    await r.join(7, name: 'a\u202eb\nc');
    await r.join(8, name: 'x');
    final list = r.to(8, 'roster').last['list'] as List;
    expect(list.every((e) => (e as Map)['name'] == ''), isTrue);
    expect(r.to(8, 'roster').last['lbl'], false);
    expect(r.core.sessions.first.name, 'a b c');
  });

  test('a watch-only viewer loses its files; a repeated «take» within half a second is ignored', () async {
    final r = _Rig(mode: 'host');
    r.core.filesAllowed = () => true;
    await r.join(7);
    await r.join(8);
    r.core.mvSetControl(7, false);
    expect(r.core.fileChunkOk(7), isFalse);
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    final n = r.sent.length;
    r.core.onText({'t': 'ctrl', 'from': 8, 'op': 'ctl_take'});
    expect(r.sent.length, n, reason: 'the second press right after the first says nothing');
  });


  test('a viewer whose line came back is told again who holds the touch; a number lowered sends the newest home', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.core.onText({'t': 'peer', 'from': 8, 'state': 'down'});
    r.core.onText({'t': 'ctrl', 'from': 7, 'op': 'ctl_release'});
    final n = r.to(8, 'ctrl', 'ctl_state').length;
    r.core.onText({'t': 'peer', 'from': 8, 'state': 'up'});
    expect(r.to(8, 'ctrl', 'ctl_state').length, n + 1);
    expect(r.state(8)['host'], true);
    r.core.mvMax = 2;
    await r.join(9, hello: false);
    r.core.mvMax = 2;
    r.core.mvApply(was: true);
    expect(r.core.sessions.length, 2);
  });

  test('the last other person leaves: the one still here gets one empty pointer list', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.tap(8, 0.3, 0.3);
    r.tap(7, 0.6, 0.6);
    r.core.endSession(8);
    final last = r.to(7, 'cursors').last;
    expect(last['list'], isEmpty);
  });

  test('only the first viewer\'s leaving cancels the file transfers', () async {
    final r = _Rig();
    var cancelled = 0;
    r.core.onFilesPeerEnded = () => cancelled++;
    await r.join(7);
    await r.join(8);
    r.core.endSession(8);
    expect(cancelled, 0);
    r.core.endSession(7);
    expect(cancelled, 1);
  });

  test('flush(): the last move of a burst, held back by the rate limit, is sent by the next look after the limit, with no one-second tick', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    r.tap(8, 0.2, 0.3);
    final seen = r.to(7, 'cursors').length;
    r.core.onText({'t': 'input', 'from': 8, 'k': 'mm', 'x': 0.9, 'y': 0.3}); // inside the 80 ms limit: held back
    expect(r.to(7, 'cursors').length, seen);
    r.core.flush(); // too early: still held back
    expect(r.to(7, 'cursors').length, seen);
    r.now += 100;
    r.core.flush();
    final last = (r.to(7, 'cursors').last['list'] as List).cast<Map>().single;
    expect(last['x'], 0.9);
    final n = r.to(7, 'cursors').length;
    r.core.flush(); // nothing new: nothing sent
    expect(r.to(7, 'cursors').length, n);
  });

  // ---------------------------------------------------------------- coloured dots on the phone's own screen
  test('stopAll (sharing switched off): every viewer gets «bye» and nothing else, no roster / control state / pointers first', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    await r.join(9);
    r.tap(8, 0.2, 0.3);
    final before = r.sent.length;
    r.core.stopAll();
    final after = r.sent.skip(before).toList();
    expect(after.map((m) => m['t']).toSet(), {'bye'}, reason: 'only «bye», to everybody');
    expect(after.map((m) => m['to']! as int).toList()..sort(), [7, 8, 9], reason: 'once each');
    expect(r.core.hasSession, isFalse);
    expect(r.core.holder, isNull);
  });

  test('a viewer who leaves alone still makes the others hear about it (the roster and the control state follow)', () async {
    final r = _Rig();
    await r.join(7);
    await r.join(8);
    await r.join(9);
    final before = r.sent.length;
    r.core.endSession(8);
    final after = r.sent.skip(before).toList();
    expect(after.where((m) => m['t'] == 'roster' && m['to'] == 7), isNotEmpty);
    expect(after.where((m) => m['t'] == 'roster' && m['to'] == 9), isNotEmpty);
  });

  test('pointers on the phone: OFF by default - nothing is ever handed to the screen', () async {
    final r = _Rig();
    final seen = <List<Map<String, Object?>>>[];
    r.core.onPointers = seen.add;
    await r.join(7);
    await r.join(8);
    r.tap(8, 0.2, 0.3);
    r.tap(7, 0.5, 0.5);
    expect(r.core.pointersOn, isFalse);
    expect(seen, isEmpty);
  });

  test('pointers on the phone: ON shows each person who moved, with their colour and name, where their pointer is', () async {
    final r = _Rig();
    final seen = <List<Map<String, Object?>>>[];
    r.core.onPointers = (l) => seen.add([for (final e in l) Map<String, Object?>.from(e)]);
    r.core.setPointers(true);
    await r.join(7, name: 'Sami');
    await r.join(8, name: 'Lina');
    expect(seen.where((l) => l.isNotEmpty), isEmpty, reason: 'nobody has moved yet: no dot');
    r.tap(8, 0.2, 0.3);
    final one = seen.last.single;
    expect([one['id'], one['x'], one['y'], one['name']], [8, 0.2, 0.3, 'Lina']);
    expect(kMvPalette, contains(one['color']));
    r.tap(7, 0.6, 0.7);
    final two = seen.last;
    expect(two.map((e) => e['id']).toSet(), {7, 8}, reason: 'the one touching is shown too');
    expect(two.map((e) => e['color']).toSet().length, 2, reason: 'each has its own colour');
  });

  test('pointers on the phone: «names shown» off means no names, a person leaving takes its dot, switching off clears everything', () async {
    final r = _Rig();
    final seen = <List<Map<String, Object?>>>[];
    r.core.onPointers = (l) => seen.add([for (final e in l) Map<String, Object?>.from(e)]);
    r.core.mvLabels = false;
    r.core.setPointers(true);
    await r.join(7, name: 'Sami');
    await r.join(8, name: 'Lina');
    r.tap(7, 0.5, 0.5);
    r.tap(8, 0.2, 0.3);
    expect(seen.last.every((e) => e['name'] == ''), isTrue);
    r.core.endSession(8);
    expect(seen.last.map((e) => e['id']), [7]);
    r.core.setPointers(false);
    expect(seen.last, isEmpty, reason: 'switched off: nothing stays drawn');
    final n = seen.length;
    r.tap(7, 0.4, 0.4);
    expect(seen.length, n, reason: 'and nothing more is sent');
  });

  test('pointers on the phone: «more than one person» off clears them (they need it), and a quick move is flushed by the next tick', () async {
    final r = _Rig();
    final seen = <List<Map<String, Object?>>>[];
    r.core.onPointers = (l) => seen.add([for (final e in l) Map<String, Object?>.from(e)]);
    r.core.setPointers(true);
    await r.join(7);
    await r.join(8);
    r.tap(8, 0.2, 0.3);
    final n = seen.length;
    // a second move less than 80 ms later is held back...
    r.core.onText({'t': 'input', 'from': 8, 'k': 'mm', 'x': 0.9, 'y': 0.9});
    expect(seen.length, n);
    // ...and sent by the next tick once the time has passed
    r.now += 200;
    r.core.tick();
    expect(seen.last.firstWhere((e) => e['id'] == 8)['x'], 0.9);
    r.core.mvOn = false;
    r.core.mvApply(was: true);
    expect(seen.last, isEmpty);
  });

  test('the pure decisions', () {
    expect(mvCapacity(on: false, max: 8), 1);
    expect(mvCapacity(on: true, max: 99), 8);
    expect(mvCapacity(on: true, max: 0), 2);
    expect(mvInputDecision(holder: 1, id: 1, control: true), 'ok');
    expect(mvInputDecision(holder: 1, id: 2, control: true), 'drop');
    expect(mvInputDecision(holder: 1, id: 1, control: false), 'drop');
    expect(mvInputDecision(holder: null, id: 1, control: true), 'drop');
    expect(mvTakeDecision(mode: 'ask', control: true, holder: 1, id: 2), 'grant');
    expect(mvTakeDecision(mode: 'host', control: true, holder: 1, id: 2), 'ask');
    expect(mvTakeDecision(mode: 'ask', control: true, holder: 2, id: 2), 'same');
    expect(mvTakeDecision(mode: 'ask', control: false, holder: 1, id: 2), 'deny:view_only');
    expect(mvColorFor(['#e8590c'], 1), '#1c7ed6');
    expect(mvModeOf('weird'), 'ask');
  });
}

