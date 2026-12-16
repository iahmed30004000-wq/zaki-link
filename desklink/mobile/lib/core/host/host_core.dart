// The phone as a HOST: somebody else looks at this phone's screen (and, if the person allows it, touches it). Pure logic: the
// WebSocket, the screen capture and the touches are behind small callbacks, so the whole conversation with the relay is tested
// without a phone. What it says on the wire is what the Windows app says (app/ui/app.js): challenge / auth / accept, hello, cfg,
// pictures with flow control, input.
//
// Nothing here lets anybody in silently: every viewer needs the password AND a tap on «allow» on this phone, every time.
import 'dart:math';
import 'dart:typed_data';

import '../protocol.dart';
import 'frame_flow.dart';
import 'host_input.dart';
import 'host_trust.dart';

/// The person's answer to the question. [noAnswer]: nobody answered in time (the screen was not looked at).
enum HostGrant { deny, view, control, noAnswer }

/// What the person at the phone is asked.
class HostAsk {
  const HostAsk(this.viewer, this.canControl);
  final int viewer;

  /// can this phone be touched from outside right now? (the accessibility service is on)
  final bool canControl;
}

class HostCfg {
  const HostCfg(this.fps, this.quality, this.scale);
  final int fps; // 1..60
  final int quality; // JPEG quality 10..95
  final double scale; // 0.25..1
  @override
  bool operator ==(Object other) => other is HostCfg && other.fps == fps && other.quality == quality && other.scale == scale;
  @override
  int get hashCode => Object.hash(fps, quality, scale);
}

/// The Android side (Kotlin): capture the screen as JPEG pictures, and touch the screen.
abstract class HostPlatform {
  /// the accessibility service is on, so touches can be made
  bool get controlReady;

  /// the real size of the screen in pixels
  ({int w, int h}) get screenSize;

  /// start / change / stop the stream of pictures (delivered back to [HostCore.onFrame])
  void startFrames(HostCfg cfg);
  void setFrames(HostCfg cfg);
  void stopFrames();

  /// make the next picture now, although nothing on the screen changed
  void requestFrame();

  /// touches and keys ([HostCmd] maps, see host_input.dart)
  void input(List<HostCmd> cmds);
}

class HostSession {
  HostSession(this.id, this.grant, int Function() now) : flow = FrameFlow(now: now), started = now(), lastAck = now();
  final int id;
  final HostGrant grant;
  final FrameFlow flow;
  final HostInput input = HostInput();
  bool fa = false; // the viewer acknowledges pictures
  bool peerDown = false;
  HostCfg cfg = const HostCfg(15, 55, 0.75);
  String name = '';
  final int started;
  int lastAck;
  int sent = 0; // pictures sent
  int lastSentAt = 0;
  bool hello = false;
  bool files = false; // the phone's owner allowed file transfer (the phone's own switch was on when this viewer came in)
  bool get control => grant == HostGrant.control;
}

class _Pend {
  _Pend(this.nonce, this.at);
  final String nonce;
  final int at;
  bool authed = false;
}

class HostCore {
  HostCore({
    required this.send,
    required this.sendBinary,
    required this.platform,
    required this.consent,
    int Function()? now,
    Uint8List Function(int n)? rand,
  }) : _now = now ?? (() => DateTime.now().millisecondsSinceEpoch),
       _rand = rand ?? _secureRand;

  final void Function(Map<String, Object?>) send;
  final void Function(Uint8List) sendBinary;
  final HostPlatform platform;

  /// asks the person at the phone (a dialog); completes with the answer. A timeout there means [HostGrant.deny].
  final Future<HostGrant> Function(HostAsk ask) consent;
  final int Function() _now;
  final Uint8List Function(int) _rand;

