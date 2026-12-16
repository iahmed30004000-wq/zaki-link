// The relay protocol, as the phone page speaks it (server/mobile/proto.js): pure functions, no I/O.
// Same wire format, same normalisation, same limits: the relay and the desktop app are NOT changed for this app.
import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

const int maxSide = 8192; // a picture bigger than this on either side is dropped
const int maxPixels = 16000000; // ...and so is one with more than 16 Mpx
const int maxScreens = 16;
const int keyCodeMax = 24; // the host ignores longer key-code strings

/// Same normalisation as the desktop app: white space stripped, upper case.
String normPw(String s) => s.replaceAll(RegExp(r'\s+'), '').toUpperCase();

/// HMAC-SHA256(key = password, message = nonce) as lower-case hex: the answer to the host's challenge.
String hmacHex(String password, String nonce) => Hmac(sha256, utf8.encode(password)).convert(utf8.encode(nonce)).toString();

/// 123456789 -> "123 456 789"
String fmtId(Object n) => '$n'.replaceAllMapped(RegExp(r'(\d{3})(?=\d)'), (m) => '${m[1]} ');

// ---- US-layout character -> key code (+shift). The host injects scan codes, so this is independent of its layout.
class KeyChord {
  const KeyChord(this.code, this.shift);
  final String code;
  final bool shift;
}

final Map<String, KeyChord> charCodes = () {
  final m = <String, KeyChord>{};
  for (var i = 0; i < 26; i++) {
    final lo = String.fromCharCode(97 + i), up = String.fromCharCode(65 + i);
    m[lo] = KeyChord('Key$up', false);
    m[up] = KeyChord('Key$up', true);
  }
  const digits = ')!@#\$%^&*(';
  for (var d = 0; d <= 9; d++) {
    m['$d'] = KeyChord('Digit$d', false);
    m[digits[d]] = KeyChord('Digit$d', true);
  }
  const pairs = [
    ['-', '_', 'Minus'], ['=', '+', 'Equal'], ['[', '{', 'BracketLeft'], [']', '}', 'BracketRight'],
    ['\\', '|', 'Backslash'], [';', ':', 'Semicolon'], ["'", '"', 'Quote'], [',', '<', 'Comma'],
    ['.', '>', 'Period'], ['/', '?', 'Slash'], ['`', '~', 'Backquote'],
  ];
  for (final p in pairs) {
    m[p[0]] = KeyChord(p[2], false);
    m[p[1]] = KeyChord(p[2], true);
  }
  m[' '] = const KeyChord('Space', false);
  m['\n'] = const KeyChord('Enter', false);
  m['\t'] = const KeyChord('Tab', false);
  return m;
}();

bool isAscii(String text) => text.runes.every((r) => charCodes.containsKey(String.fromCharCode(r)));

/// Typed text as ordered key events ({k:'kd'|'ku', code}); capitals and shifted symbols are wrapped in ShiftLeft.
/// Returns null when some character has no key (Arabic ...): the caller then goes through the host clipboard.
List<Map<String, Object?>>? textToKeys(String text) {
  final out = <Map<String, Object?>>[];
  for (final r in text.runes) {
    final c = charCodes[String.fromCharCode(r)];
    if (c == null) return null;
    if (c.shift) out.add({'k': 'kd', 'code': 'ShiftLeft'});
    out.add({'k': 'kd', 'code': c.code});
    out.add({'k': 'ku', 'code': c.code});
    if (c.shift) out.add({'k': 'ku', 'code': 'ShiftLeft'});
  }
  return out;
}

class PicSize {
  const PicSize(this.w, this.h);
  final int w, h;
  @override
  bool operator ==(Object other) => other is PicSize && other.w == w && other.h == h;
  @override
  int get hashCode => Object.hash(w, h);
  @override
  String toString() => '${w}x$h';
}

