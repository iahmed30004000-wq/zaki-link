// The phone as a HOST, as the app sees it: the switch (OFF at every start of the app), the phone's own number / user name / password, the
// question «let this device in?» and the sessions. All the protocol is in host_core.dart; Android is behind [HostDevice].
//
// Rules that hold here (and are tested): nothing is open until the person switched it on AND answered Android's own «start recording»
// question; nobody gets in without the password AND a tap on «allow» on this screen, every time (no «always allow»); the question times
// out as «no»; closing the switch ends every session at once.
import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';

import '../account_gate.dart';
import '../identity_store.dart';
import 'host_core.dart';
import 'host_platform.dart';

/// no 0 / O / 1 / I / L: a password read aloud or typed from a screen is never mistaken
const String kHostPasswordChars = 'ABCDEFGHJKMNPQRSTUVWXYZ23456789';
const int kHostPasswordLength = 12; // 31^12 is about 60 bits: guessing it from what the relay sees is out of reach
const int kHostAskSeconds = 60;
const int kHostMissedKeep = 5;
const int kHostChatKeep = 200;
const int kHostFlushMs = 100; // how often a pointer move that was held back by the rate limit is sent (a little more than the limit itself)

/// One line of the chat with whoever is looking at this phone.
class HostChatLine {
  const HostChatLine(this.mine, this.who, this.text, this.at);
  final bool mine;
  final String who;
  final String text;
  final DateTime at;
}

/// A request that could not get in. [why]: `off` (sharing was switched off) · `no_answer` (nobody answered the question in time).
class MissedKnock {
  const MissedKnock(this.viewer, this.at, this.why);
  final int viewer;
  final DateTime at;
  final String why;
}

String newHostPassword([Random? rnd]) {
  final r = rnd ?? Random.secure();
  return List<String>.generate(kHostPasswordLength, (_) => kHostPasswordChars[r.nextInt(kHostPasswordChars.length)]).join();
}

class HostController extends ChangeNotifier {
  HostController({required this.device, required this.identities, DateTime Function()? now, Random? rnd})
    : _now = now ?? DateTime.now,
      _rnd = rnd ?? Random.secure() {
    core = HostCore(
      send: (m) => _send?.call(m),
      sendBinary: (b) => _sendBinary?.call(b),
      platform: device,
      consent: _consent,
      now: () => _now().millisecondsSinceEpoch,
    )
      ..onChanged = _onCoreChanged
      ..onMissed = _onMissed
      ..onTrustChanged = _saveTrust
      ..onChat = _onChatIn
      ..onTrustedIn = (v) => onTrustedNotice?.call(v);
    core.onPointers = (list) => unawaited(device.pointers(list));
    device.onFrame = core.onFrame;
    device.onStopped = _onCaptureStopped;
  }

  final HostDevice device;
  final IdentityStore identities;
  final DateTime Function() _now;
  final Random _rnd;
  late final HostCore core;

  void Function(Map<String, Object?>)? _send;
  void Function(Uint8List)? _sendBinary;
  void Function()? _aliasChanged;

  /// Requests that could not get in (newest first, at most [kHostMissedKeep]): who knocked (the number only), when, and what was missing.
  final List<MissedKnock> missed = [];

  /// told once per request, for a short message on whatever screen is open
  void Function(MissedKnock k)? onMissedNotice;

  void _onMissed(int viewer, String why) {
    final k = MissedKnock(viewer, _now(), why);
    // one entry per viewer; a repeat within a minute updates the entry silently (no new notice, no flood)
    final i = missed.indexWhere((m) => m.viewer == viewer);
    final repeat = i >= 0 && missed[i].why == why && k.at.difference(missed[i].at).inSeconds < 60;
    if (i >= 0) missed.removeAt(i);
    missed.insert(0, k);
    if (repeat) {
      _changed();
      return;
    }
    if (missed.length > kHostMissedKeep) missed.removeRange(kHostMissedKeep, missed.length);
    onMissedNotice?.call(k);
    _changed();
  }

  void clearMissed() {
    if (missed.isEmpty) return;
    missed.clear();
    _changed();
  }

  String password = '';
  String alias = '';
  bool on = false;
  bool starting = false;

  /// an l10n key for what went wrong last (shown on the host page), or null
  String? error;

  /// the question on the screen now, or null
  HostAsk? ask;
  DateTime? _askAt;
  Completer<HostGrant>? _answer;
  Timer? _timer;
  Timer? _flushTimer;
  int _tickN = 0;
  int _diagTick = 0;
  int _aliasTries = 0;
  bool _disposed = false;