  static const int handshakeMs = 120000;
  static const int viewerGoneMs = 45000;
  static const int helloMs = 30000; // an accepted viewer that never says hello is not really there
  static const int maxFails = 5; // wrong passwords from ONE device before that device is shut out for a minute
  static const int maxFailsAll = 25; // from everybody together before the phone stops answering for a minute
  static const int maxPending = 8; // handshakes open at once
  static const int lockMs = 60000;
  static const int maxViewers = 1; // one person at a time on a phone
  static const Map<String, Object?> caps = {'v': 2, 'h264': false, 'rtc': false, 'fa': true, 'aq': false, 'rec': false, 'rc': true};

  /// switched on by the person (default OFF): while off, every request is answered «denied»
  bool enabled = false;
  String password = ''; // normalised (8 characters)
  String deviceName = '';
  void Function()? onChanged;

  /// set by the owner of the link: is this device the one the phone itself is viewing right now?
  bool Function(int id) isViewerPeer = (_) => false;

  /// a viewer's session ended (for any reason): whoever hangs sound or a call on it lets go
  void Function(int id)? onEnded;

  /// somebody knocked and could not get in: `off` (sharing is switched off here) or `no_answer` (nobody answered the question in time).
  /// The person is shown what was missing; nothing about the knocker but its number is kept.
  void Function(int viewer, String why)? onMissed;

  /// the devices the person chose to trust (a key each): they come back with no password and no question, until trust is taken away
  final HostTrustBook trust = HostTrustBook();

  /// the trust book changed: the owner of the link saves it (secure store)
  void Function()? onTrustChanged;
  final Set<int> _trustNext = {}; // the person ticked «trust it» for the viewer being let in now; the key goes out at its hello

  /// The person ticked «trust this device» for [viewer] in the question that is open now.
  void trustNext(int viewer) => _trustNext.add(viewer);

  /// is file transfer switched on on this phone (its own setting)? Asked once, when a viewer comes in: the viewer is told in `accept`.
  bool Function() filesAllowed = () => false;

  /// a file message (offer / accept / ack / done / cancel) of a viewer that may move files; the owner of the link runs the transfer
  void Function(int from, Map<String, dynamic> m)? onFile;

  /// the line to a viewer that is in went down (it may come back): whoever hangs file pieces on it lets go
  void Function(int id)? onPeerDown;

  /// a chat line from a viewer that is in
  void Function(int from, String text)? onChat;

  /// may binary file pieces from [from] be taken? (only a viewer that is in AND was allowed files)
  bool fileChunkOk(int from) => _sessions[from]?.files == true;

  /// a device came in on its key alone (nobody was asked): the person is told which one
  void Function(int viewer)? onTrustedIn;

  /// Taking the trust away also puts a trusted device that is inside right now out: «revoked» means out.
  void revokeTrust(int viewer) {
    if (trust.remove(viewer)) {
      onTrustChanged?.call();
      if (_sessions.containsKey(viewer)) _endSession(viewer, 'revoked', notify: true);
      _changed();
    }
  }

  void revokeAllTrust() {
    final ids = trust.list.map((r) => r.viewer).toList();
    if (trust.clear()) {
      onTrustChanged?.call();
      for (final id in ids) {
        if (_sessions.containsKey(id)) _endSession(id, 'revoked', notify: true);
      }
      _changed();
    }
  }

  final Map<int, _Pend> _pending = {};
  final Map<int, HostSession> _sessions = {};
  int? _asking;
  int _fails = 0;
  final Map<int, int> _failsBy = {};
  final Map<int, int> _lockBy = {};
  int _lockUntil = 0;
  Uint8List? _last;
  bool _wantFrame = false;

  static final Random _secure = Random.secure();
  static Uint8List _secureRand(int n) => Uint8List.fromList(List<int>.generate(n, (_) => _secure.nextInt(256)));

  List<HostSession> get sessions => List.unmodifiable(_sessions.values);
  bool get hasSession => _sessions.isNotEmpty;
  bool get locked => _now() < _lockUntil;

  /// the viewer the person is being asked about right now (null = nobody)
  int? get askingFor => _asking;

