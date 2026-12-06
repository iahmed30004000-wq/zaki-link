// One viewer: the relay link, the handshake with the other PC (challenge -> HMAC -> accept), one open session, the picture,
// and everything that goes back (mouse, keys, clipboard). Speaks the UNCHANGED relay protocol, exactly like the phone page
// (server/mobile/mobile.js) and the desktop viewer. All text for the person goes through l10n/ar.dart.
import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/defaults.dart';
import '../l10n/ar.dart';
import 'device_book.dart';
import 'file_transfer.dart';
import 'gestures.dart';
import 'identity_store.dart';
import 'platform_io.dart';
import 'protocol.dart';
import 'relay.dart';
import 'remote_keys.dart';
import 'settings.dart';

/// A short message for the person (shown as a snack bar).
class Notice {
  const Notice(this.text, {this.error = false, this.seconds = 3});
  final String text;
  final bool error;
  final int seconds;
}

class Session {
  Session(this.id, this.info);
  final int id;
  final AcceptInfo info;
  bool peerDown = false;
  bool protectedDesk = false;
  int frames = 0;
  int? monitor; // set once the person picks a screen; until then the PC's own choice stays
  bool secure = false; // the person at the PC allowed the lock screen / UAC / Ctrl+Alt+Del for this session
  bool aqOn = false; // the PC lowered the quality because the line is slow
  Uint8List? latest;
  bool decoding = false;
}

typedef FrameDecoder = Future<ui.Image> Function(Uint8List jpeg);

Future<ui.Image> decodeJpeg(Uint8List jpeg) async {
  final codec = await ui.instantiateImageCodec(jpeg);
  try {
    return (await codec.getNextFrame()).image;
  } finally {
    codec.dispose();
  }
}

class Pending {
  Pending(this.to, this.pw);
  final int to;
  String? pw; // lives in memory only and is dropped once the MAC is sent
  String? nonce;
  Timer? timer;
  int updTries = 0;
}

class ViewerController extends ChangeNotifier {
  ViewerController({
    required this.settings,
    required this.identities,
    required this.prefs,
    Connector? connector,
    FrameDecoder? decoder,
    this.allowInsecure = false,
    Duration? updateRetryEvery,
    Duration? handshakeTimeout,
    Duration? pasteDelay,
    DeviceBook? devices,
    this.clipboard = const SystemClipboardIO(),
    this.saver = const GalleryScreenshotSaver(),
    FileIO? fileIO,
    Duration? clipPoll,
    DateTime Function()? now,
  }) : devices = devices ?? DeviceBook(prefs),
       _clipPoll = clipPoll ?? Duration(milliseconds: kLink.clipPollMs),
       _now = now ?? DateTime.now,
       _connector = connector, // ignore: prefer_initializing_formals
       _decoder = decoder ?? decodeJpeg,
       _updateRetryEvery =
           updateRetryEvery ?? Duration(seconds: kLink.updateRetryEverySec),
       _handshakeTimeout =
           handshakeTimeout ?? Duration(seconds: kLink.handshakeTimeoutSec) {
    keys = RemoteKeys(
      sendIn: _sendIn,
      sendClip: (text) {
        final s = sess;
        if (s != null) _send({'t': 'clip', 'to': s.id, 'text': text});
      },
      canSend: () => sess,
      ensureDriver: () {
        if (_lastMM != null) _sendIn({'k': 'mm', ..._lastMM!});
      },
      onArabicHint: () => _notice(Notice(t('arabic_hint'), seconds: 9)),
      onMods: (_) => notifyListeners(),
      pasteDelay: pasteDelay ?? Duration(milliseconds: kLink.pasteDelayMs),
    );
    gestures = GestureEngine(
      config: gestureConfig
        ..sens = settings.sensitivity
        ..wheelK = settings.wheelK
        ..longMs = settings.longMs
        ..invertScroll = settings.invertScroll
        ..accel = settings.acceleration,
      emit: _onGesture,
      base: () => pictureBox(),
      viewport: () => viewportBox(),
      mode: settings.touchMode,
    );
    files = FileTransfers(
      io: fileIO ?? const ChannelFileIO(),
      blocked: _fileBlocked,
      maxBytes: () => settings.fileMaxMb * 1024 * 1024,
      sendJson: (m) {
        final s = sess;
        if (s != null) _send({...m, 'to': s.id});
      },
      sendChunk: _sendFilePiece,
      say: (text, {bool error = false, int seconds = 3}) => _notice(Notice(text, error: error, seconds: seconds)),
      touching: () => DateTime.now().difference(_lastInputAt).inMilliseconds < 300,
    );
    settings.addListener(_onSettings);
  }

