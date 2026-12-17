// Touch -> mouse gesture state machine (a port of server/mobile/gestures.js, same behaviour).
// Pure logic: no widgets, the time comes in with every call (milliseconds), and it only emits abstract events:
//   Move(x, y)        absolute pointer position, 0..1 of the remote screen
//   Down(b) / Up(b)   mouse button (0 left, 2 right)
//   Wheel(dx, dy)     host wheel units (Windows: dx > 0 scrolls right, dy > 0 scrolls up), already clamped; "natural":
//                     a finger dragging DOWN gives dy > 0, a finger dragging RIGHT gives dx < 0
//   ViewEv(scale, tx, ty)   LOCAL zoom / pan only, never sent to the host
//   Release           everything must be let go (cancel / app in background)
// TRACKPAD mode (phones): a virtual cursor is moved by finger deltas.
//   1 finger tap = left click | 2 finger tap = right click | long press = right click
//   double tap, then hold and drag = left drag | pinch = local zoom
//   DRAG MODE (switched on from the menu): the moment a one-finger touch starts to MOVE the left button goes down and the finger drags
//   what is under the pointer; lifting drops it. A tap is still a click, a held touch still a right click, two fingers still scroll / pinch.
//   2 fingers dragging: zoom 1 -> host wheel | zoomed in -> pans the zoomed picture locally
// DIRECT mode (tablets): the finger position IS the pointer position.
// A pressed button is ALWAYS paired with a release, also on cancel.
import 'dart:math' as math;
import 'dart:ui' show Rect;

import '../config/defaults.dart';

sealed class GestureEvent {
  const GestureEvent();
}

class Move extends GestureEvent {
  const Move(this.x, this.y);
  final double x, y;
  @override
  String toString() => 'Move($x, $y)';
}

class Down extends GestureEvent {
  const Down(this.b);
  final int b;
  @override
  String toString() => 'Down($b)';
}

class Up extends GestureEvent {
  const Up(this.b);
  final int b;
  @override
  String toString() => 'Up($b)';
}

class Wheel extends GestureEvent {
  const Wheel(this.dx, this.dy);
  final int dx, dy;
  @override
  String toString() => 'Wheel($dx, $dy)';
}

class ViewEv extends GestureEvent {
  const ViewEv(this.scale, this.tx, this.ty);
  final double scale, tx, ty;
  @override
  String toString() => 'View($scale, $tx, $ty)';
}

class Release extends GestureEvent {
  const Release();
  @override
  String toString() => 'Release';
}

enum TouchMode { trackpad, direct }

/// The numbers the engine runs on (all come from Settings, defaults from config/defaults.dart).
class GestureConfig {
  GestureConfig({
    this.tapMs = 260,
    this.longMs = 520,
    this.doubleMs = 320,
    this.doubleDist = 48,
    this.slop = 10,
    this.pinchSlop = 14,
    this.scrollSlop = 10,
    this.sens = 1.8,
    this.wheelK = 3,
    this.wheelMax = 2400,
    this.minScale = 1,
    this.maxScale = 6,
    this.invertScroll = false,
    this.accel = 0,
    this.accelRef = 8,
    this.accelCap = 3,
  });
  factory GestureConfig.defaults() => GestureConfig(
    tapMs: kTouch.tapMs,
    longMs: kTouch.longMs,
    doubleMs: kTouch.doubleMs,
    doubleDist: kTouch.doubleDist,
    slop: kTouch.slop,
    pinchSlop: kTouch.pinchSlop,
    scrollSlop: kTouch.scrollSlop,
    sens: kTouch.sensitivity,
    wheelK: kTouch.wheelK,
    wheelMax: kTouch.wheelMax,
    minScale: kTouch.minZoom,
    maxScale: kTouch.maxZoom,
    accel: 0, // the engine alone is the plain port of the phone page; the app sets it from Settings
    accelRef: kAccel.refPx,
    accelCap: kAccel.cap,
  );
  int tapMs, longMs, doubleMs;
  double doubleDist, slop, pinchSlop, scrollSlop, sens, wheelK;
  int wheelMax;
  double minScale, maxScale;
  bool invertScroll;

  /// pointer acceleration in trackpad mode (0 = off), see [AccelDefaults]
  double accel, accelRef, accelCap;

