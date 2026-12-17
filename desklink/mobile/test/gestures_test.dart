// The touch state machine, driven with synthetic pointer events and a fake clock. A port of
// server/test/gestures.js: the Android app must behave exactly like the phone page.
import 'dart:ui' show Rect;

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/gestures.dart';

// the drawn (letterboxed) picture: 400x300 at (20,50) inside a 440x400 viewport
const base = Rect.fromLTWH(20, 50, 400, 300);
const viewport = Rect.fromLTWH(0, 0, 440, 400);

class Rig {
  Rig({TouchMode mode = TouchMode.trackpad, GestureConfig? config}) {
    g = GestureEngine(config: config ?? GestureConfig.defaults(), emit: ev.add, base: () => base, viewport: () => viewport, mode: mode);
  }
  late final GestureEngine g;
  final ev = <GestureEvent>[];
  List<GestureEvent> take() {
    final r = List.of(ev);
    ev.clear();
    return r;
  }
}

String shape(List<GestureEvent> l) => l
    .map((e) => switch (e) {
          Move() => 'move',
          Down(:final b) => 'down$b',
          Up(:final b) => 'up$b',
          Wheel() => 'wheel',
          ViewEv() => 'view',
          Release() => 'release',
        })
    .join(',');

// two fingers (ids 1,2) at (150,200) and (250,200) move together in small steps (< pinchSlop: never a pinch)
void Function([double? t]) twoFingers(GestureEngine g, int steps, double sx, double sy, [double t0 = 0]) {
  var x1 = 150.0, x2 = 250.0, y = 200.0, t = t0;
  g.pointerDown(1, x1, y, t);
  g.pointerDown(2, x2, y, t + 5);
  for (var i = 0; i < steps; i++) {
    t += 10;
    x1 += sx;
    x2 += sx;
    y += sy;
    g.pointerMove(1, x1, y, t);
    g.pointerMove(2, x2, y, t + 1);
  }
  return ([double? tt]) {
    final u = tt ?? t + 50;
    g.pointerUp(1, x1, y, u);
    g.pointerUp(2, x2, y, u + 1);
  };
}

