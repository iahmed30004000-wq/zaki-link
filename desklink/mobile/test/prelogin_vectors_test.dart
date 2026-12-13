// 8-3a: the phone and the pre-login host core (Rust, app/prelogin/tests/core.rs) must compute the same MAC. Same two vectors on both sides
// (made with node's crypto); the host page (app.js hmacHex) is checked by the same node vectors in server/test/prelogin.js.
import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

void main() {
  test('the phone MAC equals the pre-login host core MAC', () {
    expect(hmacHex('ABCD2345', '00112233445566778899aabbccddeeff'), '9d84d1c041b0a4ddc50a5011f42c7faf19c03dc6023823bc5a8dd17f18a514dc');
    expect(hmacHex('RTYUP9XK', '0102030405060708090a0b0c0d0e0f10'), 'c63e560835400a9ce553fb0218a99210740763db13996bccd9f92cc61ab355c7');
  });
}
