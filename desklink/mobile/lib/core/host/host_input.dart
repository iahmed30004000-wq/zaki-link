// What the viewer's mouse and keyboard messages ({t:'input', k:'mm'|'md'|'mu'|'wh'|'kd'|'ku'}) mean on a phone. Pure: no Android here.
// The viewer speaks in a pointer (move / press / release / wheel / keys). The phone has fingers and a few system buttons, so:
//   press + release without moving      -> a tap (a long press when held for a while)
//   press + moves + release             -> one swipe along the path (played when the button is released)
//   wheel                               -> a swipe in the scrolling direction
//   Escape -> Back, Home / the Windows key -> Home; arrows and Page keys scroll; the other keys (F1..F12, Insert, ...) do nothing
//   letters, digits, symbols, Space     -> typed text; Backspace / Delete / Enter; Ctrl+V pastes what the viewer sent with `clip`
// The result is a list of small maps for the native side (AccessibilityService): {op:'tap',x,y} {op:'long',x,y} {op:'swipe',pts,ms}
// {op:'global',a} {op:'text',s} {op:'key',k} {op:'paste'}; x / y are fractions 0..1 of the screen.
import 'dart:math';

import '../protocol.dart';

typedef HostCmd = Map<String, Object?>;

const int tapMaxMs = 350; // a press shorter than this (and nearly still) is a tap
const int longPressMs = 500; // a press held at least this long (and nearly still) is a long press
const double slop = 0.015; // movement (fraction of the screen) that still counts as "not moved"
const int maxSwipePoints = 40;
const int maxSwipeMs = 4000;
const int minSwipeMs = 120;

/// DOM key code (+ shift) -> the character it types on a US layout (the inverse of protocol.dart's charCodes).
final Map<String, String> _plain = {};
final Map<String, String> _shifted = {};
void _buildReverse() {
  if (_plain.isNotEmpty) return;
  charCodes.forEach((ch, k) {
    if (ch == '\n' || ch == '\t') return;
    (k.shift ? _shifted : _plain).putIfAbsent(k.code, () => ch);
  });
}

class HostInput {
  HostInput({int Function()? now}) : _now = now ?? (() => DateTime.now().millisecondsSinceEpoch) {
    _buildReverse();
  }

  final int Function() _now;
  double x = 0.5, y = 0.5; // the pointer
  bool _down = false;
  int _downAt = 0;
  double _downX = 0, _downY = 0;
  final List<List<double>> _path = [];
  bool _shift = false, _ctrl = false;
  final StringBuffer _typed = StringBuffer();
  String? _clip; // the text the viewer put on the phone clipboard with `clip`

  /// the viewer sent text for the clipboard (then pressed Ctrl+V)
  void setClip(String text) => _clip = text;
  String? get clip => _clip;

  /// Everything held is let go (the viewer left, or sent `ctrl release`): nothing is left half-pressed.
  void release() {
    _down = false;
    _path.clear();
    _shift = false;
    _ctrl = false;
    _typed.clear();
  }

  double _c(Object? v) => v is num ? v.toDouble().clamp(0.0, 1.0).toDouble() : 0.0;

  /// One `input` message (the map the relay forwarded) -> what to do now.
  List<HostCmd> handle(Map<String, dynamic> m) {
    final out = <HostCmd>[];
    switch (m['k']) {
      case 'mm':
        x = _c(m['x']);
        y = _c(m['y']);
        if (_down && _path.length < 400) _path.add([x, y]);
      case 'md':
        if (m['b'] == 0 || m['b'] == null) {
          _down = true;
          _downAt = _now();
          _downX = x;
          _downY = y;
          _path
            ..clear()
            ..add([x, y]);
        }
      case 'mu':
        final b = m['b'];
        if (b == 2) {
          // a right click has no phone meaning: the nearest thing is a long press
          out.add({'op': 'long', 'x': x, 'y': y});
        } else if (_down) {
          _down = false;
          final held = _now() - _downAt;
          final moved = max((x - _downX).abs(), (y - _downY).abs());
          if (moved <= slop) {
            out.add(held >= longPressMs ? {'op': 'long', 'x': _downX, 'y': _downY} : {'op': 'tap', 'x': _downX, 'y': _downY});
          } else {
            _path.add([x, y]);
            out.add({'op': 'swipe', 'pts': _thin(_path), 'ms': held.clamp(minSwipeMs, maxSwipeMs)});
          }
          _path.clear();
        }
      case 'wh':
        final dy = (m['dy'] is num ? (m['dy'] as num).toDouble() : 0.0).clamp(-2400.0, 2400.0);
        final dx = (m['dx'] is num ? (m['dx'] as num).toDouble() : 0.0).clamp(-2400.0, 2400.0);
        out.addAll(_scroll(dx, dy));
      case 'kd':
        _key(m['code'], true, out);
      case 'ku':
        _key(m['code'], false, out);
      default:
        break; // `lang` and anything else: nothing on a phone
    }
    return out;
  }