  final AppSettings settings;
  final IdentityStore identities;
  final SharedPreferences prefs;
  final bool allowInsecure;
  final DeviceBook devices;
  final ClipboardIO clipboard;
  final ScreenshotSaver saver;
  final Duration _clipPoll;
  final DateTime Function() _now;
  final Connector? _connector;
  final FrameDecoder _decoder;
  final Duration _updateRetryEvery, _handshakeTimeout;
  late final RemoteKeys keys;
  late final FileTransfers files;
  DateTime _lastInputAt = DateTime.fromMillisecondsSinceEpoch(0);
  late final GestureEngine gestures;
  final GestureConfig gestureConfig = GestureConfig.defaults();

  RelayLink? _link;
  late Identity me;
  bool _started = false, _disposed = false;

  WsState wsState = WsState.wait;
  Pending? pending;
  Session? sess;
  bool linkDown = false;
  bool inBackground = false;
  String connectingLabel = '';
  String error = '';
  ui.Image? frame;
  int frameCount = 0;
  Timer? _downTimer;
  final Map<int, DateTime> _endedAt =
      {}; // peers we said bye to: the relay echoes that bye to us too
  Map<String, Object?>? _lastMM;
  String _serverInUse = '';

  final _notices = StreamController<Notice>.broadcast();
  Stream<Notice> get notices => _notices.stream;
  void _notice(Notice n) {
    if (!_notices.isClosed) _notices.add(n);
  }

  bool get online => wsState == WsState.on;
  bool get connecting => pending != null;
  bool get canControl => sess?.info.control == true;
  bool get linkOpen => _link?.isOpen == true;

  // ---------------------------------------------------------------- life
  Future<void> start() async {
    if (_started) return;
    _started = true;
    me = await identities.load();
    _openLink();
  }

  void _openLink() {
    _serverInUse = settings.server;
    final link = RelayLink(
      url: () => settings.server,
      register: () => {'t': 'register', 'id': me.id, 'key': me.key},
      onText: _onText,
      onBinary: _onBinary,
      onState: (s) {
        wsState = s;
        notifyListeners();
      },
      onClosed: _onClosed,
      inSession: () => sess != null,
      connector: _connector,
    );
    _link = link;
    unawaited(link.connect());
  }

  void _onSettings() {
    gestureConfig
      ..sens = settings.sensitivity
      ..wheelK = settings.wheelK
      ..longMs = settings.longMs
      ..invertScroll = settings.invertScroll
      ..accel = settings.acceleration;
    if (settings.clipboardSync && !_clipWas)
      { unawaited(
        _clipBaseline(),
      ); } // switched on now: what is on the clipboard now is not sent
    _clipWas = settings.clipboardSync;
    _updateClipTimer();
    if (!settings.fileTransfer && files.busy) files.cancelAll(); // switched off: nothing carries on
    if (sess != null && _qualityKey() != _sentQuality) {
      // only a change of the picture numbers is worth telling the PC (not haptics, pointer speed ...)
      _sendCfg(inBackground ? kLink.backgroundFps : null);
      if (!inBackground) _send({'t': 'ctrl', 'to': sess!.id, 'op': 'refresh'});
    }
    // a new relay address applies when nothing is open
    if (settings.server != _serverInUse &&
        sess == null &&
        pending == null &&
        _started) {
      final old = _link;
      _link = null;
      unawaited(old?.close());
      _openLink();
    }
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    settings.removeListener(_onSettings);
    pending?.timer?.cancel();
    _downTimer?.cancel();
    _moveTimer?.cancel();
    _clipTimer?.cancel();
    unawaited(_link?.close());
    frame?.dispose();
    frame = null;
    files.dispose();
    unawaited(_notices.close());
    super.dispose();
  }

  @override
  void notifyListeners() {
    if (!_disposed) super.notifyListeners();
  }

  void _send(Map<String, Object?> m) => _link?.send(m);

  /// Why files may not move right now (the l10n key), or null when they may: the phone's own switch, an open session, the PC's
  /// permission for files AND for control (both are required here), and a live line.
  String? _fileBlocked() {
    final s = sess;
    if (!settings.fileTransfer) return 'file_off';
    if (s == null) return 'file_no_session';
    if (!s.info.files) return 'file_noperm';
    if (!s.info.control) return 'file_nocontrol';
    if (linkDown || s.peerDown) return 'file_link_down';
    return null;
  }

  /// Whether the Files entry is offered at all (nothing is shown when the setting is off or the PC did not allow it).
  bool get filesAvailable => sess != null && _fileBlocked() == null;

  /// [u32 peer][u8 2][u32 tid][piece]
  void _sendFilePiece(int tid, Uint8List data) {
    final s = sess;
    if (s == null) return;
    final frame = Uint8List(9 + data.length);
    final dv = ByteData.sublistView(frame)
      ..setUint32(0, s.id)
      ..setUint8(4, 2)
      ..setUint32(5, tid);
    assert(dv.lengthInBytes == frame.length);
    frame.setRange(9, frame.length, data);
    _link?.sendBinary(frame);
  }