  /// how many times faster than [sens] the pointer moves for a finger that moved [px] pixels in one event
  double gain(double px) =>
      sens * (1 + accel * math.min(px / accelRef, accelCap));
}

double _clamp(num v, num lo, num hi) =>
    math.min(hi, math.max(lo, v)).toDouble();

class _Ptr {
  _Ptr(this.x0, this.y0, this.t0) : x = x0, y = y0;
  final double x0, y0;
  double x, y;
  final double t0;
}

class _Touch {
  _Touch(this.t0);
  final double t0;
  int max = 0;
  bool moved = false,
      multi = false,
      long = false,
      armed = false,
      dragging = false;
  double lx = 0, ly = 0;
  String? mode2;
  _Ref? ref;
}

class _Ref {
  _Ref(this.cx, this.cy, this.d) : sx = cx, sy = cy, sd = d;
  double cx, cy, d;
  final double sx, sy, sd;
}

class _Last {
  const _Last(this.t, this.x, this.y);
  final double t, x, y;
}

class GestureEngine {
  GestureEngine({
    required this.config,
    required this.emit,
    required this.base,
    Rect Function()? viewport,
    TouchMode mode = TouchMode.trackpad,
  }) : _viewport = viewport, // ignore: prefer_initializing_formals
       _mode = mode; // ignore: prefer_initializing_formals

  final GestureConfig config;
  final void Function(GestureEvent) emit;

  /// where the picture sits when not zoomed (in the same coordinates as the pointer positions)
  final Rect Function() base;
  final Rect Function()? _viewport;
  TouchMode _mode;

  final Map<int, _Ptr> _pointers = {};
  double _cx = 0.5, _cy = 0.5; // virtual cursor (trackpad mode)
  double _scale = 1, _tx = 0, _ty = 0;
  final Set<int> _held = {};
  _Last? _lastTap;
  _Touch? _s;

  Rect get _vp => _viewport?.call() ?? base();

  TouchMode get mode => _mode;
  bool _dragMode = false;
  bool get dragMode => _dragMode;

  /// Drag mode: a touch presses the left button at once and the finger drags what is under the pointer (a file, a window), without
  /// having to time a double tap. A tap without moving is still a click. Turning it off lets go of anything held.
  void setDragMode(bool on) {
    if (_dragMode == on) return;
    _dragMode = on;
    final held = _held.isNotEmpty;
    _pointers.clear();
    _s = null;
    _lastTap = null;
    _liftAll();
    if (held) emit(const Release()); // only when something was held: a toggle from the menu does not send a needless «let go of everything»
  }

  void setMode(TouchMode m) {
    _mode = m;
    cancel();
  }

  ({double x, double y}) get cursor => (x: _cx, y: _cy);
  void setCursor(double x, double y) {
    _cx = _clamp(x, 0, 1);
    _cy = _clamp(y, 0, 1);
  }

  ({double scale, double tx, double ty}) get view =>
      (scale: _scale, tx: _tx, ty: _ty);
  List<int> get heldButtons => _held.toList();
  bool get active => _pointers.isNotEmpty;

  /// where the picture is drawn now (zoom and pan applied)
  Rect drawn() {
    final b = base();
    return Rect.fromLTWH(
      b.left + _tx,
      b.top + _ty,
      b.width * _scale,
      b.height * _scale,
    );
  }

  ({double x, double y}) norm(double px, double py) {
    final r = drawn();
    return (
      x: _clamp((px - r.left) / r.width, 0, 1),
      y: _clamp((py - r.top) / r.height, 0, 1),
    );
  }

  void _press(int b) {
    _held.add(b);
    emit(Down(b));
  }

  void _lift(int b) {
    if (_held.remove(b)) emit(Up(b));
  }

  void _liftAll() {
    for (final b in _held.toList()) {
      _lift(b);
    }
  }

  void _moveTo(double x, double y) {
    _cx = _clamp(x, 0, 1);
    _cy = _clamp(y, 0, 1);
    emit(Move(_cx, _cy));
  }

  void _clickAt(int b, ({double x, double y})? p) {
    if (_mode == TouchMode.direct && p != null) {
      final n = norm(p.x, p.y);
      _moveTo(n.x, n.y);
    } else {
      _moveTo(_cx, _cy);
    }
    _press(b);
    _lift(b);
  }