  /// the viewer wires the relay in
  void bind({
    required void Function(Map<String, Object?>) send,
    required void Function(Uint8List) sendBinary,
    required void Function() aliasChanged,
  }) {
    _send = send;
    _sendBinary = sendBinary;
    _aliasChanged = aliasChanged;
  }

  bool get accessibilityOn => device.controlReady;
  bool get inSession => core.hasSession;

  /// the name the relay is told at register (only while sharing: a phone that is not shared has no public name)
  String? get registerAlias => on && alias.isNotEmpty ? alias : null;

  Future<void> load() async {
    var pw = await identities.hostPassword();
    if (pw == null || !RegExp('^[$kHostPasswordChars]{$kHostPasswordLength}\$').hasMatch(pw)) {
      pw = newHostPassword(_rnd);
      await identities.saveHostPassword(pw);
    }
    password = pw;
    core.password = pw;
    var a = normalizeAlias(await identities.hostAlias());
    if (a == null) {
      a = randomAlias(_rnd);
      await identities.saveHostAlias(a);
    }
    alias = a;
    core.trust.load(await identities.hostTrust());
    _changed();
  }

  /// a trusted device came in with no question: the person is told which one (the owner of the link shows it)
  void Function(int viewer)? onTrustedNotice;

  // ---------------------------------------------------------------- chat with the viewer (both ways, only while somebody is in)
  final List<HostChatLine> chat = [];
  int chatUnread = 0;
  DateTime? _lastChatNotice;
  bool chatOpen = false; // the chat is on screen: what arrives is read at once

  /// a line arrived while the chat was not on screen: a short notice (the owner of the link shows it)
  void Function(String who, String text)? onChatNotice;

  void _onChatIn(int from, String text) {
    String who = '';
    for (final s in core.sessions) {
      if (s.id == from) who = s.name;
    }
    chat.add(HostChatLine(false, who, text, _now()));
    if (chat.length > kHostChatKeep) chat.removeRange(0, chat.length - kHostChatKeep);
    if (!chatOpen) {
      chatUnread++;
      final now = _now();
      final last = _lastChatNotice;
      if (last == null || now.difference(last).inSeconds >= 3) {
        _lastChatNotice = now; // a flood of lines is one notice per few seconds, not one each
        onChatNotice?.call(who.isNotEmpty ? who : '$from', text);
      }
    }
    _changed();
  }

  /// the person writes to everybody who is in (one viewer at a time on a phone)
  void sendChat(String raw) {
    final text = raw.trim();
    if (text.isEmpty || !core.hasSession) return;
    final out = text.length > 2000 ? text.substring(0, 2000) : text;
    for (final s in core.sessions) {
      _send?.call({'t': 'chat', 'to': s.id, 'text': out, 'who': core.deviceName});
    }
    chat.add(HostChatLine(true, '', out, _now()));
    if (chat.length > kHostChatKeep) chat.removeRange(0, chat.length - kHostChatKeep);
    _changed();
  }

  /// [notify] false: called while a screen is being built or torn down (the screen reads the new state itself)
  void setChatOpen(bool v, {bool notify = true}) {
    if (chatOpen == v) return;
    chatOpen = v;
    if (v) chatUnread = 0;
    if (notify) _changed();
  }

  void _saveTrust() => unawaited(identities.saveHostTrust(core.trust.encode()).catchError((Object _) {}));

  /// the person's tick in the question: «trust this device» (it comes back with no password and no question, until taken away)
  bool askTrust = false;
  void setAskTrust(bool v) {
    if (askTrust == v) return;
    askTrust = v;
    _changed();
  }

  /// A new password (the old one stops working at once; a session already open is not touched).
  Future<void> renewPassword() async {
    final pw = newHostPassword(_rnd);
    await identities.saveHostPassword(pw);
    password = pw;
    core.password = pw;
    _changed();
  }

  /// The person typed their own user name. Returns an l10n key on refusal.
  Future<String?> setAlias(String raw) async {
    final a = normalizeAlias(raw);
    if (a == null) return 'host_err_alias';
    alias = a;
    await identities.saveHostAlias(a);
    _aliasTries = 0;
    if (on) _aliasChanged?.call();
    _changed();
    return null;
  }

  /// The relay's answer about our name (`registered.alias_error` or `alias.error`): a taken name is replaced by a new random one.
  void onAliasAnswer(String? err) {
    if (err == null) {
      _aliasTries = 0;
      return;
    }
    if (!on) return;
    if (err == 'taken' && ++_aliasTries <= 5) {
      alias = randomAlias(_rnd);
      unawaited(identities.saveHostAlias(alias));
      _aliasChanged?.call();
      _changed();
    } else {
      error = 'host_err_alias';
      _changed();
    }
  }