void main() {
  test('one-finger tap = move + left click; a slow touch is not a click', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 80);
    final e = r.take();
    expect(shape(e), 'move,down0,up0');
    expect((e[0] as Move).x, closeTo(0.5, 1e-9), reason: 'the virtual cursor starts in the middle');
    expect(r.g.heldButtons, isEmpty);
    r.g.pointerDown(1, 200, 200, 1000);
    r.g.pointerUp(1, 200, 200, 1400);
    expect(r.take(), isEmpty);
  });

  test('trackpad drag moves the virtual cursor by the finger delta, no click', () {
    final r = Rig();
    r.g.pointerDown(1, 100, 100, 0);
    r.g.pointerMove(1, 105, 100, 10);
    expect(r.take(), isEmpty, reason: 'inside the slop');
    r.g.pointerMove(1, 140, 100, 20);
    r.g.pointerUp(1, 140, 100, 400);
    final e = r.take();
    expect(shape(e), 'move');
    expect((e[0] as Move).x, closeTo(0.5 + 40 * 1.8 / 400, 1e-9));
    expect((e[0] as Move).y, closeTo(0.5, 1e-9));
  });

  test('the pointer speed comes from the configuration, not from a constant', () {
    final r = Rig(config: GestureConfig.defaults()..sens = 3.6);
    r.g.pointerDown(1, 100, 100, 0);
    r.g.pointerMove(1, 140, 100, 20);
    expect((r.take().single as Move).x, closeTo(0.5 + 40 * 3.6 / 400, 1e-9));
  });

  test('two-finger tap = right click', () {
    final r = Rig();
    r.g.pointerDown(1, 150, 200, 0);
    r.g.pointerDown(2, 250, 200, 10);
    r.g.pointerUp(1, 150, 200, 90);
    r.g.pointerUp(2, 250, 200, 100);
    expect(shape(r.take()), 'move,down2,up2');
  });

  test('long press without movement = right click, while the finger is still down; moving cancels it', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.tick(300);
    expect(r.take(), isEmpty);
    r.g.tick(600);
    expect(shape(r.take()), 'move,down2,up2');
    r.g.tick(900);
    r.g.pointerUp(1, 200, 200, 1000);
    expect(r.take(), isEmpty, reason: 'no extra click on release');
    r.g.pointerDown(1, 200, 200, 2000);
    r.g.pointerMove(1, 260, 200, 2100);
    r.g.tick(2700);
    r.g.pointerUp(1, 260, 200, 2800);
    expect(shape(r.take()).contains('down2'), isFalse);
  });

  test('the long-press time is configurable', () {
    final r = Rig(config: GestureConfig.defaults()..longMs = 900);
    r.g.pointerDown(1, 200, 200, 0);
    r.g.tick(700);
    expect(r.take(), isEmpty);
    r.g.tick(950);
    expect(shape(r.take()), 'move,down2,up2');
  });

  test('double tap + hold + drag = left drag (down, moves, up)', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 60);
    expect(shape(r.take()), 'move,down0,up0');
    r.g.pointerDown(1, 202, 201, 200);
    expect(shape(r.take()), 'move,down0');
    expect(r.g.heldButtons, [0]);
    r.g.pointerMove(1, 260, 201, 300);
    r.g.pointerMove(1, 300, 230, 330);
    r.g.pointerUp(1, 300, 230, 600);
    final e = r.take();
    expect(shape(e), 'move,move,up0');
    expect((e[1] as Move).x, greaterThan((e[0] as Move).x));
    expect((e[1] as Move).y, greaterThan((e[0] as Move).y));
    expect(r.g.heldButtons, isEmpty);
  });

  test('DRAG MODE (trackpad): the button goes down when the finger starts to move, the finger drags, lifting drops it; a tap is still a click', () {
    final r = Rig();
    r.g.setDragMode(true);
    expect(shape(r.take()), '', reason: 'nothing was held: no needless «release»');
    r.g.pointerDown(1, 200, 200, 0);
    expect(shape(r.take()), '', reason: 'a touch alone presses nothing yet');
    expect(r.g.heldButtons, isEmpty);
    r.g.pointerMove(1, 260, 201, 100);
    expect(r.g.heldButtons, [0]);
    r.g.pointerMove(1, 300, 230, 130);
    r.g.pointerUp(1, 300, 230, 400);
    final e = r.take();
    expect(shape(e), 'down0,move,move,up0');
    expect((e[2] as Move).x, greaterThan((e[1] as Move).x));
    expect(r.g.heldButtons, isEmpty);
    // a tap without moving = a click
    r.g.pointerDown(1, 200, 200, 1000);
    r.g.pointerUp(1, 200, 200, 1050);
    expect(shape(r.take()), 'move,down0,up0');
    // a held touch without moving is still a right click (long press)
    r.g.pointerDown(1, 200, 200, 2000);
    r.g.tick(2000 + 900);
    expect(shape(r.take()), 'move,down2,up2');
    r.g.pointerUp(1, 200, 200, 3000);
    r.take();
  });

  test('DRAG MODE: a second finger (scroll / pinch / right tap) never leaves a stray left click', () {
    final r = Rig();
    r.g.setDragMode(true);
    r.g.pointerDown(1, 150, 200, 0);
    r.g.pointerDown(2, 250, 200, 5);
    expect(r.g.heldButtons, isEmpty);
    r.g.pointerUp(1, 150, 200, 60);
    r.g.pointerUp(2, 250, 200, 61);
    expect(shape(r.take()), isNot(contains('down0')), reason: 'a two-finger tap is a right click, never a left one');
  });

  test('DRAG MODE (direct): the finger is the pointer; moving drags from where it landed', () {
    final r = Rig(mode: TouchMode.direct);
    r.g.setDragMode(true);
    r.g.pointerDown(1, 200, 200, 0);
    r.take();
    r.g.pointerMove(1, 260, 220, 100);
    expect(r.g.heldButtons, [0]);
    r.g.pointerUp(1, 300, 230, 400);
    expect(shape(r.take()), contains('up0'));
    expect(r.g.heldButtons, isEmpty);
  });

  test('turning drag mode off while dragging lets go of the button; cancel() while dragging does too', () {
    final r = Rig();
    r.g.setDragMode(true);
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerMove(1, 260, 201, 100);
    expect(r.g.heldButtons, [0]);
    r.take();
    r.g.setDragMode(false);
    expect(r.g.heldButtons, isEmpty);
    expect(shape(r.take()), 'up0,release');
    r.g.setDragMode(true);
    r.g.pointerDown(1, 200, 200, 1000);
    r.g.pointerMove(1, 260, 201, 1100);
    expect(r.g.heldButtons, [0]);
    r.g.cancel();
    expect(r.g.heldButtons, isEmpty);
  });

  test('double tap + drag: the default window fits a real finger (a slower second tap, a little to the side)', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 60);
    r.take();
    // 400 ms after the first tap and 70 px away: slower and sloppier than the old 320 ms / 48 px, still one gesture
    r.g.pointerDown(1, 270, 200, 460);
    expect(shape(r.take()), 'move,down0', reason: 'the second touch presses the button, so dragging works');
    expect(r.g.heldButtons, [0]);
  });

  test('the double-tap window comes from the config: a shorter one makes the same second touch a normal tap', () {
    final r = Rig(config: GestureConfig.defaults()..doubleMs = 200..doubleDist = 30);
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 60);
    r.take();
    r.g.pointerDown(1, 200, 200, 330);
    expect(r.take(), isEmpty, reason: '270 ms after the first tap is outside a 200 ms window');
    expect(r.g.heldButtons, isEmpty);
  });

  test('a quick second tap is the second click of a double click; too late is a normal tap', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 60);
    r.take();
    r.g.pointerDown(1, 200, 200, 200);
    r.g.pointerUp(1, 200, 200, 260);
    expect(shape(r.take()), 'move,down0,up0');
    r.g.pointerDown(1, 200, 200, 2000);
    r.g.pointerUp(1, 200, 200, 2050);
    expect(shape(r.take()), 'move,down0,up0');
  });

  test('two-finger drag = wheel, natural direction, clamped per event, no click afterwards', () {
    final r = Rig();
    r.g.pointerDown(1, 150, 200, 0);
    r.g.pointerDown(2, 250, 200, 5);
    r.g.pointerMove(1, 150, 200, 10);
    r.g.pointerMove(2, 250, 200, 11);
    r.g.pointerMove(1, 150, 230, 20);
    r.g.pointerMove(2, 250, 230, 21);
    r.take();
    r.g.pointerMove(1, 150, 250, 30);
    r.g.pointerMove(2, 250, 250, 31);
    var e = r.take();
    expect(e.whereType<Wheel>().fold<int>(0, (a, x) => a + x.dy), 60, reason: 'finger down 20px -> dy = +20 * 3');
    expect(e.every((x) => x is Wheel), isTrue);
    r.g.pointerMove(1, 150, 150, 40);
    r.g.pointerMove(2, 250, 150, 41);
    e = r.take();
    expect(e.whereType<Wheel>().fold<int>(0, (a, x) => a + x.dy), -300);
    r.g.pointerMove(1, 150, -1500, 50);
    r.g.pointerMove(2, 250, -1500, 51);
    e = r.take();
    expect(e.whereType<Wheel>().every((x) => x.dy.abs() <= 2400), isTrue);
    expect(e.whereType<Wheel>().any((x) => x.dy == -2400), isTrue);
    r.g.pointerUp(1, 150, -1500, 60);
    r.g.pointerUp(2, 250, -1500, 61);
    expect(r.take(), isEmpty);
    expect(r.g.view, (scale: 1.0, tx: 0.0, ty: 0.0));
  });

  test('"invert scroll" flips both axes and wheel speed scales them', () {
    final r = Rig(config: GestureConfig.defaults()..invertScroll = true..wheelK = 6);
    r.g.pointerDown(1, 150, 200, 0);
    r.g.pointerDown(2, 250, 200, 5);
    r.g.pointerMove(1, 150, 200, 10);
    r.g.pointerMove(2, 250, 200, 11);
    r.g.pointerMove(1, 150, 230, 20);
    r.g.pointerMove(2, 250, 230, 21);
    r.take();
    r.g.pointerMove(1, 150, 250, 30);
    r.g.pointerMove(2, 250, 250, 31);
    expect(r.take().whereType<Wheel>().fold<int>(0, (a, x) => a + x.dy), -120);
  });

  test('horizontal two-finger drag: finger right -> dx < 0, finger left -> dx > 0', () {
    var r = Rig();
    var up = twoFingers(r.g, 6, 10, 0);
    var e = r.take();
    expect(e.isNotEmpty && e.every((x) => x is Wheel && x.dy == 0 && x.dx < 0), isTrue, reason: shape(e));
    up();
    expect(r.take(), isEmpty);
    r = Rig();
    up = twoFingers(r.g, 6, -10, 0);
    e = r.take();
    expect(e.every((x) => x is Wheel && x.dx > 0), isTrue);
    up();
  });

  test('zoomed in: a two-finger parallel drag PANS locally (no host wheel), clamped; at scale 1 it scrolls again', () {
    final r = Rig();
    r.g.setView(3, 0, 0);
    r.take();
    final v0 = r.g.view;
    expect(v0.scale, 3);
    var up = twoFingers(r.g, 5, -10, 0);
    var e = r.take();
    expect(e.isNotEmpty && e.every((x) => x is ViewEv), isTrue, reason: shape(e));
    expect(r.g.view.tx, lessThan(v0.tx));
    expect(r.g.view.tx - v0.tx, inInclusiveRange(-51, -29));
    up();
    expect(r.take(), isEmpty);
    up = twoFingers(r.g, 200, 10, 10, 1000);
    r.take();
    final d = r.g.drawn();
    expect(d.left <= viewport.left + 1e-6 && d.right >= viewport.right - 1e-6, isTrue, reason: 'horizontal clamp');
    expect(d.top <= viewport.top + 1e-6 && d.bottom >= viewport.bottom - 1e-6, isTrue, reason: 'vertical clamp');
    up();
    r.take();
    r.g.resetView();
    r.take();
    final up3 = twoFingers(r.g, 6, 0, 10, 5000);
    expect(r.take().whereType<Wheel>().any((x) => x.dy > 0), isTrue);
    up3();
  });

  test('pinch = local zoom only (no network events), limits respected, nothing clicked after', () {
    final r = Rig();
    r.g.pointerDown(1, 170, 200, 0);
    r.g.pointerDown(2, 270, 200, 5);
    r.g.pointerMove(1, 170, 200, 8);
    r.g.pointerMove(2, 270, 200, 9);
    r.g.pointerMove(1, 150, 200, 20);
    r.g.pointerMove(2, 290, 200, 21);
    r.g.pointerMove(1, 100, 200, 30);
    r.g.pointerMove(2, 340, 200, 31);
    final e = r.take();
    expect(e.isNotEmpty && e.every((x) => x is ViewEv), isTrue, reason: shape(e));
    expect(r.g.view.scale, greaterThan(1.5));
    r.g.pointerUp(1, 100, 200, 100);
    r.g.pointerUp(2, 340, 200, 101);
    expect(r.take(), isEmpty);
    for (var i = 0; i < 40; i++) {
      final t = 200.0 + i * 10;
      r.g.pointerDown(1, 100, 200, t);
      r.g.pointerDown(2, 110, 200, t);
      r.g.pointerMove(1, 100, 200, 205);
      r.g.pointerMove(2, 110, 200, 206);
      r.g.pointerMove(1, 20, 200, 207);
      r.g.pointerMove(2, 400, 200, 208);
      r.g.pointerMove(1, 10, 200, 209);
      r.g.pointerMove(2, 420, 200, 210);
      r.g.pointerUp(1, 10, 200, 211);
      r.g.pointerUp(2, 420, 200, 212);
    }
    expect(r.g.view.scale, lessThanOrEqualTo(6 + 1e-9));
    r.g.resetView();
    expect(r.g.view, (scale: 1.0, tx: 0.0, ty: 0.0));
  });

  test('coordinates stay correct under zoom (direct mode taps the picture point under the finger)', () {
    final r = Rig();
    r.g.pointerDown(1, 170, 200, 0);
    r.g.pointerDown(2, 270, 200, 5);
    r.g.pointerMove(1, 170, 200, 8);
    r.g.pointerMove(2, 270, 200, 9);
    r.g.pointerMove(1, 100, 200, 20);
    r.g.pointerMove(2, 340, 200, 21);
    r.g.pointerMove(1, 60, 200, 30);
    r.g.pointerMove(2, 380, 200, 31);
    r.g.pointerUp(1, 60, 200, 40);
    r.g.pointerUp(2, 380, 200, 41);
    r.take();
    final d = r.g.drawn();
    const px = 220.0, py = 200.0;
    r.g.setMode(TouchMode.direct);
    r.take();
    r.g.pointerDown(1, px, py, 1000);
    r.g.pointerUp(1, px, py, 1050);
    final e = r.take();
    final mv = e.whereType<Move>().last;
    expect(mv.x, closeTo((px - d.left) / d.width, 0.02));
    expect(mv.y, closeTo((py - d.top) / d.height, 0.02));
    expect(shape(e.sublist(e.length - 2)), 'down0,up0');
  });

  test('direct mode: the centre is 0.5 even letterboxed, the letterbox clamps, a drag is down+moves+up', () {
    final r = Rig(mode: TouchMode.direct);
    r.g.pointerDown(1, 220, 200, 0);
    r.g.pointerUp(1, 220, 200, 60);
    var mv = r.take().whereType<Move>().last;
    expect(mv.x, closeTo(0.5, 0.02));
    expect(mv.y, closeTo(0.5, 0.02));
    r.g.pointerDown(1, 5, 10, 1000);
    r.g.pointerUp(1, 5, 10, 1050);
    mv = r.take().whereType<Move>().last;
    expect((mv.x, mv.y), (0.0, 0.0));
    r.g.pointerDown(1, 100, 100, 2000);
    r.g.pointerMove(1, 160, 140, 2050);
    r.g.pointerUp(1, 160, 140, 2100);
    expect(shape(r.take()).split(',').where((x) => x != 'move').join(','), 'down0,up0');
  });

  test('cancel ALWAYS releases a held button; a second finger lets go of a drag first', () {
    final r = Rig();
    r.g.pointerDown(1, 200, 200, 0);
    r.g.pointerUp(1, 200, 200, 60);
    r.take();
    r.g.pointerDown(1, 200, 200, 150);
    expect(r.g.heldButtons, [0]);
    r.g.pointerMove(1, 260, 200, 200);
    r.take();
    r.g.cancel();
    expect(shape(r.take()), 'up0,release');
    expect(r.g.heldButtons, isEmpty);
    expect(r.g.active, isFalse);
    r.g.pointerUp(1, 260, 200, 300);
    expect(r.take(), isEmpty, reason: 'a stray up after cancel does nothing');
    r.g.cancel();
    expect(shape(r.take()), 'release');
    r.g.pointerDown(1, 200, 200, 1000);
    r.g.pointerUp(1, 200, 200, 1050);
    r.take();
    r.g.pointerDown(1, 200, 200, 1150);
    r.g.pointerDown(2, 260, 200, 1160);
    expect(shape(r.take()), 'move,down0,up0');
    r.g.cancel();
    r.take();
    final d = Rig(mode: TouchMode.direct);
    d.g.pointerDown(1, 100, 100, 0);
    d.g.pointerMove(1, 150, 150, 30);
    expect(d.g.heldButtons, [0]);
    d.take();
    d.g.cancel();
    expect(shape(d.take()), 'up0,release');
  });

  test('fuzz: over 4000 random touches every down is matched by an up and never two are open', () {
    final r = Rig();
    var seed = 12345;
    double rnd() {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    }

    var t = 0.0;
    final down = <int>{};
    for (var i = 0; i < 4000; i++) {
      t += (rnd() * 120).floor();
      final id = 1 + (rnd() * 3).floor();
      final x = rnd() * 440, y = rnd() * 400, op = rnd();
      if (op < 0.3) {
        if (down.add(id)) r.g.pointerDown(id, x, y, t);
      } else if (op < 0.75) {
        if (down.contains(id)) r.g.pointerMove(id, x, y, t);
      } else if (op < 0.95) {
        if (down.remove(id)) r.g.pointerUp(id, x, y, t);
      } else if (op < 0.97) {
        r.g.tick(t);
      } else {
        down.clear();
        r.g.cancel();
      }
    }
    down.clear();
    r.g.cancel();
    var open = 0;
    for (final e in r.ev) {
      if (e is Down) open++;
      if (e is Up) open--;
      expect(open >= 0 && open <= 1, isTrue, reason: 'unbalanced at $e');
    }
    expect(open, 0);
    expect(r.g.heldButtons, isEmpty);
  });

  test('pointer acceleration: off = one steady speed; on = a quick finger goes further than a slow one for the same distance', () {
    double travel(double accel, int steps) {
      final r = Rig(config: GestureConfig.defaults()..accel = accel);
      double t = 0;
      r.g.pointerDown(1, 200, 200, t);
      final per = 24 / steps;
      for (var i = 1; i <= steps; i++) {
        t += 16;
        r.g.pointerMove(1, 200 + per * i, 200, t);
      }
      r.g.pointerUp(1, 224, 200, t + 600);
      return r.g.cursor.x - 0.5;
    }

    final slowOff = travel(0, 30), fastOff = travel(0, 2);
    expect(
      fastOff,
      closeTo(slowOff, 0.02),
      reason:
          'no acceleration: the same distance goes the same way, however fast',
    );
    final slowOn = travel(1, 30), fastOn = travel(1, 2);
    expect(
      fastOn,
      greaterThan(slowOn * 1.4),
      reason: 'fast=$fastOn slow=$slowOn',
    );
    expect(
      slowOn,
      greaterThanOrEqualTo(slowOff),
      reason: 'acceleration never slows the pointer down',
    );
    // the gain is capped (a flick cannot throw the pointer across the screen unboundedly)
    final c = GestureConfig.defaults()..accel = 1;
    expect(c.gain(10000), c.gain(c.accelRef * c.accelCap));
    expect(
      GestureConfig.defaults().gain(5),
      GestureConfig.defaults().sens,
      reason: 'the plain engine has acceleration 0',
    );
  });
}
