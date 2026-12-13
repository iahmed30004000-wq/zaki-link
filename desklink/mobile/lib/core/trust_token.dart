// The long-lived key a PC hands out when its owner turned on «ثق بهالجهاز» (off by default at the PC) and somebody there accepted
// this phone. With it the phone walks back in without the password and without anybody answering at the PC, also after this app was
// closed and opened. It is bound to this phone's relay number on the PC's side, has no expiry, and lasts until the PC's owner
// revokes it, or the person here forgets that PC («انسى هالجهاز») or logs out («تسجيل خروج»). It lives in the secure store only,
// one entry per PC. The proof is the usual challenge answer with the key 'TT:<token>' instead of the password (see
// app/ui/trust-gate.js on the PC). It never carries the Ctrl+Alt+Del grant.
import 'dart:convert';

final RegExp _tokenRe = RegExp(r'^[0-9a-f]{64}$');

class TrustToken {
  const TrustToken({required this.host, required this.token, this.name = ''});

  final int host;
  final String token;
  final String name;

  static bool validToken(Object? t) => t is String && _tokenRe.hasMatch(t);

  /// the key that answers the challenge instead of the password
  String get macKey => 'TT:$token';

  String toJson() => jsonEncode({'host': host, 'token': token, 'name': name});

  static TrustToken? parse(String? raw) {
    if (raw == null || raw.isEmpty) return null;
    try {
      final o = jsonDecode(raw);
      if (o is! Map) return null;
      final host = o['host'], token = o['token'];
      if (host is! int || !validToken(token)) return null;
      return TrustToken(host: host, token: token as String, name: o['name'] is String ? o['name'] as String : '');
    } catch (_) {
      return null;
    }
  }
}