  // ---------------------------------------------------------------- the switch
  /// Switches sharing on: Android asks the person «start recording the screen?». False = nothing is open (see [error]).
  Future<bool> turnOn() async {
    if (on) return true;
    if (starting) return false;
    if (password.isEmpty) await load();
    starting = true;
    error = null;
    _changed();
    try {
      device.listen();
      final ok = await device.requestCapture();
      if (!ok) {
        error = 'host_err_capture';
        return false;
      }
      await device.refresh();
      if (!device.captureOn) {
        // the recording ended while we were setting up: never open without it
        error = 'host_err_capture';
        return false;
      }
      core.enabled = true;
      core.deviceName = alias;
      on = true;
      _timer?.cancel();
      _timer = Timer.periodic(const Duration(seconds: 1), (_) => _tick());
      _flushTimer?.cancel();
      _flushTimer = Timer.periodic(const Duration(milliseconds: kHostFlushMs), (_) => core.flush());
      _aliasTries = 0;
      _aliasChanged?.call();
      return true;
    } finally {
      starting = false;
      _changed();
    }
  }

  /// Switches it off: every session ends, the screen capture stops, the phone's public name is released.
  Future<void> turnOff() async {
    final was = on;
    _answerNow(HostGrant.deny);
    core.stopAll();
    core.enabled = false;
    on = false;
    _timer?.cancel();
    _timer = null;
    _flushTimer?.cancel();
    _flushTimer = null;
    await device.stopCapture();
    device.stopFrames();
    if (was) _send?.call({'t': 'alias', 'alias': null});
    _changed();
  }

  void _onCaptureStopped() {
    // the person ended the recording from Android (the status bar), or the system did
    if (!on) return;
    error = 'host_stopped';
    unawaited(turnOff());
  }

  void endSession(int id) => core.endSession(id);

  // ---------------------------------------------------------------- the question
  Future<HostGrant> _consent(HostAsk a) {
    _answer?.complete(HostGrant.deny);
    final c = Completer<HostGrant>();
    _answer = c;
    ask = a;
    askTrust = false;
    _askAt = _now();
    unawaited(device.notificationState('ask'));
    _changed();
    return c.future;
  }

  /// The person's answer (the dialog's three buttons).
  void answer(HostGrant g) {
    final q = ask;
    if (q != null && askTrust && (g == HostGrant.view || g == HostGrant.control)) core.trustNext(q.viewer);
    askTrust = false;
    _answerNow(g);
  }

  void _answerNow(HostGrant g) {
    final c = _answer;
    _answer = null;
    ask = null;
    _askAt = null;
    if (c != null && !c.isCompleted) c.complete(g);
    unawaited(device.notificationState(core.hasSession ? 'live' : 'ready'));
    _changed();
  }

  void _tick() {
    if (!on) return;
    core.tick();
    // the numbers on the page (pictures sent) move without any event: look again every 3 seconds while somebody is looking
    if (core.hasSession && ++_diagTick % 3 == 0) _changed();
    final at = _askAt;
    if (ask != null && at != null && _now().difference(at).inSeconds >= kHostAskSeconds) _answerNow(HostGrant.noAnswer);
    // asking Android again is only needed while the accessibility service is still off (the person may be switching it on)
    if (!device.controlReady && ++_tickN % 3 == 0) {
      final before = device.controlReady;
      unawaited(device.refresh().then((_) {
        if (device.controlReady != before) _changed();
      }));
    }
  }

  void _onCoreChanged() {
    final q = ask;
    if (q != null && core.askingFor != q.viewer) {
      // the person who knocked left before an answer: the question goes away
      _answerNow(HostGrant.deny);
      return;
    }
    if (q == null) unawaited(device.notificationState(core.hasSession ? 'live' : 'ready'));
    if (!core.hasSession && (chat.isNotEmpty || chatUnread != 0)) {
      chat.clear(); // the conversation belongs to the session
      chatUnread = 0;
    }
    _changed();
  }

  /// the screen was opened again (the person may have just switched the accessibility service on)
  Future<void> refreshState() async {
    await device.refresh();
    _changed();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    _flushTimer?.cancel();
    _answer?.complete(HostGrant.deny);
    if (on) {
      core.stopAll();
      unawaited(device.stopCapture());
    }
    device.dispose();
    super.dispose();
  }
}
