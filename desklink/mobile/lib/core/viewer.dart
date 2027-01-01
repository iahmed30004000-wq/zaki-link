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
import 'account_gate.dart';
import 'app_update.dart';
import 'device_book.dart';
import 'file_transfer.dart';
import 'audio/audio_hub.dart';
import 'host/host_controller.dart';
import 'gestures.dart';
import 'identity_store.dart';
import 'platform_io.dart';
import 'protocol.dart';
import 'relay.dart';
import 'remote_keys.dart';
import 'notify.dart';
import 'return_token.dart';
import 'trust_token.dart';
import 'settings.dart';

/// A short message for the person (shown as a snack bar).
class Notice {
  const Notice(this.text, {this.error = false, this.seconds = 3});
  final String text;
  final bool error;
  final int seconds;
}

/// One line of the chat with the PC of this session.
class ChatMsg {
  const ChatMsg(this.text, {required this.mine, this.who = ''});
  final String text;
  final bool mine;
  final String who; // the name the PC gave (shared room: who of the people there wrote it); empty for mine
}

/// Another viewer on the same PC (more than one mouse): its name and colour from `roster`, its pointer from `cursors`.
class Peer {
  Peer(this.id, {this.name = '', this.color = const ui.Color(0xFF888888)});
  final int id;
  String name;
  ui.Color color;
  double x = 0, y = 0;
  bool shown = false; // `cursors` listed it
}

/// The host's control state (`ctl_state`), only while its «more than one mouse» switch is on.
class MvState {
  const MvState({required this.holder, required this.mode, required this.control});
  final int? holder;
  final String mode; // 'ask' (anyone who may control takes it) | 'host' (the host hands it over)
  final bool control; // this phone may hold the control
}

class Session {
  Session(this.id, this.info);
  final Map<int, Peer> peers = {};
  bool noLabels = false; // the host switched the names off
  MvState? mv; // null = the host never sent one (switch off / an old host)
  bool mvWaiting = false; // «take» was asked from a host that hands the control over itself; its answer is awaited
  final List<ChatMsg> chat = []; // this session's chat, bounded; gone when the session ends
  int chatUnread = 0;
  final int id;
  final AcceptInfo info;
  bool peerDown = false;
  bool protectedDesk = false;
  int frames = 0;
  int? monitor; // set once the person picks a screen; until then the PC's own choice stays
  bool secure = false; // the person at the PC allowed the lock screen / UAC / Ctrl+Alt+Del for this session
  bool aqOn = false; // the PC lowered the quality because the line is slow
  bool blanked = false; // the PC's screen is hidden from the room right now (the PC confirmed; it lifts it by itself when we go)
  DateTime? recSince; // the PC says it records this session (since when): the red banner shows until it says it stopped or the session ends
  bool get recording => recSince != null;
  bool restarting = false; // a restart of the PC / its app was confirmed: when it goes down the phone walks back in by itself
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
  // coming back after a restart / crash: answers the challenge with the one-time token instead of a password
  String? token;
  bool returning = false;
  Timer? retry;
  int bad = 0; // refusals of the token so far
  DateTime? until;
  // «ثق بهالجهاز»: the long-lived key this PC gave; answers the challenge instead of a password (null = a password was typed)
  TrustToken? trust;
  // the password to keep IF this connection is accepted (a wrong one is never kept); null = nothing to keep
  String? keepValue;
  // the person's choice of the «keep the password» box for this connection (null = no box was asked)
  bool? keepChoice;
  // the password came from the saved ones: if the PC refuses it, it changed
  bool fromSaved = false;
}

class ViewerController extends ChangeNotifier {
  /// The app's own update check (null in tests that do not need it).
  final UpdateService? updates;

