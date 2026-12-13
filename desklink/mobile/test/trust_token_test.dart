// The long-lived key a PC hands out when its owner turned on «ثق بهالجهاز» (core/trust_token.dart). It never expires by itself, is
// kept in the secure store per PC, and answers the PC's challenge as HMAC(key = 'TT:<token>') like app/ui/trust-gate.js checks it.
import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/protocol.dart';
import 'package:zaki_link_mobile/core/trust_token.dart';

void main() {
  final tok = 'a' * 64;

  test('only 64 lowercase hex characters are a key', () {
    expect(TrustToken.validToken(tok), isTrue);
    for (final bad in ['', 'a' * 63, 'a' * 65, 'A' * 64, 'g' * 64, null, 42]) {
      expect(TrustToken.validToken(bad), isFalse, reason: '$bad');
    }
  });

  test('it survives the secure store (JSON), and garbage does not parse', () {
    final r = TrustToken(host: 555000111, token: tok, name: 'مكتب');
    final back = TrustToken.parse(r.toJson())!;
    expect((back.host, back.token, back.name), (555000111, tok, 'مكتب'));
    for (final bad in [null, '', 'x', '[]', '{"host":"1","token":"$tok"}', '{"host":1,"token":"zz"}', '{"host":1}']) {
      expect(TrustToken.parse(bad), isNull, reason: '$bad');
    }
  });

  test('the challenge is answered with HMAC(key = "TT:<token>") like the PC checks it (never the bare key, never "RT:")', () {
    const vector = '03a55c5b9d07a803a5f107846dfefb850aff1a3ffe88dc840c8971f1a313f0a5'; // node: createHmac('sha256', 'TT:' + 'a'.repeat(64)).update('nonce-1')
    final r = TrustToken(host: 1, token: tok);
    expect(r.macKey, 'TT:$tok');
    expect(hmacHex(r.macKey, 'nonce-1'), vector);
    expect(hmacHex(tok, 'nonce-1'), isNot(vector));
    expect(hmacHex('RT:$tok', 'nonce-1'), isNot(vector));
  });
}
