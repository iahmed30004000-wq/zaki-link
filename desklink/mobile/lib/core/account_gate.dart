// User names (6b): the phone side of app/ui/account-gate.js. Pure logic, no network.
// Both are tested against test/fixtures/account_vectors.json, so the phone and the PC always read a name the same way.
// The relay only maps a name to a number; the password check is the old one (HMAC of the host's nonce).

// written as escapes: the app's rule is that Arabic text lives in l10n/ar.dart only (these two words are parsed here, not shown)
<<<<<<< HEAD
=======
import 'dart:math';

>>>>>>> wip-host
const String kLabelUser = '\u0627\u0633\u0645 \u0627\u0644\u0645\u0633\u062A\u062E\u062F\u0645'; // user name
const String kLabelPw = '\u0643\u0644\u0645\u0629 \u0627\u0644\u0633\u0631'; // password

final RegExp _aliasRe = RegExp(r'^[a-z\u0621-\u064A][a-z0-9\u0621-\u064A._-]{2,23}$');
final RegExp _allDigits = RegExp(r'^\d+$');

/// 3..24 letters / digits / dot / dash / underscore, never digits only, lower case; null when it is not one.
String? normalizeAlias(String? v) {
  if (v == null) return null;
  final a = v.trim().toLowerCase();
  return _aliasRe.hasMatch(a) && !_allDigits.hasMatch(a) ? a : null;
}

String _squash(String s) => s.replaceAll(RegExp(r'[\s\u00a0]+'), '');
bool _isId(String s) => RegExp(r'^\d{9}$').hasMatch(_squash(s));
String _normPw(String s) => s.replaceAll(RegExp(r'\s+'), '').toUpperCase();

/// What was typed or pasted in the «device» box.
class AccountTarget {
  const AccountTarget.id(this.id)
      : kind = 'id',
        alias = null,
        password = null;
  const AccountTarget.alias(this.alias)
      : kind = 'alias',
        id = null,
        password = null;
  const AccountTarget.creds({this.id, this.alias, required this.password}) : kind = 'creds';

  /// 'id' | 'alias' | 'creds' (a name or a number together with a password)
  final String kind;
  final int? id;
  final String? alias;
  final String? password;

  /// true when the target is a 9-digit number (no lookup needed)
  bool get byId => id != null;
}

/// A name (or number) together with a password: the text of the «copy» button, or «name password».
AccountTarget? parseCredentials(String? text) {
  if (text == null || text.length > 300) return null;
  final t = text.replaceAll(RegExp('[\u200e\u200f\u202a-\u202e]'), '').trim();
  if (t.isEmpty) return null;
  String? user;
  String? pw;
  final mu = RegExp('$kLabelUser\\s*[:\uFF1A]\\s*([\\s\\S]*?)\\s*(?=$kLabelPw|\$)').firstMatch(t);
  final mp = RegExp('$kLabelPw\\s*[:\uFF1A]\\s*([\\s\\S]*?)\\s*(?=$kLabelUser|\$)').firstMatch(t);
  if (mu != null && mp != null) {
    user = mu.group(1)!.trim();
    pw = mp.group(1)!.trim();
  }
  if (user == null || pw == null) {
    final spaced = RegExp(r'^(\d{3}\s\d{3}\s\d{3})\s+(\S+(?:\s\S+)?)$').firstMatch(t);
    if (spaced != null) {
      user = spaced.group(1)!;
      pw = spaced.group(2)!;
    } else {
      final parts = t.split(RegExp(r'\s+'));
      if (parts.length != 2) return null;
      user = parts[0];
      pw = parts[1];
    }
  }
  final password = _normPw(pw);
  if (!RegExp(r'^[A-Z0-9]{4,32}$').hasMatch(password)) return null;
  if (_isId(user)) return AccountTarget.creds(id: int.parse(_squash(user)), password: password);
  final a = normalizeAlias(user);
  if (a == null) return null;
  return AccountTarget.creds(alias: a, password: password);
}

/// A number, a user name, or a name + password; null when it is none of them.
AccountTarget? parseTarget(String? text) {
  if (text == null) return null;
  final t = text.trim();
  if (t.isEmpty) return null;
  if (_isId(t)) return AccountTarget.id(int.parse(_squash(t)));
  final a = normalizeAlias(t);
  if (a != null) return AccountTarget.alias(a);
  return parseCredentials(t);
}

/// The text a «copy» button puts on the clipboard.
String copyText(String alias, String password) => '$kLabelUser: $alias\n$kLabelPw: $password';
<<<<<<< HEAD
=======

/// A fresh random user name for a device that has none («zaki-» and five letters or digits, none that look alike).
String randomAlias([Random? rnd]) {
  final r = rnd ?? Random.secure();
  const chars = 'abcdefghjkmnpqrstuvwxyz23456789';
  return 'zaki-${List<String>.generate(5, (_) => chars[r.nextInt(chars.length)]).join()}';
}
>>>>>>> wip-host