  // ---------------------------------------------------------------- messages from the relay
  void _onText(Map<String, dynamic> m) {
    switch (m['t']) {
      case 'registered':
        _onRegistered(m);
      case 'pong':
        _link?.pong();
      case 'peer':
        _onPeer(m);
      case 'error':
        _onServerError(m);
      case 'offline':
        _failPending(t('err_offline'));
      case 'challenge':
        unawaited(_onChallenge(m));
      case 'accept':
        _onAccept(m);
      case 'reject':
        final p = pending;
        if (p != null &&
            m['from'] == p.to &&
            !_retryUpdating(p, m['reason'] as String?)) {
          _failPending(t(rejectKey(m['reason'] as String?)), notifyPeer: false);
        }
      case 'bye':
        _onBye(m);
      case 'aq':
        if (sess != null && m['from'] == sess!.id) {
          sess!.aqOn = m['on'] == true;
          _notice(Notice(t(m['on'] == true ? 'aq_on' : 'aq_off')));
          notifyListeners();
        }
      case 'clip':
        unawaited(_onClip(m));
      case 'desk':
        _onDesk(m);
      case 'file':
        final s = sess;
        if (s != null && m['from'] == s.id) files.onMessage(m);
      default:
        break; // hello / roster / cursors / audio / chat / ctrl: nothing to do
    }
  }

  void _onBinary(Uint8List buf) {
    final s = sess;
    if (buf.length < 6 || s == null) return;
    final from = ByteData.sublistView(buf).getUint32(0);
    if (from != s.id) return;
    // pictures are acknowledged on arrival: the host only keeps a few on their way, so a slow line never piles up lag
    if (buf[4] == 1) {
      _send({'t': 'ctrl', 'to': s.id, 'op': 'fa', 'l': buf.length});
      _onVideo(s, buf);
    }
    if (buf[4] == 2) files.onChunk(buf);
    // kinds 3 (audio), 4 (clipboard image), 5 (H.264), 6 (voice) are not used (caps say so)
  }

  void _onRegistered(Map<String, dynamic> m) {
    _link?.registered();
    final live = m['sessions'] is List
        ? (m['sessions'] as List)
              .whereType<num>()
              .map((e) => e.toInt())
              .toList()
        : <int>[];
    final s = sess;
    if (s != null) {
      if (!live.contains(s.id)) {
        _endSession(t('ended_timeout'), notify: false);
        return;
      }
      _onLinkRestored();
    } else if (pending == null) {
      _tryResume(live);
    }
  }

  void _onClosed() {
    if (pending != null)
      { _failPending(
        t('err_not_connected'),
      ); } // a half-done handshake dies with the socket
    if (sess != null)
      { _onLinkDown(); } // an accepted session is kept by the relay for ~2 minutes
  }

  void _onServerError(Map<String, dynamic> m) {
    final code = m['code'];
    if (code == 'id_taken') {
      identities.replace().then((i) {
        me = i;
        _send({'t': 'register', 'id': me.id, 'key': me.key});
      });
    } else if (code == 'rate_limited') {
      _failPending(t('err_rate'));
    } else if (code == 'no_session') {
      final to = m['to'] is num ? (m['to'] as num).toInt() : -1;
      if (sess != null && to == sess!.id) {
        _endSession(t('ended_lost'), notify: false);
      } else if (pending != null && to == pending!.to) {
        _failPending(t('err_timeout'), notifyPeer: false);
      }
    }
  }

  // ---------------------------------------------------------------- connect / handshake
  /// [idText]: what the person typed (digits and spaces), [pwRaw]: the password as typed.
  void connect(String idText, String pwRaw) {
    _setError('');
    final digits = idText.replaceAll(RegExp(r'\s+'), '');
    if (!RegExp(r'^\d{9}$').hasMatch(digits))
      { return _setError(t('err_invalid_id')); }
    final id = int.parse(digits);
    final pw = normPw(pwRaw);
    if (pw.isEmpty) return _setError(t('err_no_password'));
    if (id == me.id) return _setError(t('err_self'));
    if (!online) return _setError(t('err_not_connected'));
    if (pending != null || sess != null) return;
    final p = Pending(id, pw);
    p.timer = Timer(_handshakeTimeout, () => _failPending(t('err_timeout')));
    pending = p;
    connectingLabel = t('connecting');
    notifyListeners();
    _send({'t': 'connect', 'to': id});
    settings.update((s) => s.lastDeviceId = digits);
    if (settings.rememberPassword) {
      unawaited(identities.savePassword(digits, pw));
    }
  }

