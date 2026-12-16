// What must NOT sit in ordinary preferences: the phone's identity at the relay (9-digit id + 32-hex key; the key "owns" the
// id) and, only if the person asked for it, the passwords of devices (one entry each). They live in flutter_secure_storage: on Android
// that is encrypted with a key held in the Android Keystore, and the manifest forbids backups (allowBackup=false), so
// neither leaves the phone. Logs never contain them.
import 'dart:convert';
import 'dart:math';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';

import 'protocol.dart';

abstract class SecretStore {
  Future<String?> read(String key);
  Future<void> write(String key, String value);
  Future<void> delete(String key);
}

class SecureSecretStore implements SecretStore {
  SecureSecretStore([FlutterSecureStorage? s])
    : _s = s ?? const FlutterSecureStorage();
  final FlutterSecureStorage _s;
  @override
  Future<String?> read(String key) async {
    try {
      return await _s.read(key: key);
    } catch (_) {
      return null; // a store that cannot be read (keystore reset) behaves as empty: a new identity is made
    }
  }

  @override
  Future<void> write(String key, String value) =>
      _s.write(key: key, value: value);
  @override
  Future<void> delete(String key) => _s.delete(key: key);
}

class MemorySecretStore implements SecretStore {
  final Map<String, String> data = {};
  @override
  Future<String?> read(String key) async => data[key];
  @override
  Future<void> write(String key, String value) async => data[key] = value;
  @override
  Future<void> delete(String key) async => data.remove(key);
}

class Identity {
  const Identity(this.id, this.key);
  final int id;
  final String key;
}

String _hex(List<int> b) =>
    b.map((x) => x.toRadixString(16).padLeft(2, '0')).join();

Identity newIdentity([Random? rnd]) {
  final r = rnd ?? Random.secure();
  final key = _hex(List<int>.generate(16, (_) => r.nextInt(256)));
  return Identity(100000000 + r.nextInt(900000000), key);
}

class IdentityStore {
  IdentityStore(this._s);
  final SecretStore _s;
  static const _hostPwKey = 'host_pw', _hostAliasKey = 'host_alias', _hostTrustKey = 'host_trust';
  static const _idKey = 'relay_id', _secKey = 'relay_key', _pwPrefix = 'pw_', _retKey = 'return_token', _trustPrefix = 'trust_', _trustIdx = 'trust_ids';

  /// The stored identity, or a new one (which is stored at once).
  Future<Identity> load() async {
    final id = int.tryParse(await _s.read(_idKey) ?? '');
    final key = await _s.read(_secKey);
    if (validRelayId(id) &&
        key != null &&
        RegExp(r'^[0-9a-f]{32}$').hasMatch(key))
      { return Identity(id!, key); }
    return renew();
  }

  Future<Identity> renew() async {
    final i = newIdentity();
    await _s.write(_idKey, '${i.id}');
    await _s.write(_secKey, i.key);
    return i;
  }

  /// `id_taken` from the relay: somebody else owns this id with another key: make a new one.
  Future<Identity> replace() => renew();

  // ---- passwords of devices, one entry per device, only when "remember password" is on
  Future<void> savePassword(String deviceId, String pw) =>
      _s.write('$_pwPrefix$deviceId', pw);
  Future<String?> passwordFor(String deviceId) async {
    final v = await _s.read('$_pwPrefix$deviceId');
    return v == null || v.isEmpty ? null : v;
  }

  Future<void> forgetPassword(String deviceId) =>
      _s.delete('$_pwPrefix$deviceId');

  // ---- the one-time token that lets this phone walk back in after the PC (or its app) restarted: only the latest one, only until
  // it expires, only in the secure store (never in preferences, never in a log).
  Future<void> saveReturn(String json) => _s.write(_retKey, json);
  Future<String?> loadReturn() => _s.read(_retKey);
  Future<void> clearReturn() => _s.delete(_retKey);

  // ---- «ثق بهالجهاز»: the long-lived key each PC handed out (only when its owner turned that on). One entry per PC in the secure
  // store, plus a list of which PCs have one (so a logout can remove them all). Never in preferences, never in a log.
  Future<List<int>> trustIds() async {
    try {
      final o = jsonDecode(await _s.read(_trustIdx) ?? '[]');
      return o is List ? o.whereType<int>().toList() : <int>[];
    } catch (_) {
      return <int>[];
    }
  }

  Future<void> saveTrust(int host, String json) async {
    await _s.write('$_trustPrefix$host', json);
    final ids = await trustIds();
    if (!ids.contains(host)) await _s.write(_trustIdx, jsonEncode([...ids, host]));
  }

  Future<String?> loadTrust(int host) => _s.read('$_trustPrefix$host');

  Future<void> clearTrust(int host) async {
    await _s.delete('$_trustPrefix$host');
    final ids = await trustIds();
    if (ids.contains(host)) await _s.write(_trustIdx, jsonEncode(ids.where((e) => e != host).toList()));
  }

  // ---- the phone as a HOST (step 9): its own password (what a person types to look at THIS phone) and its user name. Secure store, never preferences.
  Future<String?> hostPassword() => _s.read(_hostPwKey);
  Future<void> saveHostPassword(String pw) => _s.write(_hostPwKey, pw);
  Future<String?> hostAlias() => _s.read(_hostAliasKey);
  Future<void> saveHostAlias(String a) => _s.write(_hostAliasKey, a);
  // the devices this phone trusts as a host (a key each, set by the person one by one): secure store, never preferences
  Future<String?> hostTrust() => _s.read(_hostTrustKey);
  Future<void> saveHostTrust(String json) => _s.write(_hostTrustKey, json);

  Future<void> clearAllTrust() async {
    for (final id in await trustIds()) {
      await _s.delete('$_trustPrefix$id');
    }
    await _s.delete(_trustIdx);
  }
}