  /// The phone as a HOST (step 9): null = this build has none (tests); the person switches it on in its own page, OFF at every start.
  final HostController? host;
  final AudioHub? audio; // the voice call and the device sound (null = this phone declines both, as before)
  ViewerController({
    required this.settings,
    required this.identities,
    required this.prefs,
    Connector? connector,
    FrameDecoder? decoder,
    this.allowInsecure = false,
    Duration? updateRetryEvery,
    Duration? returnEvery,
    Duration? handshakeTimeout,
    Duration? pasteDelay,
    DeviceBook? devices,
    this.notify = const ChannelNotifyIO(),
    this.clipboard = const SystemClipboardIO(),
    this.saver = const GalleryScreenshotSaver(),
    FileIO? fileIO,
    Duration? clipPoll,
    DateTime Function()? now,
    this.updates,
    this.host,
    this.audio,
  }) : devices = devices ?? DeviceBook(prefs),
       _clipPoll = clipPoll ?? Duration(milliseconds: kLink.clipPollMs),
       _now = now ?? DateTime.now,
       _connector = connector, // ignore: prefer_initializing_formals
       _decoder = decoder ?? decodeJpeg,
       _updateRetryEvery =
           updateRetryEvery ?? Duration(seconds: kLink.updateRetryEverySec),
       _returnFirst = returnEvery ?? Duration(seconds: kLink.returnFirstDelaySec),
       _returnEvery = returnEvery ?? Duration(seconds: kLink.returnRetryEverySec),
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
        ..doubleMs = settings.doubleMs
        ..doubleDist = settings.doubleDist
        ..tapMs = settings.tapMs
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
    hostFiles = FileTransfers(
      io: fileIO ?? const ChannelFileIO(),
      blocked: _hostFileBlocked,
      maxBytes: () => settings.fileMaxMb * 1024 * 1024,
      sendJson: (m) {
        final p = _hostPeer;
        if (p != null) _send({...m, 'to': p});
      },
      sendChunk: (tid, data) {
        final p = _hostPeer;
        if (p == null) return;
        final frame = Uint8List(9 + data.length);
        ByteData.sublistView(frame)
          ..setUint32(0, p)
          ..setUint8(4, 2)
          ..setUint32(5, tid);
        frame.setRange(9, frame.length, data);
        _link?.sendBinary(frame);
      },
      say: (text, {bool error = false, int seconds = 3}) => _notice(Notice(text, error: error, seconds: seconds)),
      touching: () => false,
    );
    if (fileIO == null) {
      // the real phone: Android's «Share -> Zaki Link» tells the app when something was shared (files are taken then, and at start)
      ChannelFileIO.listenShared();
      ChannelFileIO.onShared = _sharedHook;
    }
    // the automatic update starts only when nobody is using the phone for something else
    updates?.idle = () => sess == null && pending == null && !(host?.core.hasSession ?? false) && host?.ask == null && audio?.ringing == null && shareAsk == null && !inBackground;
    settings.addListener(_onSettings);
    final h = host;
    if (h != null) {
      h.bind(
        send: _send,
        sendBinary: (b) => _link?.sendBinary(b),
        aliasChanged: () => _send({'t': 'alias', 'alias': h.registerAlias}),
      );
      h.core.isViewerPeer = (id) => sess?.id == id || pending?.to == id;
      h.core.filesAllowed = () => settings.fileTransfer;
      _applyMvHost();
      h.core.onFile = (from, m) {
        if (from == _hostPeer) hostFiles.onMessage(m); // one viewer at a time on a phone: the transfers belong to it
      };
      h.core.onPeerDown = (id) {
        if (id == _hostPeer) hostFiles.cancelAll(notify: false); // pieces lost with the line would corrupt a file (the transfers belong to the first viewer)
      };
      h.onChatNotice = (who, text) => _notice(Notice(t('host_chat_new', {'who': who, 'text': text.length > 80 ? '${text.substring(0, 80)}…' : text}), seconds: 5));
      h.core.onEnded = (id) {
        audio?.endPeer(id);
      };
      h.core.onFilesPeerEnded = () => hostFiles.cancelAll(notify: false); // a piece lost with the viewer would corrupt the file // a viewer of ours left: its call and its sound stop with it
      // a trusted device came in with no question: the person is told which one
      h.onTrustedNotice = (id) => _notice(Notice(t('host_trusted_in', {'id': fmtId(id)}), seconds: 8));
      // somebody knocked and could not get in (sharing off / nobody answered): a short message on whatever screen is open, with what was missing
      h.onMissedNotice = (k) => _notice(Notice(t(k.why == 'off' ? 'host_missed_off' : 'host_missed_no_answer', {'id': fmtId(k.viewer)}), error: true, seconds: 8));
    }
    final a = audio;
    if (a != null) {
      a.bind(
        send: _send,
        sendBinary: (b) => _link?.sendBinary(b),
        isPeer: (id) => sess?.id == id || (host?.core.isLetIn(id) ?? false), // a stranger still knocking is not a peer
        say: (key, {bool error = false}) => _notice(Notice(t(key), error: error)),
      );
      a.addListener(notifyListeners);
    }
  }

  final AppSettings settings;
  final IdentityStore identities;
  final SharedPreferences prefs;
  final bool allowInsecure;
  final DeviceBook devices;
  final NotifyIO notify; // the system notification for a chat message while the app is away (Settings, off by default)
  final ClipboardIO clipboard;
  final ScreenshotSaver saver;
  final Duration _clipPoll;
  final DateTime Function() _now;
  final Connector? _connector;
  final FrameDecoder _decoder;
  final Duration _updateRetryEvery, _handshakeTimeout, _returnFirst, _returnEvery;
  late final RemoteKeys keys;
  late final FileTransfers files;

  /// Files of the phone AS A HOST (the other device looks at this phone): the same engine, bound to the viewer that is in.
  late final FileTransfers hostFiles;

  /// «more than one person on this phone» (Settings): the host core is told whenever one of its four values changed
  void _applyMvHost() {
    final h = host;
    if (h == null) return;
    final c = h.core;
    c.setPointers(settings.mvHostPointers); // (a no-op when it did not change)
    final changed = c.mvOn != settings.mvHost || c.mvMax != settings.mvHostMax || c.mvMode != settings.mvHostMode || c.mvLabels != settings.mvHostLabels;
    if (!changed) return;
    final was = c.mvOn;
    c.mvOn = settings.mvHost;
    c.mvMax = settings.mvHostMax;
    c.mvMode = settings.mvHostMode;
    c.mvLabels = settings.mvHostLabels;
    c.mvApply(was: was);
  }

  int? get _hostPeer {
    final h = host;
    if (h == null) return null;
    for (final s in h.core.sessions) {
      return s.id;
    }
    return null;
  }

  String? _hostFileBlocked() {
    final p = _hostPeer;
    if (!settings.fileTransfer) return 'file_off';
    if (p == null) return 'file_no_session';
    if (!online) return 'file_link_down'; // the phone's own line to the relay
    final s = host!.core.sessions.first;
    if (!s.files) return 'host_files_reopen'; // the switch was off when this viewer came in
    if (linkDown || s.peerDown) return 'file_link_down';
    return null;
  }

  /// Files other apps shared to this one («Share -> Zaki Link»): offered to the device this phone is connected to (as a viewer, or as a
  /// host when that device is looking at this phone). With no session, or when files cannot move now, they are let go and the person is
  /// told why: nothing waits behind the scenes. The other side still has to accept each one.
  Future<void> takeShared() async {
    if (_disposed) return;
    final list = await files.io.takeShared();
    if (list.isEmpty) return;
    final FileTransfers? target = sess != null ? files : (_hostPeer != null ? hostFiles : null);
    final why = target == null ? 'share_no_session' : (shareAsk != null ? 'share_busy' : target.blocked());
    if (why != null) {
      _releaseAll2(list);
      _notice(Notice(t(why), error: true, seconds: 5));
      return;
    }
    // any app can hand files to this one: nothing is offered to the other device until THIS phone's owner says yes (names shown)
    shareAsk = list;
    _shareTarget = target;
    notifyListeners();
  }

  void _sharedHook() => unawaited(takeShared());

  /// The files another app shared, waiting for the owner's yes (the question on screen); null = no question.
  List<PickedFile>? shareAsk;
  FileTransfers? _shareTarget;

  void _releaseAll2(List<PickedFile> list) {
    for (final f in list) {
      unawaited(f.release().catchError((_) {}));
    }
  }

  /// The owner said yes: the files are offered (the other side still has to accept each one).
  void confirmShare() {
    final list = shareAsk, target = _shareTarget;
    shareAsk = null;
    _shareTarget = null;
    if (list == null || target == null) return;
    final why = target.blocked();
    if (why != null) {
      _releaseAll2(list);
      _notice(Notice(t(why), error: true, seconds: 5));
    } else {
      final n = target.offerFiles(list);
      if (n > 0) _notice(Notice(t('share_offered', {'n': '$n'}), seconds: 4));
    }
    notifyListeners();
  }

  /// The owner said no: the files are let go.
  void cancelShare() {
    final list = shareAsk;
    shareAsk = null;
    _shareTarget = null;
    if (list != null) _releaseAll2(list);
    notifyListeners();
  }

  /// Why files cannot move between this phone (as a host) and the viewer right now, or null.
  String? get hostFilesBlockedReason => _hostFileBlocked();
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
  int _pongs = 0; // answers to our pings (told apart from an old relay that never answers a user-name lookup)
  final Map<String, _Lookup> _lookups = {}; // user name -> the connect waiting for the relay's answer
  String error = '';
  ui.Image? frame;
  int frameCount = 0;
  Timer? _downTimer;
  Timer? _opTimer; // waiting for an answer to restart / hide-screen from a PC that did not say it knows them (caps.rc)
  final Map<int, DateTime> _endedAt =
      {}; // peers we said bye to: the relay echoes that bye to us too
  Map<String, Object?>? _lastMM;
  String _serverInUse = '';
  final Map<int, TrustToken> _trust = {}; // «ثق بهالجهاز»: one long-lived key per PC that gave one (secure store); empty = none
  ReturnToken? _ret; // what the PC gave us to come back with (secure store); null = none

  final _notices = StreamController<Notice>.broadcast();
  Stream<Notice> get notices => _notices.stream;
  void _notice(Notice n) {
    if (!_notices.isClosed) _notices.add(n);
  }

  // ---------------------------------------------------------------- chat (the same as the Windows side's chat panel)
  static const int kChatMax = 300, kChatTextMax = 2000, kChatWhoMax = 40, kChatNotifyTextMax = 100;
  bool chatOpen = false; // the chat sheet is on screen: what arrives is read at once
  List<ChatMsg> get chat => sess?.chat ?? const [];
  int get chatUnread => sess?.chatUnread ?? 0;
  bool get chatCanSend => sess != null && !linkDown && !sess!.peerDown;

  void setChatOpen(bool on) {
    chatOpen = on;
    if (on && (sess?.chatUnread ?? 0) > 0) {
      sess!.chatUnread = 0;
      unawaited(notify.cancel());
      notifyListeners();
    }
  }

  /// The Settings switch for the system notification. Switching it ON is the one place Android's permission is asked for; a "no"
  /// leaves it off and says so. False = it is off now.
  Future<bool> setChatNotify(bool on) async {
    if (!on) {
      settings.update((x) => x.chatNotify = false);
      unawaited(notify.cancel());
      return false;
    }
    final ok = await notify.ensurePermission();
    settings.update((x) => x.chatNotify = ok);
    if (!ok) _notice(Notice(t('s_notify_denied'), error: true, seconds: 6));
    return ok;
  }

  void _addChat(Session s, ChatMsg m) {
    s.chat.add(m);
    if (s.chat.length > kChatMax) s.chat.removeAt(0);
  }

  /// Send a line to the PC (and show it). Blank lines and a dead line send nothing.
  bool sendChat(String text) {
    final s = sess;
    final line = text.trim();
    if (s == null || line.isEmpty || !chatCanSend) return false;
    final out = line.length > kChatTextMax ? line.substring(0, kChatTextMax) : line;
    _send({'t': 'chat', 'to': s.id, 'text': out});
    _addChat(s, ChatMsg(out, mine: true));
    notifyListeners();
    return true;
  }

  void _onChat(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id) return;
    var text = '${m['text'] ?? ''}';
    if (text.length > kChatTextMax) text = text.substring(0, kChatTextMax);
    if (text.trim().isEmpty) return;
    var who = m['who'] == null ? '' : '${m['who']}';
    if (who.length > kChatWhoMax) who = who.substring(0, kChatWhoMax);
    _addChat(s, ChatMsg(text, mine: false, who: who));
    if (!chatOpen) {
      s.chatUnread++;
      final from = who.isEmpty ? (s.info.name.isEmpty ? fmtId(s.id) : s.info.name) : who;
      _notice(Notice(t('chat_notice', {'who': from, 'text': text.length > 80 ? '${text.substring(0, 80)}…' : text}), seconds: 4));
      // the app is away and the person asked for it: one system notification (the lock screen shows no text)
      if (inBackground && settings.chatNotify) {
        unawaited(notify.show(who: from, text: text.length > kChatNotifyTextMax ? '${text.substring(0, kChatNotifyTextMax)}…' : text, count: s.chatUnread));
      }
    }
    notifyListeners();
  }

  // ---------------------------------------------------------------- more than one mouse (the host's switch is on)
  static final _hex = RegExp(r'^#[0-9a-fA-F]{6}$');
  Peer _peer(Session s, int id) => s.peers.putIfAbsent(id, () => Peer(id));
  List<Peer> get others => [for (final p in sess?.peers.values ?? const <Peer>[]) if (p.shown && p.id != me.id) p];
  bool get noLabels => sess?.noLabels ?? false;

  void _onRoster(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id || m['list'] is! List) return;
    s.noLabels = m['lbl'] == false;
    for (final r in (m['list'] as List).take(16)) {
      if (r is! Map || r['id'] is! num) continue;
      final p = _peer(s, (r['id'] as num).toInt());
      p.name = '${r['name'] ?? ''}'.length > 40 ? '${r['name']}'.substring(0, 40) : '${r['name'] ?? ''}';
      final c = '${r['color'] ?? ''}';
      if (_hex.hasMatch(c)) p.color = ui.Color(0xFF000000 | int.parse(c.substring(1), radix: 16));
    }
    notifyListeners();
  }

  void _onCursors(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id || m['list'] is! List) return;
    s.noLabels = m['lbl'] == false;
    for (final p in s.peers.values) {
      p.shown = false;
    }
    for (final r in (m['list'] as List).take(16)) {
      if (r is! Map || r['id'] is! num) continue;
      final p = _peer(s, (r['id'] as num).toInt());
      p.x = ((r['x'] as num?) ?? 0).toDouble().clamp(0.0, 1.0);
      p.y = ((r['y'] as num?) ?? 0).toDouble().clamp(0.0, 1.0);
      p.shown = true;
    }
    final ctl = m['ctl'];
    if (s.mv != null && ctl is num && ctl.toInt() != s.mv!.holder) {
      s.mv = MvState(holder: ctl.toInt(), mode: s.mv!.mode, control: s.mv!.control);
    }
    notifyListeners();
  }

  void _onCtlState(Map<String, dynamic> m) {
    final s = sess;
    if (s == null || m['from'] != s.id) return;
    if (m['off'] == true) {
      s.mv = null;
      s.mvWaiting = false;
    } else {
      s.mv = MvState(
        holder: m['holder'] is num ? (m['holder'] as num).toInt() : null,
        mode: m['mode'] == 'host' ? 'host' : 'ask',
        control: m['control'] != false,
      );
      s.mvWaiting = m['asked'] == true;
    }
    notifyListeners();
  }

  /// 'take' | 'release' | 'waiting', or null when there is nothing to offer (the host never sent a state, switched it off, or this phone is watch-only).
  String? get takeMode {
    final s = sess, v = s?.mv;
    if (s == null || v == null || !v.control) return null;
    if (v.holder == me.id) return 'release';
    return s.mvWaiting ? 'waiting' : 'take';
  }

  /// Who holds the control now, for a short line in the menu.
  String? get holderName {
    final s = sess, h = s?.mv?.holder;
    if (s == null || h == null || h == me.id) return null;
    final n = s.peers[h]?.name ?? '';
    return n.isEmpty ? fmtId(h) : n;
  }

  void takeControl() {
    final s = sess;
    if (s == null || takeMode != 'take') return;
    _send({'t': 'ctrl', 'to': s.id, 'op': 'ctl_take'});
    if (s.mv!.mode == 'host') s.mvWaiting = true;
    notifyListeners();
  }

  void releaseControl() {
    final s = sess;
    if (s == null || takeMode != 'release') return;
    _send({'t': 'ctrl', 'to': s.id, 'op': 'ctl_release'});
  }

  bool get online => wsState == WsState.on;
  bool get connecting => pending != null;
  bool get canControl => sess?.info.control == true;
  bool get linkOpen => _link?.isOpen == true;

  // ---------------------------------------------------------------- life
  Future<void> start() async {
    if (_started) return;
    _started = true;
    unawaited(takeShared()); // something shared while the app was closed
    me = await identities.load();
    for (final id in await identities.trustIds()) {
      final k = TrustToken.parse(await identities.loadTrust(id));
      if (k != null && k.host == id) _trust[id] = k;
    }
    _openLink();
    // the app was closed while the other PC was restarting: carry on waiting for it
    final r = ReturnToken.parse(await identities.loadReturn());
    if (r != null) {
      if (settings.autoReturn && r.restarting && r.validAt(_now())) {
        _ret = r;
        _startReturn(null);
      } else if (!r.validAt(_now()) || !settings.autoReturn) {
        unawaited(identities.clearReturn());
      } else {
        _ret = r;
      }
    }
  }

  void _openLink() {
    _serverInUse = settings.server;
    final link = RelayLink(
      url: () => settings.server,
      register: () => {'t': 'register', 'id': me.id, 'key': me.key, if (host?.registerAlias != null) 'alias': host!.registerAlias},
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
      ..doubleMs = settings.doubleMs
      ..doubleDist = settings.doubleDist
      ..tapMs = settings.tapMs
      ..invertScroll = settings.invertScroll
      ..accel = settings.acceleration;
    if (settings.clipboardSync && !_clipWas)
      { unawaited(
        _clipBaseline(),
      ); } // switched on now: what is on the clipboard now is not sent
    _clipWas = settings.clipboardSync;
    _updateClipTimer();
    _applyMvHost();
    if (!settings.fileTransfer && files.busy) files.cancelAll();
    if (!settings.fileTransfer && hostFiles.busy) hostFiles.cancelAll(); // switched off: nothing carries on, also for the viewer of this phone // switched off: nothing carries on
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
    pending?.retry?.cancel();
    for (final w in _lookups.values) { w.timer.cancel(); }
    _lookups.clear();
    _downTimer?.cancel();
    _opTimer?.cancel();
    _moveTimer?.cancel();
    _clipTimer?.cancel();
    unawaited(_link?.close());
    frame?.dispose();
    frame = null;
    if (ChannelFileIO.onShared == _sharedHook) ChannelFileIO.onShared = null; // (a tear-off of the same method on the same object is equal)
    final pendingShare = shareAsk;
    shareAsk = null;
    if (pendingShare != null) _releaseAll2(pendingShare);
    files.dispose();
    hostFiles.dispose();
    audio?.removeListener(notifyListeners);
    audio?.dispose();
    host?.dispose();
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

  /// Why the Files entry cannot be used right now (the l10n key), or null when it can. The entry itself is always in the menu.
  String? get filesBlockedReason => _fileBlocked();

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
    if (_hostText(m)) return;
    switch (m['t']) {
      case 'registered':
        _onRegistered(m);
      case 'pong':
        _pongs++;
        _link?.pong();
      case 'peer':
        _onPeer(m);
      case 'error':
        _onServerError(m);
      case 'found':
        _onFound(m);
      case 'notfound':
        _onNotFound(m);
      case 'offline':
        final p = pending;
        if (p != null && p.returning) {
          _returnLater(p); // the PC is still down: try again in a moment
        } else {
          _failPending(t('err_offline'));
        }
      case 'challenge':
        unawaited(_onChallenge(m));
      case 'accept':
        _onAccept(m);
      case 'reject':
        final p = pending;
        if (p != null && p.returning && m['from'] == p.to) {
          _onReturnRejected(p, m['reason'] as String?);
        } else if (p != null && p.trust != null && m['from'] == p.to && m['reason'] == 'bad_password') {
          // the PC's owner revoked it (or switched trust off): the key is useless now, the person types the password
          _dropTrust(p.to);
          _failPending(t('err_trust_gone'), notifyPeer: false);
        } else if (p != null && p.fromSaved && m['from'] == p.to && m['reason'] == 'bad_password') {
          // the PC's password changed: ONLY the saved password goes (the device stays in the list); the page asks for the new one
          final id = p.to.toString();
          unawaited(identities.forgetPassword(id));
          needPasswordFor = id;
          _failPending(t('err_saved_pw_changed'), notifyPeer: false);
        } else if (p != null &&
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
      case 'ctrl':
        _onCtrl(m);
      case 'file':
        final s = sess;
        if (s != null && m['from'] == s.id) files.onMessage(m);
      case 'voice':
        audio?.onVoice(m);
      case 'audio':
        audio?.onAudioState(m);
      case 'chat':
        _onChat(m);
      case 'roster':
        _onRoster(m);
      case 'cursors':
        _onCursors(m);
      default:
        break; // hello / audio: nothing to do
    }
  }

  /// Messages for the phone-as-host: a stranger knocking, and everything a device we let in says. True = it was one of those.
  bool _hostText(Map<String, dynamic> m) {
    final h = host;
    if (h == null) return false;
    final from = m['from'] is num ? (m['from'] as num).toInt() : -1;
    switch (m['t']) {
      case 'incoming':
        h.core.onIncoming(from);
        return true;
      case 'auth':
      case 'hello':
      case 'input':
        h.core.onText(m);
        return true;
      case 'alias':
        h.onAliasAnswer(m['error'] as String?);
        return true;
      case 'registered':
        h.core.onRegistered(m['sessions'] is List ? (m['sessions'] as List).whereType<num>().map((e) => e.toInt()).toList() : <int>[]);
        h.onAliasAnswer(m['alias_error'] as String?);
        return false; // the phone's own viewer reads it too
      default:
        if (from >= 0 && h.core.owns(from)) {
          final a = audio;
          if (a != null && m['t'] == 'voice') {
            a.onVoice(m);
          } else if (a != null && m['t'] == 'ctrl' && m['op'] == 'audio') {
            unawaited(a.onSoundAsk(m));
          } else {
            h.core.onText(m);
          }
          return true;
        }
        return false;
    }
  }

  void _onBinary(Uint8List buf) {
    if (buf.length < 6) return;
    // sound (3 = the other device's, 6 = its voice): the hub drops what was not asked for. Voice also comes from a viewer of this phone.
    if (buf[4] == 3 || buf[4] == 6) {
      audio?.onBinary(buf);
      return;
    }
    // file pieces of a viewer of THIS phone (it is in and was allowed files) go to the host-side transfers
    if (buf[4] == 2) {
      final peer = ByteData.sublistView(buf).getUint32(0);
      if (host?.core.fileChunkOk(peer) ?? false) {
        hostFiles.onChunk(buf);
        return;
      }
    }
    final s = sess;
    if (s == null) return;
    final from = ByteData.sublistView(buf).getUint32(0);
    if (from != s.id) return;
    // pictures are acknowledged on arrival: the host only keeps a few on their way, so a slow line never piles up lag
    if (buf[4] == 1) {
      _send({'t': 'ctrl', 'to': s.id, 'op': 'fa', 'l': buf.length});
      _onVideo(s, buf);
    }
    if (buf[4] == 2) files.onChunk(buf);
    // kinds 4 (clipboard image) and 5 (H.264) are not used (caps say so)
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
        if ((s.restarting || settings.autoReturn) && _startReturn(s)) return;
        _endSession(t('ended_timeout'), notify: false);
        return;
      }
      _onLinkRestored();
    } else if (pending == null) {
      _tryResume(live);
    }
  }

  void _onClosed() {
    final p = pending;
    if (p != null && p.returning) {
      p.nonce = null; // the next attempt starts a new handshake
    } else if (p != null)
      { _failPending(
        t('err_not_connected'),
      ); } // a half-done handshake dies with the socket
    if (sess != null)
      { _onLinkDown(); } // an accepted session is kept by the relay for ~2 minutes
  }

  /// The relay answered «who is this user name?».
  void _onFound(Map<String, dynamic> m) {
    final alias = '${m['alias']}';
    final w = _lookups.remove(alias);
    if (w == null) return;
    w.timer.cancel();
    connectingLabel = '';
    final id = m['id'];
    if (id is! int || !validRelayId(id)) return _setError(t('err_unknown_user'));
    if (m['online'] != true) return _setError(t('err_offline'));
    connect('$id', w.password, keepPw: w.keepPw);
  }

  void _onNotFound(Map<String, dynamic> m) {
    final key = normalizeAlias('${m['alias']}') ?? '${m['alias']}';
    final w = _lookups.remove(key);
    if (w == null) return;
    w.timer.cancel();
    connectingLabel = '';
    _setError(t('err_unknown_user'));
  }

  void _onServerError(Map<String, dynamic> m) {
    final code = m['code'];
    if (code == 'id_taken') {
      identities.replace().then((i) {
        me = i;
        _send({'t': 'register', 'id': me.id, 'key': me.key});
      });
    } else if (code == 'rate_limited') {
      if (_lookups.isNotEmpty) {
        // a user-name lookup was refused (too many): say that, never «old relay»
        for (final w in _lookups.values) {
          w.timer.cancel();
        }
        _lookups.clear();
        connectingLabel = '';
        _setError(t('err_rate'));
      } else {
        _failPending(t('err_rate'));
      }
    } else if (code == 'no_session') {
      final to = m['to'] is num ? (m['to'] as num).toInt() : -1;
      if (sess != null && to == sess!.id) {
        _endSession(t('ended_lost'), notify: false);
      } else if (pending != null && to == pending!.to) {
        if (pending!.returning) {
          _returnLater(pending!);
        } else {
          _failPending(t('err_timeout'), notifyPeer: false);
        }
      }
    }
  }

  // ---------------------------------------------------------------- connect / handshake
  /// [idText]: what the person typed: a number (digits and spaces), a user name, or a name + password pasted from the other
  /// device's «copy» button; [pwRaw]: the password as typed. [keepPw]: the person's choice of «keep this device's password» (the connect page's
  /// box): it is kept only once the PC ACCEPTED it, so a wrong one never replaces a good one; null = the old setting decides.
  /// [fromSaved]: the password was taken from the saved ones (a refusal then means it changed).
  void connect(String idText, String pwRaw, {bool? keepPw, bool fromSaved = false}) {
    _setError('');
    final target = parseTarget(idText);
    if (target == null) {
      // digits only: the old message about the 9 digits; anything else: a number or a name
      return _setError(t(RegExp(r'^[\d\s]*$').hasMatch(idText) ? 'err_invalid_id' : 'err_invalid_target'));
    }
    if (target.kind == 'creds') pwRaw = target.password!; // a pasted password is the one meant
    if (target.alias != null) {
      // a user name: ask the relay which number it is, then connect to that number as usual
      final alias = target.alias!;
      if (!online) return _setError(t('err_not_connected'));
      if (pending != null || sess != null || _lookups.containsKey(alias)) return;
      _lookups[alias] = _Lookup(pwRaw, Timer(const Duration(seconds: 8), () {
        if (_lookups.remove(alias) == null) return;
        // no answer: ask the relay something every version answers. An answer to that but not to the name = an OLD relay.
        final before = _pongs;
        _send({'t': 'ping'});
        Timer(const Duration(seconds: 3), () {
          if (pending != null || _lookups.isNotEmpty) return; // the person has started something else meanwhile
          connectingLabel = '';
          _setError(t(_pongs > before ? 'err_relay_old' : 'err_timeout_lookup'));
        });
      }), keepPw: keepPw);
      connectingLabel = t('connecting');
      notifyListeners();
      _send({'t': 'lookup', 'alias': alias});
      return;
    }
    final id = target.id!;
    final digits = '$id';
    final pw = normPw(pwRaw);
    final key = pw.isEmpty ? _trust[id] : null; // a PC that trusts this phone needs no password; a typed password always wins
    if (pw.isEmpty && key == null) return _setError(t('err_no_password'));
    if (id == me.id) return _setError(t('err_self'));
    if (host?.core.owns(id) ?? false) return _setError(t('err_busy')); // that device is looking at this phone right now
    if (!online) return _setError(t('err_not_connected'));
    if (pending != null || sess != null) return;
    final p = Pending(id, pw.isEmpty ? null : pw)..trust = key;
    final keep = keepPw ?? settings.rememberPassword;
    p.keepChoice = pw.isEmpty || fromSaved ? null : keepPw;
    p.keepValue = keep && pw.isNotEmpty && !fromSaved ? pw : null;
    p.fromSaved = fromSaved && pw.isNotEmpty;
    p.timer = Timer(_handshakeTimeout, () => _failPending(t(p.nonce != null ? 'err_timeout_ask' : 'err_timeout_silent')));
    pending = p;
    connectingLabel = t('connecting');
    notifyListeners();
    _send({'t': 'connect', 'to': id});
    settings.update((s) => s.lastDeviceId = digits);
  }

  /// This PC's owner trusts this phone («ثق بهالجهاز»): it opens with no password.
  bool isTrusted(int host) => _trust.containsKey(host);

  /// One tap on a device of the list: connects with its saved password. False when none is saved (the page then asks).
  Future<bool> connectSaved(String id) async {
    if (_trust.containsKey(int.tryParse(id))) {
      connect(id, '');
      return true;
    }
    final pw = await identities.passwordFor(id);
    if (pw == null) return false;
    connect(id, pw, fromSaved: true);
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
      p.timer = Timer(_handshakeTimeout, () => _failPending(t(p.nonce != null ? 'err_timeout_ask' : 'err_timeout_silent')));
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
    p.retry?.cancel();
    pending = null;
    connectingLabel = '';
    if (p.returning) _dropReturn(); // given up or cancelled: the token is not kept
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

  /// The device whose saved password was refused (it changed): the connect page asks for the new one, once.
  String? needPasswordFor;

  /// Reads and clears [needPasswordFor].
  String? takeNeedPassword() {
    final id = needPasswordFor;
    needPasswordFor = null;
    return id;
  }

  /// «Forget the password»: only the password of this device goes (the device stays, and the box is not ticked again for it).
  Future<void> forgetDevicePassword(String id) async {
    await identities.forgetPassword(id);
    devices.setKeepPassword(id, false);
    notifyListeners();
  }

  /// «Clear all»: every device, its names, its kept password and trust key. The phone's own number at the relay stays (it is not an account).
  Future<void> clearBook() async {
    final ids = {...devices.ids, ..._trust.keys.map((e) => '$e'), if (settings.lastDeviceId.isNotEmpty) settings.lastDeviceId};
    for (final id in ids) {
      await identities.forgetPassword(id);
    }
    _trust.clear();
    await identities.clearAllTrust();
    devices.clear();
    settings.update((s) => s.lastDeviceId = '');
    notifyListeners();
  }

  /// Forget one device: its password and its place in the list.
  Future<void> forgetDevice(String id) async {
    await identities.forgetPassword(id);
    final host = int.tryParse(id);
    if (host != null) {
      _trust.remove(host);
      await identities.clearTrust(host);
    }
    devices.remove(id);
    if (settings.lastDeviceId == id)
      { settings.update((s) => s.lastDeviceId = ''); }
  }

  /// «تسجيل خروج»: ends what is open and forgets everything this phone kept about other PCs: the keys they trusted it with, the
  /// saved passwords, the list of devices, the last device, the way back after a restart and the memory of the session.
  /// The phone's own number at the relay is not an account and stays.
  Future<void> logout() async {
    if (pending != null) cancelConnect();
    if (sess != null) endSession();
    final ids = {...devices.ids, ..._trust.keys.map((e) => '$e'), if (settings.lastDeviceId.isNotEmpty) settings.lastDeviceId};
    for (final id in ids) {
      await identities.forgetPassword(id);
    }
    _trust.clear();
    await identities.clearAllTrust();
    _dropReturn();
    await identities.clearReturn();
    devices.clear();
    settings.update((s) => s.lastDeviceId = '');
    await prefs.remove('sess');
    notifyListeners();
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
      final mac = hmacHex(p.trust?.macKey ?? (p.token != null ? 'RT:${p.token}' : p.pw!), p.nonce!);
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
    p.retry?.cancel();
    pending = null;
    connectingLabel = '';
    if (p.returning) {
      _dropReturn(); // used up: the PC hands out a new one right after this accept
      _notice(Notice(t('return_back')));
    }
    // caps: fa = we acknowledge pictures (flow control), aq = we understand the automatic quality drop. No h264 / voice / files yet.
    // `aq` only if the person wants the PC to lower the quality by itself on a slow line (Settings); it is told once, here
    _send({
      't': 'hello',
      'to': p.to,
      'name': t('device_name'),
      'caps': {'fa': true, 'aq': settings.autoQuality, 'rec': true, 'mv': 1},
    });
    final info = parseAccept(m);
    devices.touch(p.to.toString(), info.name);
    // the PC accepted: NOW the password the person typed is kept (when they chose to), and their choice is remembered for this device
    final kept = p.keepValue;
    if (kept != null) unawaited(identities.savePassword(p.to.toString(), kept));
    final choice = p.keepChoice;
    if (choice != null) devices.setKeepPassword(p.to.toString(), choice);
    _startSession(p.to, info, resumed: false);
  }

  void _onBye(Map<String, dynamic> m) {
    final p = pending;
    if (p != null && m['from'] == p.to) {
      // the relay sends our own bye back to us as well: do not let it kill a connection we started right after ending
      final ended = _endedAt[p.to];
      if (p.returning) return; // the old session's goodbyes (restarted / closed) are expected: keep trying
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
      // the PC was restarted (by us or by itself), or its app was: walk back in with the one-time token
      if ((s.restarting || (settings.autoReturn && (r == 'restarted' || r == 'timeout'))) && _startReturn(s)) return;
      if (r != 'restarted' && r != 'timeout') _dropReturn(); // the other side ended it on purpose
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
    gestures.setDragMode(false);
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
      // the app was away too long for the relay to keep the session: a PC that trusts this phone lets it straight back in
      if (_trust.containsKey(id) && online && pending == null && sess == null) connect('$id', '');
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
    audio?.endPeer(s.id);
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
    unawaited(this.notify.cancel());
    frame?.dispose();
    frame = null;
    if (byMe) {
      error = '';
      _dropReturn(); // the person left on purpose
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
    sess?.blanked = false;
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
    if (down) s.blanked = false; // the PC lifts it the moment we are gone
    if (down) files.cancelAll(notify: false);
    if (down && s.restarting && _startReturn(s)) return;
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
    if (bg) { updates?.left(); } else { updates?.opened(); } // opened again: a postponed question about a new version is asked again after a while away, and the hourly look runs
    if (bg) audio?.onBackground(); // a live call goes on (voice service); a ring or a question still waiting ends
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
      unawaited(notify.cancel()); // back in the app: the notification has done its job
      unawaited(takeShared());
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

  /// Drag mode (the «السحب» entry of the menu): one finger drags what is under the pointer. Off at the start of every session.
  bool get dragMode => gestures.dragMode;
  void toggleDragMode() {
    final on = !gestures.dragMode;
    gestures.setDragMode(on);
    _notice(Notice(t(on ? 'drag_on_notice' : 'drag_off_notice'), seconds: on ? 5 : 3));
    notifyListeners();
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
    if (!kQualityChoices.contains(q)) return;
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

  // ---------------------------------------------------------------- restart the other PC / its app, and come back
  /// Whether the «hide the other screen» entry is offered (the phone's own switch and control; the PC's owner has the real say).
  bool get blankAvailable => sess != null && canControl && settings.blankButton;

  /// Hide (`true`) or show (`false`) the other PC's screen for the people in front of it. The picture here is unchanged.
  /// True when the request was sent; the PC's answer (`blank_ok` / `blank_denied`) says what happened.
  bool requestBlank(bool on) {
    final s = sess;
    if (s == null || !s.info.control || !settings.blankButton) return false;
    if (on && (linkDown || s.peerDown)) {
      _notice(Notice(t('blank_denied_down'), error: true, seconds: 5));
      return false;
    }
    _send({'t': 'ctrl', 'to': s.id, 'op': 'blank', 'on': on});
    _expectAnswer(s);
    return true;
  }

  /// Whether the two restart entries are offered (the phone's own switch and control; the PC's owner has the real say, on his side).
  bool get restartAvailable => sess != null && canControl && settings.restartButtons;

  /// "Restart the PC" (Windows). [force] closes hung programs too. No countdown and no cancel button on the PC: the PC's owner
  /// decided that in advance (Settings there). True when the request was sent.
  bool requestRestart({bool force = false}) => _askRestart('restart', force);

  /// "Restart the app": ends the Zaki Link process on the PC the hard way, its watcher starts it again.
  bool requestAppRestart() => _askRestart('restart_app', false);

  bool _askRestart(String op, bool force) {
    final s = sess;
    if (s == null || !s.info.control || !settings.restartButtons) return false;
    if (linkDown || s.peerDown) {
      _notice(Notice(t('restart_denied_down'), error: true, seconds: 5));
      return false;
    }
    _send({'t': 'ctrl', 'to': s.id, 'op': op, if (op == 'restart') 'force': force});
    _notice(Notice(t('restart_asked')));
    _expectAnswer(s);
    return true;
  }

  /// A PC that did not announce `caps.rc` may be an old version that ignores these requests without a word. Wait for its answer
  /// (ok / denied / failed); if none comes, say so instead of leaving the person guessing. A PC that announced it is trusted.
  void _expectAnswer(Session s) {
    _opTimer?.cancel();
    if (s.info.rc) return;
    _opTimer = Timer(const Duration(seconds: 6), () {
      if (_disposed || sess != s) return;
      _notice(Notice(t('peer_old'), error: true, seconds: 8));
    });
  }

  void _onCtrl(Map<String, dynamic> m) {
    final s = sess, p = pending;
    final from = m['from'];
    if (const {'restart_ok', 'restart_denied', 'restart_failed', 'blank_ok', 'blank_denied', 'blank_state'}.contains(m['op']) && s != null && from == s.id) {
      _opTimer?.cancel(); // it answered: it is a version that knows these
    }
    switch (m['op']) {
      case 'ctl_state':
        _onCtlState(m);
      case 'owner_busy':
        // the person at that PC is moving their own mouse: this pointer waits until they stop (the PC says it at most every 10 s)
        if (s != null && from == s.id) _notice(Notice(t('owner_busy'), seconds: 4));
      case 'ctl_denied':
        if (s != null && from == s.id) {
          s.mvWaiting = false;
          _notice(Notice(t(m['reason'] == 'view_only' ? 'mv_denied_view_only' : 'mv_denied_off'), error: true));
          notifyListeners();
        }
      case 'return':
        if (s != null && from == s.id) _onReturnOffer(s, m);
      case 'trust':
        if (s != null && from == s.id) _onTrustOffer(s, m);
      case 'rec':
        // The PC records this session (its owner switched it on) and says so; it only does so because we announced that we show this.
        // `ago` = how long it has been recording, so the timer is right for a viewer that joined or came back later.
        if (s != null && from == s.id) {
          if (m['on'] == true) {
            final ago = m['ago'];
            final ms = ago is num && ago.isFinite ? ago.clamp(0, 7 * 24 * 3600 * 1000).toInt() : 0;
            final first = !s.recording;
            s.recSince = _now().subtract(Duration(milliseconds: ms));
            if (first) _notice(Notice(t('rec_started_note'), seconds: 6));
          } else if (m['on'] == false) {
            // only an explicit «off» removes the banner: junk or a missing flag never does
            if (s.recording) _notice(Notice(t('rec_stopped_note'), seconds: 4));
            s.recSince = null;
          }
          notifyListeners();
        }
      case 'blank_ok':
        if (s != null && from == s.id) {
          s.blanked = m['on'] == true;
          _notice(Notice(t(s.blanked ? 'blank_on' : 'blank_off')));
          notifyListeners();
        }
      case 'blank_denied':
        if (s != null && from == s.id) {
          final k = 'blank_denied_${m['reason']}';
          _notice(Notice(t(kAr.containsKey(k) ? k : 'blank_denied_failed'), error: true, seconds: 6));
        }
      case 'blank_state':
        if (s != null && from == s.id && m['on'] != true) {
          s.blanked = false;
          final k = 'blank_state_${m['by']}';
          _notice(Notice(t(kAr.containsKey(k) ? k : 'blank_state_gone'), seconds: 6));
          notifyListeners();
        }
      case 'restart_ok':
        if (s != null && from == s.id) _onRestartOk(s, m);
      case 'restart_denied':
        if (s != null && from == s.id) {
          s.restarting = false;
          final k = 'restart_denied_${m['reason']}';
          _notice(Notice(t(kAr.containsKey(k) ? k : 'restart_failed'), error: true, seconds: 5));
        }
      case 'restart_failed':
        if (s != null && from == s.id) {
          s.restarting = false;
          _notice(Notice(t(m['reason'] == 'save' ? 'restart_failed_save' : 'restart_failed'), error: true, seconds: 6));
          if (_ret != null) _saveReturn(_ret!.copyWith(restarting: false));
        } else if (p != null && p.returning && from == p.to) {
          _failPending(t('restart_failed'), notifyPeer: false); // it never went down: stop waiting
        }
    }
  }

  // the PC hands this phone its token (once the session was accepted, and again with a longer window before a restart)
  void _onReturnOffer(Session s, Map<String, dynamic> m) {
    if (!settings.autoReturn || !ReturnToken.validToken(m['token'])) return;
    final until = _now().add(Duration(minutes: ReturnToken.clampMinutes(m['minutes'])));
    _saveReturn(ReturnToken(host: s.id, token: m['token'] as String, until: until, name: s.info.name, restarting: s.restarting));
  }

  // the PC's owner trusts this phone and hands it a key (only from the PC we are in a session with)
  void _onTrustOffer(Session s, Map<String, dynamic> m) {
    if (!TrustToken.validToken(m['token'])) return;
    final k = TrustToken(host: s.id, token: m['token'] as String, name: s.info.name);
    _trust[s.id] = k;
    unawaited(identities.saveTrust(s.id, k.toJson()));
    notifyListeners();
  }

  void _dropTrust(int host) {
    if (_trust.remove(host) == null) return;
    unawaited(identities.clearTrust(host));
    notifyListeners();
  }

  void _saveReturn(ReturnToken r) {
    _ret = r;
    unawaited(identities.saveReturn(r.toJson()));
  }

  void _dropReturn() {
    if (_ret == null) return;
    _ret = null;
    unawaited(identities.clearReturn());
  }

  void _onRestartOk(Session s, Map<String, dynamic> m) {
    final app = m['what'] == 'app';
    final r = _ret;
    if (r == null || r.host != s.id || !r.validAt(_now())) {
      _notice(Notice(t('restart_ok_notoken'), error: true, seconds: 7));
      return;
    }
    s.restarting = true;
    _saveReturn(r.copyWith(until: _now().add(Duration(minutes: ReturnToken.clampMinutes(m['minutes']))), restarting: true, name: s.info.name));
    _notice(Notice(t(app ? 'restart_ok_app' : 'restart_ok_pc'), seconds: 6));
    if (m['autostart'] == false) _notice(Notice(t('restart_no_autostart'), error: true, seconds: 8));
    notifyListeners();
  }

  /// The other PC went down (it restarted, or its app did): end the session on this side without a goodbye and keep asking to
  /// come back, answering its challenge with the token, until the window ends. [s] is null when the app itself was reopened.
  bool _startReturn(Session? s) {
    final r = _ret;
    if (r == null || !r.validAt(_now()) || (s != null && r.host != s.id) || pending != null) return false;
    if (s != null) _endSession('', notify: false);
    final p = Pending(r.host, null)
      ..token = r.token
      ..returning = true
      ..until = r.until;
    pending = p;
    connectingLabel = t('return_waiting');
    notifyListeners();
    _returnLater(p, first: true);
    return true;
  }

  void _returnLater(Pending p, {bool first = false}) {
    if (pending != p) return;
    p.timer?.cancel();
    p.nonce = null;
    p.retry?.cancel();
    p.retry = Timer(first ? _returnFirst : _returnEvery, () => _returnAttempt(p));
  }

  void _returnAttempt(Pending p) {
    if (pending != p || _disposed) return;
    if (!(p.until?.isAfter(_now()) ?? false)) return _failPending(t('return_expired'), notifyPeer: false);
    if (!online) return _returnLater(p);
    p.nonce = null;
    p.timer?.cancel();
    p.timer = Timer(_handshakeTimeout, () => _returnLater(p));
    _send({'t': 'connect', 'to': p.to});
  }

  void _onReturnRejected(Pending p, String? reason) {
    if (reason == 'denied') return _failPending(t('err_denied'), notifyPeer: false);
    if (reason == 'bad_password' && ++p.bad >= kLink.returnBadMax) {
      return _failPending(t('return_refused'), notifyPeer: false);
    }
    _returnLater(p); // busy / locked / updating / the PC still shutting down: again in a moment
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

  // ---------------------------------------------------------------- screenshot (of the other screen: into the phone's pictures, or onto its clipboard)
  Future<bool> takeScreenshot() => _screenshot(copy: false);

  /// The same picture, put on the phone's clipboard as an image instead of being saved (a button of its own beside the save one).
  Future<bool> copyScreenshot() => _screenshot(copy: true);

  Future<bool> _screenshot({required bool copy}) async {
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
      final png = data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
      ok = copy ? await saver.copyPng(png, name) : await saver.savePng(png, name);
    } catch (_) {
      ok = false;
    }
    _notice(
      Notice(
        t(ok ? (copy ? 'shot_copied' : 'shot_saved') : (copy ? 'shot_copy_failed' : 'shot_failed')),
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

/// A connect by user name that waits for the relay to say which number the name is.
class _Lookup {
  _Lookup(this.password, this.timer, {this.keepPw});
  final String password;
  final Timer timer;
  final bool? keepPw;
}
