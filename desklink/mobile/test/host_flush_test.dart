// The pointers of the people on the phone: the LAST move of a quick burst used to wait for the one-second tick before the others saw it.
// The controller now looks several times a second (HostCore.flush), so it arrives right after the rate limit instead.
import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/host/host_controller.dart';
import 'package:zaki_link_mobile/core/host/host_core.dart';
import 'package:zaki_link_mobile/core/identity_store.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

import 'support/fake_host_device.dart';

void main() {
  test('a held-back pointer move reaches the other viewer within a fraction of a second, not at the next one-second tick', () async {
    final dev = FakeHostDevice();
    final host = HostController(device: dev, identities: IdentityStore(MemorySecretStore()));
    final sent = <Map<String, Object?>>[];
    host.bind(send: sent.add, sendBinary: (_) {}, aliasChanged: () {});
    host.core.mvOn = true;
    expect(await host.turnOn(), isTrue);
    Future<void> join(int v) async {
      host.core.onIncoming(v);
      final nonce = sent.lastWhere((m) => m['t'] == 'challenge' && m['to'] == v)['nonce']! as String;
      host.core.onText({'t': 'auth', 'from': v, 'mac': hmacHex(host.password, nonce)});
      await Future<void>.delayed(Duration.zero);
      host.answer(HostGrant.control);
      await Future<void>.delayed(const Duration(milliseconds: 20));
      host.core.onText({'t': 'hello', 'from': v, 'name': 'dev$v', 'caps': {'fa': false, 'mv': 1}});
    }

    await join(7);
    await join(8);
    final watch = Stopwatch()..start();
    // two quick moves of viewer 8: the second falls inside the rate limit of the first
    host.core.onText({'t': 'input', 'from': 8, 'k': 'mm', 'x': 0.2, 'y': 0.3});
    host.core.onText({'t': 'input', 'from': 8, 'k': 'mm', 'x': 0.9, 'y': 0.3});
    bool seen() => sent.any((m) => m['t'] == 'cursors' && m['to'] == 7 && (m['list']! as List).any((e) => (e as Map)['id'] == 8 && e['x'] == 0.9));
    while (!seen() && watch.elapsedMilliseconds < 900) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    expect(seen(), isTrue, reason: 'the last position arrived');
    expect(watch.elapsedMilliseconds, lessThan(600), reason: 'well before the one-second tick');
    await host.turnOff();
    host.dispose();
  });
}