  /// is this peer a viewer of ours (so a message from it is for us, not for the phone's own viewer)?
  bool owns(int peer) => _pending.containsKey(peer) || _sessions.containsKey(peer);

  /// has this peer been let in (past the password and the owner's yes)? A stranger who is only knocking is not a session.
  bool isLetIn(int peer) => _sessions.containsKey(peer);

  /// A viewer was let in more than [afterMs] ago and not one picture has gone to it: the screen capture is silent (the person is told).
  bool noPictures(HostSession s, {int afterMs = 5000}) => s.sent == 0 && s.hello && !s.peerDown && (!s.fa || s.flow.canSend()) && _now() - s.started > afterMs;

  bool _lockedBy(int from) {
    final u = _lockBy[from];
    if (u == null) return false;
    if (_now() < u) return true;
    _lockBy.remove(from);
    return false;
  }

  void _changed() => onChanged?.call();

  String _hex(Uint8List b) => b.map((x) => x.toRadixString(16).padLeft(2, '0')).join();

  // ---------------------------------------------------------------- the handshake
  /// A viewer wants in (the relay says `incoming`).
  void onIncoming(int from) {
    if (!enabled) {
      onMissed?.call(from, 'off');
      return _reject(from, 'host_off'); // the other side is told WHY (sharing is off here), not just «refused»
    }
    _trustNext.remove(from); // a tick belongs to ONE question: a new knock starts without it
    if (locked || _lockedBy(from)) return _reject(from, 'locked');
    if (!_pending.containsKey(from) && _pending.length >= maxPending) return _reject(from, 'busy'); // a flood of knocks cannot fill the table
    if (_sessions.containsKey(from)) _endSession(from, 'replaced', notify: false); // the same device asks again: the old picture is dead
    if (_sessions.length >= maxViewers || isViewerPeer(from)) return _reject(from, 'busy'); // one at a time; not the device this phone is itself looking at (the relay keeps one session per pair of devices)
    final nonce = _hex(_rand(16));
    _pending[from] = _Pend(nonce, _now());
    send({'t': 'challenge', 'to': from, 'nonce': nonce});
  }

  void _reject(int to, String reason) {
    _pending.remove(to);
    _trustNext.remove(to);
    send({'t': 'reject', 'to': to, 'reason': reason});
    _changed();
  }

  bool _sameMac(String a, String b) {
    if (a.length != b.length) return false;
    var d = 0;
    for (var i = 0; i < a.length; i++) {
      d |= a.codeUnitAt(i) ^ b.codeUnitAt(i);
    }
    return d == 0;
  }

  /// The viewer's answer to the challenge.
  void onAuth(int from, Object? macObj) {
    final p = _pending[from];
    if (p == null || p.authed || macObj is! String) return;
    if (!enabled) return _reject(from, 'host_off');
    if (locked || _lockedBy(from)) return _reject(from, 'locked');
    // a trusted device answers with its key instead of the password: in with no question, with the control it had (never more)
    final tr = trust.byViewer(from);
    if (tr != null && _sameMac(hmacHex('TT:${tr.token}', p.nonce), macObj)) {
      _failsBy.remove(from);
      if (_asking != null || _sessions.isNotEmpty) return _reject(from, 'busy');
      p.authed = true;
      _accept(from, tr.control && platform.controlReady ? HostGrant.control : HostGrant.view);
      onTrustedIn?.call(from);
      return;
    }
    final expect = hmacHex(normPw(password), p.nonce);
    if (password.isEmpty || !_sameMac(expect, macObj)) {
      if (_failsBy.length > 200) _failsBy.clear();
      final n = (_failsBy[from] ?? 0) + 1;
      _failsBy[from] = n;
      if (n >= maxFails) {
        _lockBy[from] = _now() + lockMs; // only the one who kept guessing is shut out
        _failsBy.remove(from);
      }
      if (++_fails >= maxFailsAll) {
        _lockUntil = _now() + lockMs;
        _fails = 0;
      }
      return _reject(from, 'bad_password');
    }
    _failsBy.remove(from);
    if (_asking != null || _sessions.isNotEmpty) return _reject(from, 'busy'); // one question at a time, one person inside at a time
    p.authed = true;
    _asking = from;
    _changed();
    consent(HostAsk(from, platform.controlReady)).then((g) {
      if (_asking == from) _asking = null;
      if (!identical(_pending[from], p)) {
        _changed();
        return; // the viewer left (or asked again) while the person was thinking
      }
      if (!enabled) return _reject(from, 'host_off');
      if (g == HostGrant.noAnswer) {
        onMissed?.call(from, 'no_answer');
        return _reject(from, 'no_answer'); // the other side is told nobody answered, not that the owner refused
      }
      if (g == HostGrant.deny) {
        _trustNext.remove(from);
        return _reject(from, 'denied');
      }
      _accept(from, g == HostGrant.control && platform.controlReady ? HostGrant.control : HostGrant.view);
    }).catchError((_) {
      if (_asking == from) _asking = null;
      if (_pending.containsKey(from)) _reject(from, 'denied');
    });
  }