  /// One tap on a device of the list: connects with its saved password. False when none is saved (the page then asks).
  Future<bool> connectSaved(String id) async {
    final pw = await identities.passwordFor(id);
    if (pw == null) return false;
    connect(id, pw);
    return true;
  }

  bool _retryUpdating(Pending p, String? reason) {
    if (!shouldRetryUpdate(reason, p.updTries, kLink.updateRetries))
      { return false; }
    p.updTries++;
    p.timer?.cancel();
    p.nonce = null;
    _setError(t('err_updating_wait'));
    p.timer = Timer(_updateRetryEvery, () {
      if (pending != p) return;
      p.timer = Timer(_handshakeTimeout, () => _failPending(t('err_timeout')));
      if (online) {
        _send({'t': 'connect', 'to': p.to});
      } else if (!_retryUpdating(p, 'updating')) {
        _failPending(t('err_not_connected'));
      }
    });
    return true;
  }

  void _failPending(String msg, {bool notifyPeer = true}) {
    final p = pending;
    if (p == null) return;
    p.timer?.cancel();
    pending = null;
    connectingLabel = '';
    if (notifyPeer) _send({'t': 'bye', 'to': p.to, 'reason': 'cancel'});
    _setError(msg);
  }

  /// A new phone number at the relay (only when nothing is open).
  Future<bool> renewIdentity() async {
    if (sess != null || pending != null) return false;
    me = await identities.renew();
    final old = _link;
    _link = null;
    await old?.close();
    _openLink();
    notifyListeners();
    return true;
  }

  /// Forget the saved passwords (of every device in the list and the last one typed); the list itself stays.
  Future<void> forgetSaved() async {
    for (final id in {
      ...devices.ids,
      if (settings.lastDeviceId.isNotEmpty) settings.lastDeviceId,
    }) {
      await identities.forgetPassword(id);
    }
    settings.update((s) => s.lastDeviceId = '');
  }

  /// Forget one device: its password and its place in the list.
  Future<void> forgetDevice(String id) async {
    await identities.forgetPassword(id);
    devices.remove(id);
    if (settings.lastDeviceId == id)
      { settings.update((s) => s.lastDeviceId = ''); }
  }

  @visibleForTesting
  void debugEnterSession(
    AcceptInfo info, {
    int id = 555000111,
    ui.Image? picture,
  }) {
    sess = Session(id, info);
    frame = picture;
    gestures.setMode(settings.touchMode);
    notifyListeners();
  }

  /// the person cancels while connecting
  void cancelConnect() => _failPending('');

  Future<void> _onChallenge(Map<String, dynamic> m) async {
    final p = pending;
    if (p == null ||
        m['from'] != p.to ||
        p.nonce != null ||
        m['nonce'] is! String)
      { return; }
    p.nonce = m['nonce'] as String;
    try {
      final mac = hmacHex(p.pw!, p.nonce!);
      if (pending != p) return;
      p.pw = null; // the password is never kept
      _send({'t': 'auth', 'to': p.to, 'mac': mac});
      connectingLabel = t('waiting_accept');
      notifyListeners();
    } catch (_) {
      _failPending(t('err_rejected'));
    }
  }

  void _onAccept(Map<String, dynamic> m) {
    final p = pending;
    if (p == null || m['from'] != p.to) return;
    p.timer?.cancel();
    pending = null;
    connectingLabel = '';
    // caps: fa = we acknowledge pictures (flow control), aq = we understand the automatic quality drop. No h264 / voice / files yet.
    // `aq` only if the person wants the PC to lower the quality by itself on a slow line (Settings); it is told once, here
    _send({
      't': 'hello',
      'to': p.to,
      'name': t('device_name'),
      'caps': {'fa': true, 'aq': settings.autoQuality},
    });
    final info = parseAccept(m);
    devices.touch(p.to.toString(), info.name);
    _startSession(p.to, info, resumed: false);
  }

  void _onBye(Map<String, dynamic> m) {
    final p = pending;
    if (p != null && m['from'] == p.to) {
      // the relay sends our own bye back to us as well: do not let it kill a connection we started right after ending
      final ended = _endedAt[p.to];
      if (m['reason'] == 'closed' &&
          ended != null &&
          DateTime.now().difference(ended) < const Duration(seconds: 3))
        { return; }
      _failPending(t('err_rejected'), notifyPeer: false);
      return;
    }
    final s = sess;
    if (s != null && m['from'] == s.id) {
      final r = m['reason'];
      _endSession(
        r == 'restarted'
            ? t('ended_restarted')
            : r == 'replaced'
            ? t('ended_replaced')
            : r == 'timeout'
            ? t('ended_timeout')
            : t('ended_peer'),
        notify: false,
      );
    }
  }

