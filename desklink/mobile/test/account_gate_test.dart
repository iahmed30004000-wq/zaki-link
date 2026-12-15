// The phone reads user names exactly as the PC does (app/ui/account-gate.js): same shared vectors.
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/account_gate.dart';

void main() {
  final v = jsonDecode(File('test/fixtures/account_vectors.json').readAsStringSync()) as Map<String, dynamic>;

  test('normalizeAlias agrees with the shared vectors', () {
    for (final c in v['normalize'] as List) {
      expect(normalizeAlias(c[0] as String), c[1], reason: 'normalize ${c[0]}');
    }
  });

  test('parseTarget agrees with the shared vectors', () {
    for (final c in v['parse'] as List) {
      final got = parseTarget(c[0] as String);
      final want = c[1] as Map<String, dynamic>?;
      if (want == null) {
        expect(got, isNull, reason: 'parse ${jsonEncode(c[0])}');
        continue;
      }
      expect(got, isNotNull, reason: 'parse ${jsonEncode(c[0])}');
      expect(got!.kind, want['kind'], reason: 'kind of ${jsonEncode(c[0])}');
      switch (want['kind']) {
        case 'id':
          expect(got.id, want['id']);
        case 'alias':
          expect(got.alias, want['alias']);
        default:
          expect(got.password, want['password']);
          if (want['byId'] == true) {
            expect(got.id, want['target']);
          } else {
            expect(got.alias, want['target']);
          }
      }
    }
  });

  test('the copy text is the shared one and reads back', () {
    final c = v['copy'] as Map<String, dynamic>;
    expect(copyText(c['alias'] as String, c['password'] as String), c['text']);
    final back = parseCredentials(c['text'] as String);
    expect(back?.alias, c['alias']);
    expect(back?.password, c['password']);
  });
}