  /// the person said «trust it»: one random key, kept here and handed to that device once
  void _offerTrust(HostSession s) {
    final token = _hex(_rand(32));
    trust.put(HostTrustRec(viewer: s.id, token: token, control: s.control, name: s.name, since: _now()));
    send({'t': 'ctrl', 'to': s.id, 'op': 'trust', 'token': token});
    onTrustChanged?.call();
    _changed();
  }

  void _accept(int from, HostGrant grant) {
    _pending.remove(from);
    if (_sessions.isNotEmpty) return _reject(from, 'busy');
    _last = null;
    final s = HostSession(from, grant, _now);
    s.files = filesAllowed();
    _sessions[from] = s;
    final sz = platform.screenSize;
    send({
      't': 'accept',
      'to': from,
      'perms': {'control': s.control, 'files': s.files, 'secure': false},
      'screens': [
        {'index': 0, 'width': sz.w, 'height': sz.h, 'primary': true},
      ],
      'name': deviceName,
      'caps': caps,
      // «view only» although control was possible to ask for: the other side is told why (the accessibility service is off here)
      'note': ?(platform.controlReady ? null : 'no_control'),
    });
    platform.startFrames(_wanted());
    _changed();
  }

  // ---------------------------------------------------------------- the session
  HostCfg _wanted() {
    var fps = 1, q = 10, sc = 0.25;
    var any = false;
    for (final s in _sessions.values) {
      any = true;
      if (s.cfg.fps > fps) fps = s.cfg.fps;
      if (s.cfg.quality > q) q = s.cfg.quality;
      if (s.cfg.scale > sc) sc = s.cfg.scale;
    }
    return any ? HostCfg(fps, q, sc) : const HostCfg(15, 55, 0.75);
  }