  void _setError(String msg) {
    error = msg;
    notifyListeners();
  }

  // ---------------------------------------------------------------- session
  void _startSession(int id, AcceptInfo info, {required bool resumed}) {
    final s = Session(id, info);
    sess = s;
    linkDown = false;
    _lastMM = null;
    error = '';
    _saveSess();
    gestures.setMode(settings.touchMode); // also lets go of anything held
    gestures.setCursor(0.5, 0.5);
    gestures.resetView();
    _fitPending = settings.fit == 'original';
    _clipWas = settings.clipboardSync;
    unawaited(_clipBaseline()); // what is on the phone clipboard when the session opens is not sent (only what is copied after)
    _updateClipTimer();
    if (!resumed) _notice(Notice(info.name.isNotEmpty ? info.name : fmtId(id)));
    _sendCfg();
    _send({'t': 'ctrl', 'to': id, 'op': 'refresh'});
    notifyListeners();
  }

  /// The screen widget says where the picture sits and how big its area is (they change with rotation and the keyboard).
  ui.Rect Function() pictureBox = () => const ui.Rect.fromLTWH(0, 0, 1, 1);
  ui.Rect Function() viewportBox = () => const ui.Rect.fromLTWH(0, 0, 1, 1);

  void _saveSess() {
    final s = sess;
    if (s == null) return;
    unawaited(
      prefs.setString(
        'sess',
        jsonEncode({
          'id': s.id,
          'control': s.info.control,
          'files': s.info.files,
          'name': s.info.name,
          'monitor': s.info.monitor,
          'screens': s.info.screens.map((e) => e.toJson()).toList(),
        }),
      ),
    );
  }

  // The OS may have killed the app while it was in the background: the relay still has the session.
  void _tryResume(List<int> live) {
    if (!settings.resumeSession) return;
    Map<String, dynamic>? o;
    try {
      final raw = prefs.getString('sess');
      o = raw == null ? null : jsonDecode(raw) as Map<String, dynamic>;
    } catch (_) {
      o = null;
    }
    if (o == null) return;
    final id = o['id'] is num ? (o['id'] as num).toInt() : -1;
    if (!live.contains(id)) {
      unawaited(prefs.remove('sess'));
      return;
    }
    final info = parseAccept({
      'perms': {'control': o['control'], 'files': o['files']},
      'screens': o['screens'],
      'name': o['name'],
    });
    _startSession(id, info, resumed: true);
  }

  /// The person ends it ([notify]: tell the other PC) or the other side did.
  void endSession({bool notify = true}) =>
      _endSession('', notify: notify, byMe: true);

  void _endSession(String msg, {bool notify = true, bool byMe = false}) {
    final s = sess;
    if (s == null) return;
    files.cancelAll(notify: notify);
    if (notify) {
      _releaseAll(sendRelease: true);
      // "lock the PC when I end the session": asked BEFORE the bye, only for a session the person ends himself and only with
      // control. The PC does it only if its owner allowed that on his side (Settings there, off by default); otherwise it ignores it.
      if (byMe && settings.lockOnEnd && s.info.control) {
        _send({'t': 'ctrl', 'to': s.id, 'op': 'lock'});
      }
      _send({'t': 'bye', 'to': s.id, 'reason': 'closed'});
      _endedAt[s.id] = DateTime.now();
    } else {
      sess = null;
      _releaseAll(sendRelease: false);
    }
    sess = null;
    linkDown = false;
    _downTimer?.cancel();
    _moveTimer?.cancel();
    _pendingMove = null;
    _pendingWheel = null;
    _updateClipTimer();
    unawaited(prefs.remove('sess'));
    frame?.dispose();
    frame = null;
    if (byMe) {
      error = '';
    } else {
      error = msg;
    }
    notifyListeners();
  }

  String _sentQuality = '';
  String _qualityKey() {
    final q = settings.qualityNumbers;
    return '${q.fps}/${q.quality}/${q.scale}';
  }

  void _sendCfg([int? fps]) {
    final s = sess;
    if (s == null) return;
    final q = settings.qualityNumbers;
    _sentQuality = _qualityKey();
    // `monitor` only after the person picked a screen: the host keeps ONE capture monitor shared by every viewer
    // (last writer wins), so a phone that never chose one must not move it
    _send({
      't': 'ctrl',
      'to': s.id,
      'op': 'cfg',
      if (s.monitor != null) 'monitor': s.monitor,
      'fps': fps ?? q.fps,
      'quality': q.quality,
      'scale': q.scale,
    });
  }

  void refresh() {
    final s = sess;
    if (s != null) _send({'t': 'ctrl', 'to': s.id, 'op': 'refresh'});
  }

