// «Trust this device» for the phone as a HOST: a viewer the person let in by hand, and ticked «trust it», gets a long random KEY (not a
// password). It comes back later by answering the challenge with HMAC('TT:' + key) and is let in with NO question, with the control it had
// (never more), until the person takes the trust away (one device, or all). Same wire as the Windows app (app/ui/trust-gate.js): the key
// is handed out in one `ctrl` message, so there is no relay change. Nothing here is on by itself: it exists only for a device the person
// chose to trust, one by one.
import 'dart:convert';

const int kHostTrustMax = 20; // trusted devices at most; the oldest goes when a new one comes
const int kHostTrustNameMax = 40;

bool validTrustToken(Object? t) => t is String && RegExp(r'^[0-9a-f]{64}$').hasMatch(t);

class HostTrustRec {
  HostTrustRec({required this.viewer, required this.token, required this.control, required this.name, required this.since});
  final int viewer; // the other device's number (the relay checks it, so it cannot be faked)
  final String token;
  final bool control; // what it was allowed when it was trusted
  String name;
  final int since;

  Map<String, Object?> toJson() => {'v': viewer, 't': token, 'c': control, 'n': name, 's': since};
}

class HostTrustBook {
  final List<HostTrustRec> _list = [];

  List<HostTrustRec> get list => List.unmodifiable(_list);
  bool get isEmpty => _list.isEmpty;

  HostTrustRec? byViewer(int id) {
    for (final r in _list) {
      if (r.viewer == id) return r;
    }
    return null;
  }

  static String _cut(String s) => s.replaceAll(RegExp(r'[\u0000-\u001f\u007f]'), ' ').substring(0, s.length > kHostTrustNameMax ? kHostTrustNameMax : s.length);

  void put(HostTrustRec r) {
    _list.removeWhere((x) => x.viewer == r.viewer);
    _list.add(HostTrustRec(viewer: r.viewer, token: r.token, control: r.control, name: _cut(r.name), since: r.since));
    while (_list.length > kHostTrustMax) {
      _list.removeAt(0);
    }
  }

  bool remove(int viewer) {
    final n = _list.length;
    _list.removeWhere((x) => x.viewer == viewer);
    return _list.length != n;
  }

  bool clear() {
    final had = _list.isNotEmpty;
    _list.clear();
    return had;
  }

  String encode() => jsonEncode(_list.map((r) => r.toJson()).toList());

  /// what comes back from the secure store is rebuilt field by field: anything else in it is dropped
  void load(String? raw) {
    _list.clear();
    if (raw == null || raw.isEmpty) return;
    try {
      final d = jsonDecode(raw);
      if (d is! List) return;
      for (final e in d) {
        if (e is! Map) continue;
        final v = e['v'], t = e['t'];
        if (v is! int || !validTrustToken(t)) continue;
        put(HostTrustRec(
          viewer: v,
          token: t as String,
          control: e['c'] == true,
          name: e['n'] is String ? e['n'] as String : '',
          since: e['s'] is int ? e['s'] as int : 0,
        ));
      }
    } catch (_) {
      _list.clear(); // nothing usable: the password and a tap are needed again, as before
    }
  }
}