/// Size of a JPEG from its SOF marker (a picture frame is [u32 peer][u8 kind] and then the JPEG, so offset = 5).
PicSize? jpegSize(Uint8List u8, [int offset = 0]) {
  final n = u8.length;
  var i = offset;
  if (n - i < 4 || u8[i] != 0xff || u8[i + 1] != 0xd8) return null;
  i += 2;
  while (i + 4 <= n) {
    if (u8[i] != 0xff) {
      i++;
      continue;
    }
    var marker = u8[i + 1];
    while (marker == 0xff && i + 2 < n) {
      i++;
      marker = u8[i + 1];
    }
    if (marker == 0xd8 || marker == 0x01 || (marker >= 0xd0 && marker <= 0xd7) || marker == 0x00) {
      i += 2;
      continue;
    }
    if (marker == 0xd9) return null;
    final len = (u8[i + 2] << 8) | u8[i + 3];
    final sof = marker >= 0xc0 && marker <= 0xcf && marker != 0xc4 && marker != 0xc8 && marker != 0xcc;
    if (sof) {
      if (i + 9 > n) return null;
      return PicSize((u8[i + 7] << 8) | u8[i + 8], (u8[i + 5] << 8) | u8[i + 6]);
    }
    if (len < 2) return null;
    i += 2 + len;
  }
  return null;
}

bool frameSizeOk(PicSize? s) => s != null && s.w > 0 && s.h > 0 && s.w <= maxSide && s.h <= maxSide && s.w * s.h <= maxPixels;

/// Reject reasons / relay codes -> strings.dart keys.
const Map<String, String> rejectKeys = {
  'bad_password': 'err_bad_password',
  'busy': 'err_busy',
  'locked': 'err_locked',
  'denied': 'err_denied',
  'host_off': 'err_host_off',
  'no_answer': 'err_no_answer',
  'updating': 'err_updating',
  'timeout': 'err_timeout',
  'offline': 'err_offline',
  'rate_limited': 'err_rate',
};
String rejectKey(String? reason) => rejectKeys[reason] ?? 'err_rejected';

/// A host that refuses with `updating` is installing an update and is back in a minute or two.
bool shouldRetryUpdate(String? reason, int tried, int maxTries) => reason == 'updating' && tried < maxTries;

class ScreenInfo {
  const ScreenInfo({required this.index, required this.width, required this.height, required this.primary});
  final int index, width, height;
  final bool primary;
  Map<String, Object?> toJson() => {'index': index, 'width': width, 'height': height, 'primary': primary};
}

class AcceptInfo {
  const AcceptInfo({required this.control, required this.files, required this.screens, required this.monitor, required this.name, this.rc = false});
  final bool control, files;
  /// `caps.rc` of the host's `accept`: it knows restart / restart-the-app / hide-the-screen. False = it did not say (an old version,
  /// or one from before the field): the phone then waits for an answer and tells the person when none comes.
  final bool rc;
  final List<ScreenInfo> screens;
  final int monitor;
  final String name;
}

/// Validates what the host says in `accept` (nothing from the other side is trusted as typed).
AcceptInfo parseAccept(Map<String, dynamic> m) {
  final raw = m['screens'];
  final screens = <ScreenInfo>[];
  if (raw is List) {
    for (var i = 0; i < raw.length && i < maxScreens; i++) {
      final s = raw[i];
      final mm = s is Map ? s : const {};
      int toInt(Object? v) => v is num ? v.toInt() : (int.tryParse('$v') ?? 0);
      screens.add(ScreenInfo(
        index: mm['index'] is int ? mm['index'] as int : i,
        width: toInt(mm['width']),
        height: toInt(mm['height']),
        primary: mm['primary'] == true,
      ));
    }
  }
  final primary = screens.where((s) => s.primary).firstOrNull ?? screens.firstOrNull;
  final perms = m['perms'] is Map ? m['perms'] as Map : const {};
  var name = m['name'] == null ? '' : '${m['name']}';
  if (name.length > 60) name = name.substring(0, 60);
  return AcceptInfo(control: perms['control'] == true, files: perms['files'] == true, screens: screens, monitor: primary?.index ?? 0, name: name, rc: m['caps'] is Map && (m['caps'] as Map)['rc'] == true);
}

/// A relay id is 9 digits, 100000000..999999999.
bool validRelayId(Object? n) => n is int && n >= 100000000 && n <= 999999999;