  // ---- link state
  void _onLinkDown() {
    if (linkDown || sess == null) return;
    linkDown = true;
    files.cancelAll(notify: false); // a piece lost in a dead socket would corrupt the file
    _updateClipTimer();
    notifyListeners();
    _downTimer?.cancel();
    _downTimer = Timer(
      Duration(seconds: kLink.linkLostEndsAfterSec),
      () => _endSession(t('err_conn_lost'), notify: false),
    );
  }

  void _onLinkRestored() {
    _downTimer?.cancel();
    if (!linkDown) return;
    linkDown = false;
    _updateClipTimer();
    notifyListeners();
    _notice(Notice(t('link_back')));
    if (!inBackground) {
      _sendCfg();
      refresh();
    } else {
      _sendCfg(kLink.backgroundFps);
    }
  }

  void _onPeer(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id) return;
    final down = m['state'] == 'down';
    if (down == s.peerDown) return;
    s.peerDown = down;
    if (down) files.cancelAll(notify: false);
    notifyListeners();
    if (!down) {
      _sendCfg(inBackground ? kLink.backgroundFps : null);
      if (!inBackground) refresh();
    }
  }

  // The host's input desktop changed, a secure-desktop grant came or went, or a Ctrl+Alt+Del request finished.
  void _onDesk(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id) return;
    final st = '${m['state']}';
    switch (st) {
      case 'sas_ok':
        _notice(Notice(t('sas_done')));
        return;
      case 'sas_fail':
        final k = 'sas_fail_${m['code']}';
        _notice(
          Notice(
            t(kAr.containsKey(k) ? k : 'sas_unavailable'),
            error: true,
            seconds: 5,
          ),
        );
        return;
      case 'sas_unavailable':
        _notice(Notice(t('sas_unavailable'), error: true, seconds: 5));
        return;
      case 'secure_granted':
        s.secure = s.info.control;
        _notice(Notice(t('secure_granted_viewer'), seconds: 5));
        notifyListeners();
        return;
      case 'secure_denied':
        _notice(Notice(t('secure_denied_viewer'), error: true, seconds: 5));
        return;
      case 'helper_down':
        s.secure = false;
        s.protectedDesk = false;
        _notice(Notice(t('secure_down_viewer'), error: true, seconds: 5));
        notifyListeners();
        refresh();
        return;
      case 'secure':
        s.protectedDesk = !s.secure; // with the grant the PC sends its secure desktop and it is shown like any other
      case 'protected':
        s.protectedDesk = true;
      case 'user':
        s.protectedDesk = false;
      default:
        return;
    }
    notifyListeners();
    refresh(); // a fresh picture of the new desktop
  }

  /// The app left / came back to the front.
  void setBackground(bool bg) {
    if (inBackground == bg) return;
    inBackground = bg;
    final s = sess;
    if (bg) {
      if (s != null) {
        _releaseAll(
          sendRelease: true,
        ); // nothing may stay pressed on the host while the phone is away
        _sendCfg(kLink.backgroundFps); // and nobody needs a full frame rate
        s.latest = null;
      }
    } else {
      _link?.reconnectNow();
      if (s != null && linkOpen) {
        _sendCfg();
        refresh();
        _link?.probe();
      }
    }
    _updateClipTimer();
    notifyListeners();
  }

  // ---------------------------------------------------------------- picture
  bool _warnedFrame = false;
  void _onVideo(Session s, Uint8List buf) {
    if (inBackground) return; // nobody is looking: do not decode
    s.latest = buf; // latest wins: older undecoded frames are dropped
    if (!s.decoding) unawaited(_pump(s));
  }

  Future<void> _pump(Session s) async {
    s.decoding = true;
    try {
      while (s.latest != null) {
        final buf = s.latest!;
        s.latest = null;
        if (!frameSizeOk(jpegSize(buf, 5))) {
          if (!_warnedFrame) {
            _warnedFrame = true;
            _notice(Notice(t('err_frame'), error: true));
          }
          continue;
        }
        ui.Image img;
        try {
          img = await _decoder(Uint8List.sublistView(buf, 5));
        } catch (_) {
          continue;
        }
        if (sess != s || _disposed) {
          img.dispose();
          break;
        }
        final old = frame;
        frame = img;
        frameCount++;
        s.frames++;
        notifyListeners();
        // the old image may still be painted this frame: free it after
        if (old != null) scheduleMicrotask(old.dispose);
      }
    } finally {
      s.decoding = false;
    }
  }

  // ---------------------------------------------------------------- touch -> mouse
  void _sendIn(Map<String, Object?> o) {
    _lastInputAt = DateTime.now();
    final s = sess;
    if (s != null && s.info.control) _send({'t': 'input', 'to': s.id, ...o});
  }

  Map<String, Object?>? _pendingMove;
  ({int dx, int dy})? _pendingWheel;
  Timer? _moveTimer;

  void _flushMotion() {
    _moveTimer = null;
    final mv = _pendingMove;
    if (mv != null) {
      _lastMM = mv;
      _sendIn({'k': 'mm', ...mv});
      _pendingMove = null;
    }
    final w = _pendingWheel;
    if (w != null) {
      _pendingWheel = null;
      var dx = w.dx, dy = w.dy;
      for (var i = 0; i < 4 && (dx != 0 || dy != 0); i++) {
        // the host clamps each message to +-2400
        final cx = dx.clamp(-2400, 2400), cy = dy.clamp(-2400, 2400);
        _sendIn({'k': 'wh', 'dx': cx, 'dy': cy});
        dx -= cx;
        dy -= cy;
      }
    }
  }

  void _schedule() =>
      _moveTimer ??= Timer(const Duration(milliseconds: 16), _flushMotion);

  /// events out of the gesture engine (also public so a test or the UI can feed it)
  final _gestureListeners = <void Function(GestureEvent)>[];
  void listenGestures(void Function(GestureEvent) f) =>
      _gestureListeners.add(f);

  void _onGesture(GestureEvent e) {
    for (final f in _gestureListeners) {
      f(e);
    }
    if (e is ViewEv) {
      notifyListeners();
      return;
    }
    if (!canControl) return;
    switch (e) {
      case Move():
        _pendingMove = {'x': e.x, 'y': e.y};
        notifyListeners(); // the pointer overlay follows
        _schedule();
      case Down():
        _flushMotion();
        _sendIn({'k': 'md', 'b': e.b});
      case Up():
        _flushMotion();
        _sendIn({'k': 'mu', 'b': e.b});
      case Wheel():
        final w = _pendingWheel;
        _pendingWheel = (dx: (w?.dx ?? 0) + e.dx, dy: (w?.dy ?? 0) + e.dy);
        _schedule();
      case Release():
        _flushMotion();
        final s = sess;
        if (s != null) _send({'t': 'ctrl', 'to': s.id, 'op': 'release'});
      case ViewEv():
        break;
    }
  }

  void _releaseAll({required bool sendRelease}) {
    _moveTimer?.cancel();
    _moveTimer = null;
    gestures.cancel(); // emits Release while the session still exists
    keys.releaseAll();
    final s = sess;
    if (sendRelease && s != null)
      { _send({'t': 'ctrl', 'to': s.id, 'op': 'release'}); }
  }

  /// The "language" button: the host presses its keyboard-language switch.
  void switchRemoteLanguage() {
    _sendIn({'k': 'lang'});
    _notice(Notice(t('lang_sent')));
  }

  void setTouchMode(TouchMode m) {
    settings.update((s) => s.directTouch = m == TouchMode.direct);
    gestures.setMode(m);
    _notice(
      Notice(t(m == TouchMode.direct ? 'mode_direct_on' : 'mode_trackpad_on')),
    );
    notifyListeners();
  }

  /// Quality button: speed -> balanced -> (custom, if it is what the person chose in Settings) -> speed
  void cycleQuality() {
    settings.update((s) {
      s.quality = switch (s.quality) {
        'speed' => 'balanced',
        'balanced' => 'speed',
        _ => 'speed',
      };
    });
    // _onSettings sends cfg + refresh
  }

  void setQuality(String q) {
    if (q != 'speed' && q != 'balanced' && q != 'custom') return;
    settings.update((s) => s.quality = q);
  }

  // ---------------------------------------------------------------- screens (monitors)
  /// The screen of the other PC that is shown (the person's choice, else the PC's own).
  int get monitor => sess?.monitor ?? sess?.info.monitor ?? 0;

  void switchMonitor(int index) {
    final s = sess;
    if (s == null || !s.info.screens.any((e) => e.index == index)) return;
    if (index == monitor && s.monitor != null) return;
    s.monitor = index;
    gestures.setCursor(0.5, 0.5);
    gestures.resetView();
    _sendCfg(inBackground ? kLink.backgroundFps : null);
    refresh();
    _notice(
      Notice(
        t('screen_switched', {
          'n': '${s.info.screens.indexWhere((e) => e.index == index) + 1}',
        }),
      ),
    );
    notifyListeners();
  }

  // ---------------------------------------------------------------- fit / original size
  /// The shown picture is zoomed in on the phone (anything but "fit").
  bool get zoomedIn => gestures.view.scale > 1.001;

  /// 1 pixel of the other screen = 1 logical pixel of the phone, centred on the pointer; or back to fit-to-screen.
  void toggleOriginalSize() {
    if (zoomedIn) {
      gestures.resetView();
      settings.update((s) => s.fit = 'fit');
    } else {
      settings.update((s) => s.fit = 'original');
      _applyOriginal();
    }
  }

  bool _fitPending = false;

  /// The screen widget calls this after it has measured the picture: a session that starts in "original size" is zoomed once.
  void applyPendingFit() {
    if (!_fitPending || sess == null || frame == null) return;
    _fitPending = false;
    _applyOriginal();
  }

  void _applyOriginal() {
    final s = sess;
    if (s == null) return;
    final base = pictureBox(), vp = viewportBox();
    final scr = s.info.screens.where((e) => e.index == monitor).firstOrNull;
    if (scr == null || scr.width <= 0 || base.width <= 0) return;
    final k =
        scr.width / base.width; // clamped by the engine to its zoom limits
    final cur = gestures.cursor;
    gestures.setView(
      k,
      vp.center.dx - cur.x * base.width * k - base.left,
      vp.center.dy - cur.y * base.height * k - base.top,
    );
  }

  // ---------------------------------------------------------------- Ctrl+Alt+Del
  /// True when it was sent. Needs the grant the person at the PC gave (see `secure_granted`).
  bool sendCtrlAltDel() {
    final s = sess;
    if (s == null || !s.info.control) return false;
    if (!s.secure) {
      _notice(Notice(t('sas_need_grant'), error: true, seconds: 6));
      return false;
    }
    _send({'t': 'ctrl', 'to': s.id, 'op': 'sas'});
    _notice(Notice(t('sas_requested')));
    return true;
  }

  // ---------------------------------------------------------------- screenshot (of the other screen, into the phone's pictures)
  Future<bool> takeScreenshot() async {
    final img = frame;
    if (img == null || sess == null) {
      _notice(Notice(t('shot_none'), error: true));
      return false;
    }
    bool ok;
    try {
      final data = await img.toByteData(format: ui.ImageByteFormat.png);
      if (data == null) throw StateError('no data');
      final d = _now();
      String two(int n) => n.toString().padLeft(2, '0');
      final name =
          'zakilink-${d.year}${two(d.month)}${two(d.day)}-${two(d.hour)}${two(d.minute)}${two(d.second)}';
      ok = await saver.savePng(
        data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes),
        name,
      );
    } catch (_) {
      ok = false;
    }
    _notice(
      Notice(
        t(ok ? 'shot_saved' : 'shot_failed'),
        error: !ok,
        seconds: ok ? 3 : 5,
      ),
    );
    return ok;
  }

  // ---------------------------------------------------------------- clipboard (text, both ways)
  Timer? _clipTimer;
  String _clipLast = '';
  bool _clipWas = false, _clipBusy = false;

  void setClipboardSync(bool on) {
    settings.update((s) => s.clipboardSync = on);
    _notice(Notice(t(on ? 'clip_sync_on' : 'clip_sync_off')));
  }

  Future<void> _clipBaseline() async {
    _clipLast = (await clipboard.readText()) ?? '';
  }

  bool get _clipWanted =>
      sess != null &&
      canControl &&
      settings.clipboardSync &&
      !inBackground &&
      !linkDown &&
      !_disposed;

  void _updateClipTimer() {
    if (_clipWanted) {
      _clipTimer ??= Timer.periodic(_clipPoll, (_) => unawaited(_clipTick()));
    } else {
      _clipTimer?.cancel();
      _clipTimer = null;
    }
  }

  /// Phone -> PC: whatever the person copied on the phone since the last look.
  Future<void> _clipTick() async {
    if (_clipBusy || !_clipWanted) return;
    _clipBusy = true;
    try {
      final s = sess;
      final text = await clipboard.readText();
      if (s == null ||
          sess != s ||
          !_clipWanted ||
          text == null ||
          text.isEmpty ||
          text == _clipLast)
        { return; }
      _clipLast = text;
      if (text.length > kLink.clipMaxChars) {
        _notice(Notice(t('clip_too_long'), error: true));
        return;
      }
      if (_lastMM != null)
        { _sendIn({
          'k': 'mm',
          ..._lastMM!,
        }); } // the PC takes a clipboard only from the viewer that drives it
      _send({'t': 'clip', 'to': s.id, 'text': text});
      _notice(Notice(t('clip_out'), seconds: 2));
    } finally {
      _clipBusy = false;
    }
  }

  /// PC -> phone.
  Future<void> _onClip(Map<String, dynamic> m) async {
    final s = sess;
    final text = m['text'];
    if (s == null ||
        m['from'] != s.id ||
        !settings.clipboardSync ||
        text is! String ||
        text.isEmpty ||
        text.length > kLink.clipMaxChars)
      { return; }
    _clipLast = text; // it came from the PC: never send it straight back
    try {
      await clipboard.writeText(text);
      _notice(Notice(t('clip_in'), seconds: 2));
    } catch (_) {
      /* the phone refused: nothing to do */
    }
  }
}