  // ---- local view (zoom / pan), clamped so the picture can never be dragged out of reach ----
  void setView(double scale, double tx, double ty) {
    final b = base(), v = _vp;
    scale = _clamp(scale, config.minScale, config.maxScale);
    final w = b.width * scale, h = b.height * scale;
    var left = b.left + tx, top = b.top + ty;
    left = w <= v.width
        ? v.left + (v.width - w) / 2
        : _clamp(left, v.left + v.width - w, v.left);
    top = h <= v.height
        ? v.top + (v.height - h) / 2
        : _clamp(top, v.top + v.height - h, v.top);
    tx = left - b.left;
    ty = top - b.top;
    if (scale == _scale && tx == _tx && ty == _ty) return;
    _scale = scale;
    _tx = tx;
    _ty = ty;
    emit(ViewEv(scale, tx, ty));
  }

  void resetView() => setView(1, 0, 0);

  ({double cx, double cy, double d}) _pair() {
    final it = _pointers.values.toList();
    final a = it[0], c = it[1];
    return (
      cx: (a.x + c.x) / 2,
      cy: (a.y + c.y) / 2,
      d: math.sqrt(math.pow(a.x - c.x, 2) + math.pow(a.y - c.y, 2)),
    );
  }

  void pointerDown(int id, double x, double y, double t) {
    if (_pointers.containsKey(id)) return;
    if (_pointers.isEmpty) _s = _Touch(t);
    _s ??= _Touch(t);
    final s = _s!;
    _pointers[id] = _Ptr(x, y, t);
    s.max = math.max(s.max, _pointers.length);
    if (_pointers.length == 1) {
      s.lx = x;
      s.ly = y;
      final lt = _lastTap;
      if (lt != null &&
          t - lt.t <= config.doubleMs &&
          math.sqrt(math.pow(x - lt.x, 2) + math.pow(y - lt.y, 2)) <=
              config.doubleDist) {
        s.armed = true; // double tap + hold: the second touch presses the button right away
        if (_mode == TouchMode.direct) {
          final n = norm(x, y);
          _moveTo(n.x, n.y);
        } else {
          _moveTo(_cx, _cy);
        }
        _press(0);
      } else if (_mode == TouchMode.direct) {
        final n = norm(x, y);
        _moveTo(n.x, n.y); // hover under the finger
      }
    } else {
      // a second finger always ends the one-finger gesture: let go of whatever it held
      _liftAll();
      s.multi = true;
      s.armed = false;
      s.dragging = false;
      s.ref = null;
      s.mode2 = null;
    }
  }

