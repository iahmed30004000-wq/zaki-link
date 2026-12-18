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
import 'host_mv.dart';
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
  HostSession(this.id, this.grant, int Function() now, {this.color = '#888888'}) : flow = FrameFlow(now: now), started = now(), lastAck = now();
  final int id;
  HostGrant grant; // the person may take the touch away from one viewer while it is in (only with «more than one person» on)
  final String color; // the pointer's colour for the others (`roster`)
  int lastTakeAt = 0;
  bool wantFrame = false; // a picture was ready while this viewer's line was full: it gets one when it acknowledges
  bool pointed = false; // it moved its pointer at least once (only then is it drawn for the others)
  bool mv = false; // this viewer understands the messages about who holds the control (its hello said so)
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
  static const int maxViewers = 1; // one person at a time on a phone, unless the person switched «more than one person» on
  static final RegExp _lineBreakers = RegExp(r'[\u0000-\u001f\u007f\u200e\u200f\u202a-\u202e\u2066-\u2069]+');
  static const Map<String, Object?> caps = {'v': 2, 'h264': false, 'rtc': false, 'fa': true, 'aq': false, 'rec': false, 'rc': true};

  // ---------------------------------------------------------------- more than one person (OFF by default; every value comes from Settings)
  bool mvOn = false;
  int mvMax = kMvDefaultMax;
  String mvMode = kMvDefaultMode; // 'ask' | 'host'
  bool mvLabels = true; // the viewers' names are shown to each other
  int? _holder; // who touches the phone now (null = nobody: the person at the phone, or nobody yet)
  bool _hostHeld = false; // the person took the control for themselves
  final Set<int> _asks = {}; // viewers waiting for the person's yes («host» mode)
  int _lastCursorsAt = 0;
  bool _cursorsDirty = false;
  bool _cursorsShown = false; // pointers of other people were sent last time (so one empty list clears them when the room empties)
  static const int cursorEveryMs = 80;
  int? get holder => _holder;

  // ---------------------------------------------------------------- coloured pointers on THIS phone's own screen (OFF by default; Settings)
  // The people who are in each get a dot (their colour, their name) where their pointer is, drawn by the accessibility service over the other
  // apps. Only with «more than one person» ON as well. [onPointers] gets the whole list every time (an empty list = draw nothing).
  bool pointersOn = false;
  void Function(List<Map<String, Object?>> list)? onPointers;
  bool _pointersShown = false;
  bool _stopping = false; // stopAll is ending everybody: the ones still here are told nothing but «bye»
  bool _pointersDirty = false;
  int _lastPointersAt = 0;
  static const int pointersEveryMs = 80;
  bool get hostHeld => _hostHeld;
  Set<int> get asked => Set.unmodifiable(_asks);
  int get _capacity => mvCapacity(on: mvOn, max: mvMax);
  bool get _full => _sessions.length >= _capacity;

  /// switched on by the person (default OFF): while off, every request is answered «denied»
  bool enabled = false;
  String password = ''; // normalised (8 characters)
  String deviceName = '';
  void Function()? onChanged;

  /// set by the owner of the link: is this device the one the phone itself is viewing right now?
  bool Function(int id) isViewerPeer = (_) => false;

  /// a viewer's session ended (for any reason): whoever hangs sound or a call on it lets go
  void Function(int id)? onEnded;

  /// the first viewer (the one the file transfers belong to) is gone
  void Function()? onFilesPeerEnded;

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
    if (_full || isViewerPeer(from)) return _reject(from, 'busy'); // one at a time (or as many as the person allowed); not the device this phone is itself looking at (the relay keeps one session per pair of devices)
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
      if (_asking != null || _full) return _reject(from, 'busy');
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
    if (_asking != null || _full) return _reject(from, 'busy'); // one question at a time, one person inside at a time (or as many as the person allowed)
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
    if (_full) return _reject(from, 'busy');
    _last = null;
    final s = HostSession(from, grant, _now, color: mvColorFor(_sessions.values.map((x) => x.color), _sessions.length));
    s.files = filesAllowed() && _sessions.isEmpty; // with several people in, files go with the first one only (the transfer engine serves one)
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
      'caps': {...caps, if (mvOn) 'mv': 1},
      // «view only» although control was possible to ask for: the other side is told why (the accessibility service is off here)
      'note': ?(platform.controlReady ? null : 'no_control'),
    });
    platform.startFrames(_wanted());
    _mvSync();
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
        final again = s.hello; // a repeated hello must not make everybody redraw again and again
        s.hello = true;
        s.fa = c is Map && c['fa'] == true;
        s.mv = c is Map && c['mv'] != null && c['mv'] != false && c['mv'] != 0;
        final n = m['name'];
        if (n is String) {
          // plain text on one line, like a chat line: the name is shown to the other people in the room
          final clean = n.replaceAll(_lineBreakers, ' ').replaceAll(RegExp(r' {2,}'), ' ').trim();
          s.name = clean.length > 60 ? clean.substring(0, 60) : clean;
        }
        if (_trustNext.remove(from)) {
          _offerTrust(s);
        } else {
          final tr = trust.byViewer(from);
          if (tr != null && s.name.isNotEmpty && tr.name != s.name) {
            tr.name = s.name; // a device that was renamed shows its new name in the trusted list
            onTrustChanged?.call();
          }
        }
        if (mvOn && !again) {
          _broadcastRoster(); // its name is known now
          _sendCtlState(s);
          _sendCursors(force: true);
        }
        _changed();
      case 'input':
        final s = _sessions[from];
        if (s == null || !s.control || s.peerDown) return;
        final cmds = s.input.handle(m);
        if (mvOn) {
          final k = m['k'];
          if (k == 'mm' || k == 'md' || k == 'mu') {
            s.pointed = true;
            _cursorsDirty = true;
            _sendCursors();
            _emitPointers();
          }
          // everybody's pointer is shown to everybody; only the holder's touches are made
          if (mvInputDecision(holder: _holder, id: from, control: s.control) != 'ok') {
            s.input.release();
            return;
          }
        }
        if (cmds.isNotEmpty) platform.input(cmds);
      case 'clip':
        final s = _sessions[from];
        final t = m['text'];
        if (s == null || !s.control || t is! String || t.length > 20000) return;
        if (mvOn && mvInputDecision(holder: _holder, id: from, control: s.control) != 'ok') return; // only whoever touches the phone fills its clipboard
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
        final line = tx.replaceAll(_lineBreakers, ' ').replaceAll(RegExp(r' {2,}'), ' ').trim();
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
          _sendPending(s);
        }
      case 'release':
        s.input.release();
      case 'ctl_take':
        _onTake(s);
      case 'ctl_release':
        if (mvOn && mvMayRelease(holder: _holder, id: from)) _setHolder(null);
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
      // `lock`, `echo`, `audio`...: nothing to do on a phone
    }
  }

  void _onPeer(int from, bool down) {
    final s = _sessions[from];
    if (s == null) return;
    s.peerDown = down;
    if (down) {
      if (mvOn && _holder == from) _setHolder(null); // a holder whose line is gone does not keep the touch from everybody else
      onPeerDown?.call(from);
      s.input.release();
      s.flow.flush();
    } else {
      _refresh(s);
      if (mvOn) {
        _broadcastRoster(); // it missed everything while its line was down
        _sendCtlState(s);
        _sendCursors(force: true);
      }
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

  // ---------------------------------------------------------------- more than one person: who holds the touch, and what everybody is told
  Map<String, Object?> _stateOf(HostSession s) => {
    't': 'ctrl',
    'to': s.id,
    'op': 'ctl_state',
    'holder': _holder,
    'host': _hostHeld && _holder == null,
    'mode': mvModeOf(mvMode),
    'control': s.control,
    if (_asks.contains(s.id)) 'asked': true,
  };

  void _sendCtlState(HostSession s) {
    if (mvOn && s.mv && !s.peerDown) send(_stateOf(s));
  }

  void _broadcastCtlState() {
    for (final s in _sessions.values) {
      _sendCtlState(s);
    }
  }

  void _broadcastRoster() {
    if (!mvOn) return;
    final list = [for (final s in _sessions.values) {'id': s.id, 'name': mvLabels ? s.name : '', 'color': s.color}];
    for (final s in _sessions.values) {
      if (s.mv && !s.peerDown) send({'t': 'roster', 'to': s.id, 'list': list, if (!mvLabels) 'lbl': false});
    }
  }

  /// everybody's pointer to everybody else (a few times a second at most; `force` for a change of who is in)
  void _sendCursors({bool force = false}) {
    if (!mvOn || _sessions.length < 2) {
      _cursorsDirty = false;
      if (_cursorsShown && mvOn) {
        _cursorsShown = false; // the last other person left: whoever is still here must not keep a ghost pointer
        for (final s in _sessions.values) {
          if (s.mv && !s.peerDown) send({'t': 'cursors', 'to': s.id, 'ctl': _holder, 'list': <Object?>[], if (!mvLabels) 'lbl': false});
        }
      }
      return;
    }
    _cursorsShown = true;
    final t = _now();
    if (!force && t - _lastCursorsAt < cursorEveryMs) return;
    _lastCursorsAt = t;
    _cursorsDirty = false;
    final shown = [for (final s in _sessions.values) if (s.pointed && !s.peerDown) s];
    for (final s in _sessions.values) {
      if (!s.mv || s.peerDown) continue;
      final others = [for (final o in shown) if (o.id != s.id) {'id': o.id, 'x': o.input.x, 'y': o.input.y}];
      send({'t': 'cursors', 'to': s.id, 'ctl': _holder, 'list': others, if (!mvLabels) 'lbl': false});
    }
  }

  /// Tells the phone's screen where each person's pointer is (a few times a second at most; `force` for a change of who is in).
  void _emitPointers({bool force = false}) {
    final cb = onPointers;
    if (cb == null) return;
    if (!pointersOn || !mvOn) {
      _pointersDirty = false;
      if (_pointersShown) {
        _pointersShown = false;
        cb(const []); // switched off (or the feature that needs it): nothing stays on the screen
      }
      return;
    }
    final t = _now();
    if (!force && t - _lastPointersAt < pointersEveryMs) {
      _pointersDirty = true;
      return;
    }
    _lastPointersAt = t;
    _pointersDirty = false;
    final list = <Map<String, Object?>>[
      for (final s in _sessions.values)
        if (s.pointed && !s.peerDown) {'id': s.id, 'x': s.input.x, 'y': s.input.y, 'color': s.color, 'name': mvLabels ? s.name : ''},
    ];
    if (list.isEmpty && !_pointersShown) return;
    _pointersShown = list.isNotEmpty;
    cb(list);
  }

  /// the Settings switch for the dots on this phone
  void setPointers(bool on) {
    if (pointersOn == on) return;
    pointersOn = on;
    _emitPointers(force: true);
  }

  /// somebody joined / left / went away: the control must still belong to somebody who is here
  void _mvSync() {
    if (!mvOn) return;
    if (_holder != null && !_sessions.containsKey(_holder)) _holder = null;
    _asks.removeWhere((id) => !_sessions.containsKey(id));
    if (_sessions.isEmpty) _hostHeld = false;
    if (_sessions.length == 1) {
      final one = _sessions.values.first;
      if (mvAutoHolder(holder: _holder, hostHeld: _hostHeld, count: 1, control: one.control)) _holder = one.id;
    }
    _broadcastRoster();
    _broadcastCtlState();
    _sendCursors(force: true);
    _emitPointers(force: true);
  }

  void _setHolder(int? id) {
    if (_holder == id) return;
    final old = _holder;
    if (old != null) _sessions[old]?.input.release(); // never leave the previous holder's finger half down
    _holder = id;
    _hostHeld = id == null;
    if (id != null) _asks.remove(id);
    _broadcastCtlState();
    _sendCursors(force: true);
    _changed();
  }

  void _onTake(HostSession s) {
    if (!mvOn) {
      send({'t': 'ctrl', 'to': s.id, 'op': 'ctl_denied', 'reason': 'off'});
      return;
    }
    final t = _now();
    if (t - s.lastTakeAt < 500) return; // a viewer pressing again and again does not make everybody redraw again and again
    s.lastTakeAt = t;
    var d = mvTakeDecision(mode: mvMode, control: s.control, holder: _holder, id: s.id);
    if (d == 'grant' && _hostHeld && _holder == null) d = 'ask'; // the person took the touch for themselves: nobody takes it from them, they give it
    if (d == 'grant') {
      _setHolder(s.id);
    } else if (d == 'ask') {
      _asks.add(s.id);
      _broadcastCtlState();
      _changed(); // the screen shows who is asking
    } else if (d == 'same') {
      _sendCtlState(s);
    } else {
      send({'t': 'ctrl', 'to': s.id, 'op': 'ctl_denied', 'reason': d.substring(5)});
    }
  }

  /// the person at the phone gives the touch to one viewer (it must be allowed to control)
  void mvGive(int id) {
    final s = _sessions[id];
    if (mvOn && s != null && s.control) _setHolder(id);
  }

  /// the person takes the touch back for themselves
  void mvHostTake() {
    if (!mvOn) return;
    _hostHeld = true;
    _asks.clear();
    if (_holder == null) {
      _broadcastCtlState();
      _changed();
    } else {
      _setHolder(null);
    }
  }

  /// the person lets one viewer touch the phone (`on`) or only watch (`!on`), while it stays in
  void mvSetControl(int id, bool on) {
    final s = _sessions[id];
    if (!mvOn || s == null) return;
    s.grant = on && platform.controlReady ? HostGrant.control : HostGrant.view;
    if (!s.control) {
      s.input.release();
      s.files = false; // watch-only means no files either
      _asks.remove(id);
      if (_holder == id) {
        _setHolder(null);
        return;
      }
    }
    _mvSync(); // a lone viewer given the touch back holds it at once
    _sendCtlState(s);
    _changed();
  }

  /// the switch / mode / names were changed in Settings: everybody learns the new state; turning it off puts everything back as it was
  void mvApply({required bool was}) {
    if (mvOn) {
      // fewer places than people (the number was lowered): the newest ones leave
      for (final s in _sessions.values.skip(_capacity).toList()) {
        _endSession(s.id, 'closed', notify: true);
      }
      _mvSync();
    } else if (was) {
      for (final s in _sessions.values) {
        if (s.mv && !s.peerDown) send({'t': 'ctrl', 'to': s.id, 'op': 'ctl_state', 'off': true});
      }
      // one person at a time again: the first one who came stays — with the touch only if it was the one touching a moment ago
      if (_sessions.isNotEmpty) {
        final first = _sessions.values.first;
        if (_hostHeld || _holder != first.id) {
          first.grant = HostGrant.view;
          first.files = false;
        }
      }
      for (final s in _sessions.values.skip(1).toList()) {
        _endSession(s.id, 'closed', notify: true);
      }
      _holder = null;
      _hostHeld = false;
      _asks.clear();
      for (final s in _sessions.values) {
        s.input.release();
      }
    }
    _emitPointers(force: true);
    _changed();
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
        s.wantFrame = true;
        continue;
      }
      // a viewer that does not acknowledge pictures gets at most its own frame rate: nothing piles up in the socket
      if (!s.fa && s.sent > 0 && t - s.lastSentAt < 1000 ~/ s.cfg.fps) continue;
      // several viewers: the capture runs at the fastest one's rate, and a slower viewer gets no more than its own (the others would only
      // cost it bytes). The picture it skipped waits as the one to send next (`wantFrame`), so a screen that then stops changing still arrives.
      if (!_due(s, t)) {
        s.wantFrame = true;
        continue;
      }
      _sendFrame(s, jpeg);
    }
  }

  /// The least gap between two pictures to ONE viewer: its own frame rate, with 20 % slack so the capture's jitter never costs it a picture.
  /// Only while more than one viewer is in; a lone viewer is not paced here at all (the capture already runs at its rate).
  int _gapMs(HostSession s) => _sessions.length > 1 ? 800 ~/ s.cfg.fps.clamp(1, 60) : 0;
  bool _due(HostSession s, int t) => s.sent == 0 || t - s.lastSentAt >= _gapMs(s);

  /// The picture that had to wait (the line was full, or the viewer's own rate said not yet) goes out as soon as it may: the one already held,
  /// no second trip to Android.
  void _sendPending(HostSession s) {
    if (!s.wantFrame || s.peerDown) return;
    if (s.fa && !s.flow.canSend()) return;
    if (!_due(s, _now())) return;
    final l = _last;
    if (l != null) {
      _sendFrame(s, l);
    } else {
      s.wantFrame = false;
      platform.requestFrame();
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
    s.wantFrame = false; // it has a picture now
    if (s.fa) s.flow.onSent(out.length);
  }

  // ---------------------------------------------------------------- ending
  void _endSession(int id, String reason, {required bool notify}) {
    _trustNext.remove(id);
    final wasFirst = _sessions.isNotEmpty && _sessions.keys.first == id;
    final s = _sessions.remove(id);
    if (s == null) return;
    onEnded?.call(id);
    if (wasFirst) onFilesPeerEnded?.call();
    s.input.release();
    if (s.control) platform.input([{'op': 'clipClear'}]); // what the other side put on the clipboard does not stay behind
    if (notify) send({'t': 'bye', 'to': id, 'reason': reason});
    if (_sessions.isEmpty) {
      platform.stopFrames();
      _last = null;
      _holder = null;
      _hostHeld = false;
      _asks.clear();
    } else if (!_stopping) {
      platform.setFrames(_wanted());
      _mvSync(); // the control must still belong to somebody who is here
    }
    if (!_stopping) _emitPointers(force: true); // the one who left takes its dot with it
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
    // everybody goes: each one is told «bye» and nothing else (no roster / control state / pointers for people who are about to leave too)
    _stopping = true;
    try {
      for (final id in _sessions.keys.toList()) {
        _endSession(id, 'closed', notify: true);
      }
    } finally {
      _stopping = false;
    }
    _emitPointers(force: true); // the dots go with the people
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
    _mvSync(); // everybody is told again who holds the touch (a no-op while it is off)
    _changed();
  }

  /// Sends what was held back and is due: a picture a viewer's own frame rate postponed, and a throttled pointer move (to the other viewers, and to the dots on this phone's screen). The pointers are sent at most
  /// every [cursorEveryMs], so the LAST move of a burst waits for a look after that time: the controller calls this several times a second, not
  /// only with the one-second [tick] (the last position of a pointer used to arrive up to a second late).
  void flush() {
    for (final s in _sessions.values.toList()) {
      if (s.wantFrame && _last != null) _sendPending(s); // a picture a viewer's own rate held back, now due
    }
    if (mvOn && _cursorsDirty) _sendCursors();
    if (_pointersDirty) _emitPointers();
  }

  /// once a second: handshakes that sat too long, a viewer that stopped answering
  void tick() {
    final t = _now();
    flush();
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