  /// A text message from a viewer we know.
  void onText(Map<String, dynamic> m) {
    final from = m['from'] is num ? (m['from'] as num).toInt() : -1;
    switch (m['t']) {
      case 'auth':
        onAuth(from, m['mac']);
      case 'bye':
        if (_sessions.containsKey(from)) {
          _endSession(from, 'closed', notify: false);
        } else if (_pending.remove(from) != null) {
          if (_asking == from) _asking = null; // the person is still shown the question: the screen drops it when it sees nobody is asking
          _changed();
        }
      case 'peer':
        _onPeer(from, m['state'] == 'down');
      case 'hello':
        final s = _sessions[from];
        if (s == null) return;
        final c = m['caps'];
        s.hello = true;
        s.fa = c is Map && c['fa'] == true;
        final n = m['name'];
        if (n is String) s.name = n.length > 60 ? n.substring(0, 60) : n;
        if (_trustNext.remove(from)) {
          _offerTrust(s);
        } else {
          final tr = trust.byViewer(from);
          if (tr != null && s.name.isNotEmpty && tr.name != s.name) {
            tr.name = s.name; // a device that was renamed shows its new name in the trusted list
            onTrustChanged?.call();
          }
        }
        _changed();
      case 'input':
        final s = _sessions[from];
        if (s == null || !s.control || s.peerDown) return;
        final cmds = s.input.handle(m);
        if (cmds.isNotEmpty) platform.input(cmds);
      case 'clip':
        final s = _sessions[from];
        final t = m['text'];
        if (s == null || !s.control || t is! String || t.length > 20000) return;
        s.input.setClip(t);
        platform.input([
          {'op': 'clip', 's': t},
        ]);
      case 'voice':
        // no voice on this phone yet: say so, or the other side waits for ever
        if (m['op'] == 'req') send({'t': 'voice', 'to': from, 'op': 'no'});
      case 'file':
        final fs = _sessions[from];
        final h = onFile;
        if (fs != null && fs.files && h != null) {
          h(from, m);
        } else {
          // files are off here (or this viewer was not allowed them): an offer is answered «cancel», or the other side waits for ever
          final tid = m['tid'];
          if (m['op'] == 'offer' && tid is int) send({'t': 'file', 'to': from, 'op': 'cancel', 'tid': tid});
        }
      case 'chat':
        final cs = _sessions[from];
        final tx = m['text'];
        if (cs == null || tx is! String) return;
        // plain text on one line: control and direction-override characters are spaces, so a line cannot imitate another sender
        final line = tx.replaceAll(RegExp(r'[\u0000-\u001f\u007f\u200e\u200f\u202a-\u202e\u2066-\u2069]+'), ' ').replaceAll(RegExp(r' {2,}'), ' ').trim();
        if (line.isEmpty) return;
        onChat?.call(from, line.length > 2000 ? line.substring(0, 2000) : line);
      case 'ctrl':
        _onCtrl(from, m);
    }
  }

  void _onCtrl(int from, Map<String, dynamic> m) {
    final s = _sessions[from];
    if (s == null) return;
    switch (m['op']) {
      case 'cfg':
        final fps = (m['fps'] is num ? (m['fps'] as num).toInt() : s.cfg.fps).clamp(1, 60);
        final q = (m['quality'] is num ? (m['quality'] as num).toInt() : s.cfg.quality).clamp(10, 95);
        final sc = (m['scale'] is num ? (m['scale'] as num).toDouble() : s.cfg.scale).clamp(0.25, 1.0).toDouble();
        s.cfg = HostCfg(fps, q, sc);
        s.flow.fps = fps;
        platform.setFrames(_wanted());
      case 'refresh':
        _refresh(s);
      case 'fa':
        final l = m['l'];
        if (l is int) {
          s.flow.onAck(l);
          s.lastAck = _now();
          if (_wantFrame && s.flow.canSend()) {
            _wantFrame = false;
            final l2 = _last;
            if (l2 != null) {
              _sendFrame(s, l2); // the same picture we already hold: no second trip to Android
            } else {
              platform.requestFrame();
            }
          }
        }
      case 'release':
        s.input.release();
      case 'blank':
        if (m['on'] == false) {
          send({'t': 'ctrl', 'to': from, 'op': 'blank_ok', 'on': false});
        } else {
          send({'t': 'ctrl', 'to': from, 'op': 'blank_denied', 'reason': 'disabled'});
        }
      case 'restart':
      case 'restart_app':
        send({'t': 'ctrl', 'to': from, 'op': 'restart_denied', 'what': m['op'] == 'restart' ? 'pc' : 'app', 'reason': 'disabled'});
      case 'sas':
        send({'t': 'desk', 'to': from, 'state': 'sas_fail', 'code': 'denied'});
      // `lock`, `echo`, `audio`, `ctl_take`...: nothing to do on a phone
    }
  }

