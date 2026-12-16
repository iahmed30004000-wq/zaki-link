// The wire-level helpers against what the desktop app and the phone page do (the expected values below were produced
// with node:crypto / the page's own proto.js).
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

void main() {
  test('HMAC-SHA256 hex equals node:crypto for the same password and nonce (and the desktop normalisation)', () {
    // node -e "crypto.createHmac('sha256','ABCD1234').update('nonce-xyz').digest('hex')"
    expect(hmacHex('ABCD1234', 'nonce-xyz'), '029febeb872eb718b024eb2e29541de670d11405024c58dbfe82528471baa497');
    expect(hmacHex('ÄBC', 'ñ'), 'e2021b11e570c93776392512c46def7462a9487272e863991a5177a048529f9e', reason: 'UTF-8, not Latin-1');
    expect(normPw(' ab cd\t12\n34 '), 'ABCD1234');
  });

  test('every printable US-keyboard ASCII character has a key; capitals and symbols are shifted', () {
    for (var c = 32; c < 127; c++) {
      expect(charCodes.containsKey(String.fromCharCode(c)), isTrue, reason: 'missing ${String.fromCharCode(c)}');
    }
    expect(textToKeys('a'), [{'k': 'kd', 'code': 'KeyA'}, {'k': 'ku', 'code': 'KeyA'}]);
    expect(textToKeys('A'), [
      {'k': 'kd', 'code': 'ShiftLeft'}, {'k': 'kd', 'code': 'KeyA'}, {'k': 'ku', 'code': 'KeyA'}, {'k': 'ku', 'code': 'ShiftLeft'},
    ]);
    expect(textToKeys('!')!.map((e) => e['code']).toList(), ['ShiftLeft', 'Digit1', 'Digit1', 'ShiftLeft']);
    expect(textToKeys('\n'), [{'k': 'kd', 'code': 'Enter'}, {'k': 'ku', 'code': 'Enter'}]);
    expect(textToKeys('a b')!.length, 6);
    expect(textToKeys('مرحبا'), isNull, reason: 'Arabic has no key: the caller uses the clipboard');
    expect(textToKeys('abم'), isNull, reason: 'one unmappable character makes the whole text go through the clipboard');
    expect(isAscii('Hello, World! 123'), isTrue);
    expect(isAscii('héllo'), isFalse);
  });

  Uint8List jpegHeader(int w, int h) =>
      Uint8List.fromList([0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 17, 8, h >> 8, h & 255, w >> 8, w & 255, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);

  test('JPEG size from the SOF marker, at an offset (frames have a 5-byte header)', () {
    expect(jpegSize(jpegHeader(640, 480)), const PicSize(640, 480));
    final framed = Uint8List.fromList([0, 0, 0, 7, 1, ...jpegHeader(1280, 720)]);
    expect(jpegSize(framed, 5), const PicSize(1280, 720));
    expect(jpegSize(Uint8List.fromList([1, 2, 3, 4, 5])), isNull);
    expect(jpegSize(Uint8List.fromList([0xff, 0xd8])), isNull);
    expect(jpegSize(Uint8List.fromList([0xff, 0xd8, 0xff, 0xd9, 0, 0, 0, 0])), isNull);
  });

  test('picture size limits: 8192 per side and 16 Mpx', () {
    expect(frameSizeOk(const PicSize(1920, 1080)), isTrue);
    expect(frameSizeOk(const PicSize(8192, 1)), isTrue);
    expect(frameSizeOk(const PicSize(8193, 1)), isFalse);
    expect(frameSizeOk(const PicSize(4001, 4000)), isFalse, reason: 'over 16 Mpx');
    expect(frameSizeOk(const PicSize(0, 100)), isFalse);
    expect(frameSizeOk(null), isFalse);
  });

  test('reject reasons map to Arabic message keys; unknown reasons get the generic one', () {
    expect(rejectKey('bad_password'), 'err_bad_password');
    expect(rejectKey('updating'), 'err_updating');
    expect(rejectKey('host_off'), 'err_host_off');
    expect(rejectKey('no_answer'), 'err_no_answer');
    expect(rejectKey('locked'), 'err_locked');
    expect(rejectKey('whatever'), 'err_rejected');
    expect(rejectKey(null), 'err_rejected');
    expect(shouldRetryUpdate('updating', 3, 12), isTrue);
    expect(shouldRetryUpdate('updating', 12, 12), isFalse);
    expect(shouldRetryUpdate('busy', 0, 12), isFalse);
  });

  test('accept is validated, never trusted as typed', () {
    final a = parseAccept({
      'perms': {'control': true, 'files': 'yes'},
      'screens': [
        {'index': 0, 'width': 1920, 'height': 1080},
        {'index': 1, 'width': '1280', 'height': 1024, 'primary': true},
        'junk',
      ],
      'name': 'x' * 100,
    });
    expect(a.control, isTrue);
    expect(a.files, isFalse, reason: 'only a real `true` counts');
    expect(a.screens.length, 3);
    expect(a.monitor, 1, reason: 'the primary screen');
    expect(a.screens[1].width, 1280);
    expect(a.name.length, 60);
    final b = parseAccept({});
    expect([b.control, b.files, b.monitor, b.screens.length], [false, false, 0, 0]);
    expect(parseAccept({'screens': List.generate(40, (i) => {'index': i})}).screens.length, maxScreens);
  });

  test('relay ids and their display', () {
    expect(validRelayId(123456789), isTrue);
    expect(validRelayId(99999999), isFalse);
    expect(validRelayId('123456789'), isFalse);
    expect(fmtId(123456789), '123 456 789');
  });
}