  /// 120 wheel units are one notch; a notch scrolls about a sixth of the screen. Dragging DOWN (a positive dy = scroll up) moves the finger down.
  List<HostCmd> _scroll(double dx, double dy) {
    if (dx == 0 && dy == 0) return const [];
    final ey = (dy / 120 * 0.16).clamp(-0.7, 0.7);
    final ex = (-dx / 120 * 0.16).clamp(-0.7, 0.7); // a finger moving right shows what is on the left: dx > 0 (scroll right) moves the finger left
    final x0 = x.clamp(0.1, 0.9), y0 = y.clamp(0.15, 0.85);
    final x1 = (x0 + ex).clamp(0.02, 0.98), y1 = (y0 + ey).clamp(0.02, 0.98);
    return [
      {
        'op': 'swipe',
        'pts': [
          [x0, y0],
          [x1, y1],
        ],
        'ms': 220,
      },
    ];
  }

  List<List<double>> _thin(List<List<double>> p) {
    if (p.length <= maxSwipePoints) return [for (final q in p) List<double>.of(q)];
    final out = <List<double>>[];
    for (var i = 0; i < maxSwipePoints; i++) {
      out.add(List<double>.of(p[(i * (p.length - 1) / (maxSwipePoints - 1)).round()]));
    }
    return out;
  }

  void _flushText(List<HostCmd> out) {
    if (_typed.isEmpty) return;
    out.add({'op': 'text', 's': _typed.toString()});
    _typed.clear();
  }

  void _key(Object? codeObj, bool down, List<HostCmd> out) {
    final code = codeObj is String ? codeObj : '';
    if (code.isEmpty || code.length > keyCodeMax) return;
    switch (code) {
      case 'ShiftLeft':
      case 'ShiftRight':
        _shift = down;
        return;
      case 'ControlLeft':
      case 'ControlRight':
        _ctrl = down;
        return;
      case 'AltLeft':
      case 'AltRight':
        return;
    }
    if (!down) return; // everything below acts when pressed
    if (_ctrl) {
      if (code == 'KeyV') {
        _flushText(out);
        out.add({'op': 'paste'});
      } else if (code == 'KeyA') {
        out.add({'op': 'key', 'k': 'select_all'});
      } else if (code == 'KeyC') {
        out.add({'op': 'key', 'k': 'copy'});
      } else if (code == 'KeyX') {
        out.add({'op': 'key', 'k': 'cut'});
      }
      return;
    }
    switch (code) {
      case 'Escape':
        _flushText(out);
        out.add({'op': 'global', 'a': 'back'});
        return;
      case 'Home':
      case 'MetaLeft':
      case 'MetaRight':
        _flushText(out);
        out.add({'op': 'global', 'a': 'home'});
        return;
      case 'Backspace':
        _flushText(out);
        out.add({'op': 'key', 'k': 'backspace'});
        return;
      case 'Delete':
        _flushText(out);
        out.add({'op': 'key', 'k': 'delete'});
        return;
      case 'Enter':
        _flushText(out);
        out.add({'op': 'key', 'k': 'enter'});
        return;
      case 'Tab':
        _flushText(out);
        out.add({'op': 'key', 'k': 'next'});
        return;
      case 'ArrowUp':
        _flushText(out);
        out.addAll(_scroll(0, 120));
        return;
      case 'ArrowDown':
        _flushText(out);
        out.addAll(_scroll(0, -120));
        return;
      case 'PageUp':
        _flushText(out);
        out.addAll(_scroll(0, 480));
        return;
      case 'PageDown':
        _flushText(out);
        out.addAll(_scroll(0, -480));
        return;
      case 'ArrowLeft':
      case 'ArrowRight':
        _flushText(out);
        out.add({'op': 'key', 'k': code == 'ArrowLeft' ? 'left' : 'right'});
        return;
    }
    final ch = _shift ? _shifted[code] : _plain[code];
    if (ch != null) {
      _typed.write(ch);
      _flushText(out); // typed one by one: the viewer sends each key as it is pressed
    }
  }
}