  void _onPeer(int from, bool down) {
    final s = _sessions[from];
    if (s == null) return;
    s.peerDown = down;
    if (down) {
      onPeerDown?.call(from);
      s.input.release();
      s.flow.flush();
    } else {
      _refresh(s);
    }
    // nobody is receiving while every link is down: the capture rests (and starts again when one comes back)
    if (_sessions.values.every((x) => x.peerDown)) {
      platform.stopFrames();
    } else {
      platform.setFrames(_wanted());
    }
    _changed();
  }

  void _refresh(HostSession s) {
    s.flow.flush();
    final l = _last;
    if (l != null) {
      _sendFrame(s, l);
    } else {
      platform.requestFrame();
    }
  }

  // ---------------------------------------------------------------- pictures
  /// A new picture (JPEG) from the screen capture.
  void onFrame(Uint8List jpeg) {
    if (_sessions.isEmpty) return; // a picture that was already on its way when the last viewer left must not be kept for the next one
    _last = jpeg;
    final t = _now();
    for (final s in _sessions.values) {
      if (s.peerDown) continue;
      if (s.fa && !s.flow.canSend()) {
        _wantFrame = true;
        continue;
      }
      // a viewer that does not acknowledge pictures gets at most its own frame rate: nothing piles up in the socket
      if (!s.fa && s.sent > 0 && t - s.lastSentAt < 1000 ~/ s.cfg.fps) continue;
      _sendFrame(s, jpeg);
    }
  }

  void _sendFrame(HostSession s, Uint8List jpeg) {
    final out = Uint8List(5 + jpeg.length);
    final b = ByteData.sublistView(out);
    b.setUint32(0, s.id);
    out[4] = 1;
    out.setRange(5, out.length, jpeg);
    sendBinary(out);
    s.sent++;
    s.lastSentAt = _now();
    if (s.fa) s.flow.onSent(out.length);
  }

  // ---------------------------------------------------------------- ending
  void _endSession(int id, String reason, {required bool notify}) {
    _trustNext.remove(id);
    final s = _sessions.remove(id);
    if (s == null) return;
    onEnded?.call(id);
    s.input.release();
    if (s.control) platform.input([{'op': 'clipClear'}]); // what the other side put on the clipboard does not stay behind
    if (notify) send({'t': 'bye', 'to': id, 'reason': reason});
    if (_sessions.isEmpty) {
      platform.stopFrames();
      _last = null;
    } else {
      platform.setFrames(_wanted());
    }
    _changed();
  }

  /// the person ended one session from the screen
  void endSession(int id) => _endSession(id, 'closed', notify: true);

  /// the switch was turned off, or the app is closing: nobody stays, nobody waits
  void stopAll() {
    for (final id in _pending.keys.toList()) {
      send({'t': 'reject', 'to': id, 'reason': 'denied'});
    }
    _pending.clear();
    _trustNext.clear();
    for (final id in _sessions.keys.toList()) {
      _endSession(id, 'closed', notify: true);
    }
    _changed();
  }

  /// the relay's answer to our `register`: the sessions it still keeps for us. One it forgot is over; a half-done handshake died with the socket.
  void onRegistered(List<int> live) {
    for (final id in _sessions.keys.toList()) {
      if (!live.contains(id)) _endSession(id, 'timeout', notify: false);
    }
    _pending.clear();
    _trustNext.clear();
    _asking = null;
    for (final s in _sessions.values) {
      s.peerDown = false;
    }
    _changed();
  }

  /// once a second: handshakes that sat too long, a viewer that stopped answering
  void tick() {
    final t = _now();
    for (final e in _pending.entries.toList()) {
      if (t - e.value.at > handshakeMs && _asking != e.key) _reject(e.key, 'timeout');
    }
    for (final s in _sessions.values.toList()) {
      if (!s.hello && t - s.started > helloMs && !s.peerDown) {
        _endSession(s.id, 'timeout', notify: true);
        continue;
      }
      if (s.fa && s.sent > 0 && t - s.lastAck > viewerGoneMs && !s.peerDown) _endSession(s.id, 'timeout', notify: true);
    }
  }
}