  void pointerMove(int id, double x, double y, double t) {
    final p = _pointers[id];
    final s = _s;
    if (p == null || s == null) return;
    p.x = x;
    p.y = y;
    if (_pointers.length == 1 && !s.multi) {
      final total = math.sqrt(math.pow(x - p.x0, 2) + math.pow(y - p.y0, 2));
      if (!s.moved) {
        if (total < config.slop) return;
        s.moved = true;
        s.lx = p.x0;
        s.ly = p.y0;
        if (_mode == TouchMode.direct && !s.armed) {
          final n = norm(p.x0, p.y0);
          _moveTo(n.x, n.y);
          _press(0);
          s.dragging = true;
        } else if (_dragMode && !s.armed) {
          // drag mode (trackpad): the button goes down when the finger STARTS to move, not when it lands: a second finger that comes
          // down for a scroll / pinch / right-click never leaves a stray left click on the host
          _press(0);
          s.dragging = true;
        }
      }
      if (_mode == TouchMode.direct) {
        final n = norm(x, y);
        _moveTo(n.x, n.y);
      } else {
        final r = drawn();
        final dx = x - s.lx, dy = y - s.ly;
        final k = config.gain(math.sqrt(dx * dx + dy * dy));
        _moveTo(_cx + dx * k / r.width, _cy + dy * k / r.height);
      }
      s.lx = x;
      s.ly = y;
      return;
    }
    if (_pointers.length != 2) {
      s.ref = null;
      return;
    }
    final cur = _pair();
    if (s.ref == null) {
      s.ref = _Ref(cur.cx, cur.cy, cur.d);
      return;
    }
    final r = s.ref!;
    if (s.mode2 == null) {
      final dMove = (cur.d - r.sd).abs(),
          cMove = math.sqrt(
            math.pow(cur.cx - r.sx, 2) + math.pow(cur.cy - r.sy, 2),
          );
      if (dMove >= config.pinchSlop && dMove >= cMove) {
        s.mode2 = 'pinch';
      } else if (cMove >= config.scrollSlop) {
        s.mode2 = 'scroll';
      } else {
        return;
      }
      s.moved = true;
      r.cx = cur.cx; // start from here: no jump when the mode locks
      r.cy = cur.cy;
      r.d = cur.d;
      return;
    }
    if (s.mode2 == 'pinch') {
      final rect = drawn();
      final u = (r.cx - rect.left) / rect.width,
          w =
              (r.cy - rect.top) /
              rect.height; // the picture point under the old centre
      final ns = _clamp(
        _scale * (r.d > 0 ? cur.d / r.d : 1),
        config.minScale,
        config.maxScale,
      );
      final b = base();
      final left = cur.cx - u * b.width * ns, top = cur.cy - w * b.height * ns;
      setView(ns, left - b.left, top - b.top);
    } else {
      if (_scale > 1.001) {
        setView(
          _scale,
          _tx + (cur.cx - r.cx),
          _ty + (cur.cy - r.cy),
        ); // the picture follows the fingers, clamped to the screen
      } else {
        final sign = config.invertScroll ? -1 : 1;
        final dy =
            (_clamp(
                      ((cur.cy - r.cy) * config.wheelK).roundToDouble(),
                      -config.wheelMax,
                      config.wheelMax,
                    ) *
                    sign)
                .round(); // finger down -> scroll up
        final dx =
            (_clamp(
                      (-(cur.cx - r.cx) * config.wheelK).roundToDouble(),
                      -config.wheelMax,
                      config.wheelMax,
                    ) *
                    sign)
                .round(); // finger right -> scroll left
        if (dx != 0 || dy != 0) emit(Wheel(dx, dy));
      }
    }
    r.cx = cur.cx;
    r.cy = cur.cy;
    r.d = cur.d;
  }

  void pointerUp(int id, double? x, double? y, double t) {
    final p = _pointers[id];
    final s = _s;
    if (p == null || s == null) return;
    if (x != null && y != null) {
      p.x = x;
      p.y = y;
    }
    _pointers.remove(id);
    if (_pointers.isNotEmpty) {
      s.ref = null;
      return;
    }
    _s = null;
    if (s.multi) {
      // two fingers touched down and up quickly without moving = right click
      if (s.max == 2 && !s.moved && t - s.t0 <= config.tapMs + 90) {
        _clickAt(2, (x: (p.x0 + p.x) / 2, y: (p.y0 + p.y) / 2));
      }
      _lastTap = null;
      return;
    }
    if (s.armed || s.dragging) {
      if (_mode == TouchMode.direct && s.moved) {
        final n = norm(p.x, p.y);
        _moveTo(n.x, n.y);
      }
      _liftAll();
      _lastTap = s.armed && !s.moved ? _Last(t, p.x, p.y) : null;
      return;
    }
    if (s.long) {
      _lastTap = null;
      return;
    }
    if (!s.moved && t - s.t0 <= config.tapMs) {
      _clickAt(0, (x: p.x, y: p.y));
      _lastTap = _Last(t, p.x, p.y);
    } else {
      _lastTap = null;
    }
  }

  /// call once, `longMs` after the first touch (or periodically), so a long press fires while the finger is still down
  void tick(double t) {
    final s = _s;
    if (s == null ||
        s.long ||
        s.moved ||
        s.multi ||
        s.armed ||
        _pointers.length != 1)
      { return; }
    final p = _pointers.values.first;
    if (t - p.t0 < config.longMs) return;
    s.long = true;
    _clickAt(2, (x: p.x, y: p.y));
  }

  /// pointer cancelled / app in background: never leave a button pressed on the host
  void cancel() {
    _pointers.clear();
    _s = null;
    _lastTap = null;
    _liftAll();
    emit(const Release());
  }
}
