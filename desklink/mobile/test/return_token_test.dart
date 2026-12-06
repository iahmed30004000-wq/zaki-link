// The one-time return token (core/return_token.dart): what is accepted, when it expires, and that the phone answers the PC's
// challenge exactly the way app/ui/return-gate.js expects (the same fixed vector is checked by server/test/returngate.js).
import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/return_token.dart';

void main() {
  final tok = 'a' * 64;
  final now = DateTime.utc(2030, 1, 1, 12);

  test('only 64 lowercase hex characters are a token', () {
    expect(ReturnToken.validToken(tok), isTrue);
    for (final bad in ['', 'a' * 63, 'a' * 65, 'A' * 64, 'g' * 64, null, 42]) {
      expect(ReturnToken.validToken(bad), isFalse, reason: '$bad');
    }
  });

  test('the window is clamped to 1..120 minutes and defaults to 15', () {
    expect(ReturnToken.clampMinutes(0), 1);
    expect(ReturnToken.clampMinutes(99999), 120);
    expect(ReturnToken.clampMinutes('x'), 15);
    expect(ReturnToken.clampMinutes(30), 30);
  });

  test('it expires, and a malformed one is never valid', () {
    final r = ReturnToken(host: 555000111, token: tok, until: now.add(const Duration(minutes: 5)));
    expect(r.validAt(now), isTrue);
    expect(r.validAt(now.add(const Duration(minutes: 5))), isFalse);
    expect(ReturnToken(host: 1, token: 'short', until: now.add(const Duration(days: 1))).validAt(now), isFalse);
  });

  test('it survives the secure store (JSON), and garbage does not parse', () {
    final r = ReturnToken(host: 555000111, token: tok, until: now, name: 'مكتب', restarting: true);
    final back = ReturnToken.parse(r.toJson())!;
    expect((back.host, back.token, back.until.millisecondsSinceEpoch, back.name, back.restarting), (555000111, tok, now.millisecondsSinceEpoch, 'مكتب', true));
    for (final bad in [null, '', 'x', '[]', '{"host":"1","token":"$tok","until":1}', '{"host":1,"token":"zz","until":1}', '{"host":1,"token":"$tok"}']) {
      expect(ReturnToken.parse(bad), isNull, reason: '$bad');
    }
  });

  test('the challenge is answered with HMAC(key = "RT:<token>") like the PC checks it (never with the bare token)', () {
    const vector = 'f85c8132f847eab0d811611a6a54a08d8583285e629d4acc9efe8329e08e5422'; // node: createHmac('sha256', 'RT:' + 'a'.repeat(64)).update('nonce-1')
    final r = ReturnToken(host: 1, token: tok, until: now);
    expect(r.macKey, 'RT:$tok');
    expect(hmacHex(r.macKey, 'nonce-1'), vector);
    expect(hmacHex(tok, 'nonce-1'), isNot(vector));
  });
}
