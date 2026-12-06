// The one-time token the other PC hands out when it accepts this phone: it lets the phone walk back in, without a password and
// without anybody at the PC, after the PC (or its app) restarted. It is bound to this phone's relay number on the PC's side,
// expires (the PC decides how long; 1..120 minutes), is used up by the first connection that proves it, and never carries the
// Ctrl+Alt+Del grant. It lives in the secure store only. The proof is the usual challenge answer, with the key 'RT:<token>'
// instead of the password (see app/ui/return-gate.js on the PC).
import 'dart:convert';

const int kReturnMinMinutes = 1, kReturnMaxMinutes = 120;

final RegExp _tokenRe = RegExp(r'^[0-9a-f]{64}$');

class ReturnToken {
  const ReturnToken({
    required this.host,
    required this.token,
    required this.until,
    this.name = '',
    this.restarting = false,
  });

  final int host;
  final String token;
  final DateTime until;
  final String name;

  /// a restart was asked for and confirmed by the PC: the phone waits for it to come back (also after the app was closed)
  final bool restarting;

  static int clampMinutes(Object? m) =>
      (m is num ? m.round() : 15).clamp(kReturnMinMinutes, kReturnMaxMinutes);

  static bool validToken(Object? t) => t is String && _tokenRe.hasMatch(t);

  bool validAt(DateTime now) => validToken(token) && until.isAfter(now);

  /// the key that answers the challenge instead of the password
  String get macKey => 'RT:$token';

  ReturnToken copyWith({DateTime? until, bool? restarting, String? name}) =>
      ReturnToken(
        host: host,
        token: token,
        until: until ?? this.until,
        name: name ?? this.name,
        restarting: restarting ?? this.restarting,
      );

  String toJson() => jsonEncode({
    'host': host,
    'token': token,
    'until': until.millisecondsSinceEpoch,
    'name': name,
    'restarting': restarting,
  });

  static ReturnToken? parse(String? raw) {
    if (raw == null || raw.isEmpty) return null;
    try {
      final o = jsonDecode(raw);
      if (o is! Map) return null;
      final host = o['host'], token = o['token'], until = o['until'];
      if (host is! int || !validToken(token) || until is! int) return null;
      return ReturnToken(
        host: host,
        token: token as String,
        until: DateTime.fromMillisecondsSinceEpoch(until),
        name: o['name'] is String ? o['name'] as String : '',
        restarting: o['restarting'] == true,
      );
    } catch (_) {
      return null;
    }
  }
}
