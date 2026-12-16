// Sound for the phone: a voice call with the other side, and the device sound (what one device plays, heard on the other).
//
// The rules (the owner's, 15/12): new things are OFF by default and nothing opens in secret.
//  - a voice call needs the other side's yes AND ours (the same consent dance as the Windows app: VoiceCall); the microphone is opened only
//    once both said yes. Android's permission question comes just before we send or accept a request (the microphone stays shut until then);
//  - the sound of THIS phone goes to a viewer only while the person switched «share my sound» on (OFF at every start) and the viewer asked;
//  - everything stops with the session.
// Wire (unchanged, the same as the Windows app): {t:'voice', op:...}, {t:'ctrl', op:'audio', on}, {t:'audio', state:'err'},
// binary [u32 peer][u8 3|6][raw Opus, 20 ms, 48 kHz] (3 = device sound stereo, 6 = voice mono).
import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show ChangeNotifier;

import 'audio_platform.dart';
import 'voice_call.dart';

const int kAudioFrameMax = 1500; // one 20 ms Opus packet is far below this; anything bigger is not ours

class AudioHub extends ChangeNotifier {
  AudioHub({required this.device, this.ask = const Duration(seconds: 30)});

  final AudioDevice device;
  final Duration ask;

  void Function(Map<String, dynamic> m) _send = (_) {};
  void Function(Uint8List b) _sendBinary = (_) {};
  bool Function(int peer) _isPeer = (_) => false;
  void Function(String key, {bool error}) _say = (_, {bool error = false}) {};

  /// the person's «my sound may go to the one looking at me» switch (host side). OFF at every start of the app, like the sharing itself.
  bool shareSound = false;

  bool _ok = false; // this phone can encode and decode Opus
  bool get supported => _ok;
  bool muted = false;
  bool _disposed = false;

  final Map<int, VoiceCall> _calls = {};
  final Set<int> _listening = {}; // devices whose sound we play
  final Set<int> _sharing = {}; // viewers who hear this phone's sound
  Timer? _prune;

  void bind({
    required void Function(Map<String, dynamic> m) send,
    required void Function(Uint8List b) sendBinary,
    required bool Function(int peer) isPeer,
    required void Function(String key, {bool error}) say,
  }) {
    _send = send;
    _sendBinary = sendBinary;
    _isPeer = isPeer;
    _say = say;
  }

  /// Asks the phone once whether it can do Opus; with no answer the sound is simply declined, never left hanging.
  Future<void> init() async {
    device.onMic = _onMic;
    device.onDevice = _onDevice;
    device.onMicFail = _onMicFail;
    device.onCaptureFail = _onCaptureFail;
    device.listen();
    try {
      _ok = await device.supported();
    } catch (_) {
      _ok = false;
    }
    _changed();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  // ---------------------------------------------------------------- voice call
  VoiceCall _call(int peer) => _calls.putIfAbsent(peer, () => VoiceCall(send: (m) => _send({'t': 'voice', 'to': peer, ...m}), emit: (e) => _onEvent(peer, e), ask: ask));

  VoiceState stateOf(int peer) => _calls[peer]?.state ?? VoiceState.off;
  bool peerMuted(int peer) => _calls[peer]?.peerMuted ?? false;

  int? get ringing => _firstIn(VoiceState.ringing);
  int? get livePeer => _firstIn(VoiceState.on);

  int? _firstIn(VoiceState s) {
    for (final e in _calls.entries) {
      if (e.value.state == s) return e.key;
    }
    return null;
  }

  /// The call button of one device: off -> ask, asking -> cancel, ringing -> accept, on -> end.
  Future<void> toggleCall(int peer) async {
    final c = _calls[peer];
    final st = c?.state ?? VoiceState.off;
    if (st == VoiceState.on || st == VoiceState.asking) {
      c!.stop();
      return;
    }
    if (st == VoiceState.ringing) return answer(true);
    if (!_ok) return _say('voice_unsupported', error: true);
    if (_calls.values.any((x) => x.state != VoiceState.off)) return _say('voice_busy', error: true);
    if (!await device.permission()) return _say('voice_err_perm', error: true);
    // Android's question took a while: somebody else may have rung meanwhile
    if (_disposed || !_isPeer(peer) || _calls.values.any((x) => x.state != VoiceState.off)) return;
    _call(peer).request();
  }

  /// The ring window's two buttons.
  Future<void> answer(bool yes) async {
    final peer = ringing;
    if (peer == null) return;
    final c = _calls[peer]!;
    if (!yes) {
      c.reject();
      return;
    }
    if (!await device.permission()) {
      c.reject();
      _say('voice_err_perm', error: true);
      return;
    }
    c.accept(); // a call that timed out while Android's question was open is simply not ringing any more
  }

  Future<void> toggleMute() async {
    if (livePeer == null) return;
    muted = !muted;
    await device.mute(muted);
    _calls[livePeer]?.setMuted(muted);
    _changed();
  }

  void _onEvent(int peer, VoiceEvent e) {
    switch (e) {
      case VoiceEvent.start:
        unawaited(_startEngine(peer));
      case VoiceEvent.peerMute:
        if (_calls[peer]?.peerMuted == true) _say('voice_peer_muted');
      case VoiceEvent.denied:
        _say('voice_denied', error: true);
      case VoiceEvent.timeout:
        _say('voice_timeout', error: true);
      case VoiceEvent.missed:
        _say('voice_missed');
      case VoiceEvent.stopped:
        _say('voice_stopped');
      case VoiceEvent.asking:
        _say('voice_asking');
      case VoiceEvent.ring:
      case VoiceEvent.cancelled:
      case VoiceEvent.rejected:
        break;
    }
    if (e != VoiceEvent.start) _settleVoice();
    _watch();
    _changed();
  }

  Future<void> _startEngine(int peer) async {
    muted = false;
    final ok = await device.micStart() && await device.voiceStart();
    final c = _calls[peer];
    if (c == null || !c.active) {
      _settleVoice(); // the call ended while the microphone was opening
      return;
    }
    if (!ok) {
      c.stop();
      _say('voice_err_other', error: true);
    }
    _changed();
  }

  /// Nobody is talking any more: the microphone and the speaker close.
  void _settleVoice() {
    if (_calls.values.any((c) => c.active)) return;
    muted = false;
    unawaited(device.micStop());
    unawaited(device.voiceStop());
    unawaited(device.mute(false));
  }

  void _onMic(Uint8List opus) {
    final p = livePeer;
    if (p == null || muted || opus.isEmpty || opus.length > kAudioFrameMax) return;
    _sendBinary(_frame(p, 6, opus));
  }

  void _onMicFail() {
    var any = false;
    for (final c in _calls.values) {
      if (c.active) {
        c.stop();
        any = true;
      }
    }
    if (any) _say('voice_err_other', error: true);
  }

  /// The app left the screen: a call that is live GOES ON (the microphone stays open inside Android's voice service, with its visible
  /// notification, until the person ends the call); what was only ringing is declined (nobody can answer it from behind other apps).
  void onBackground() {
    for (final c in _calls.values) {
      if (c.state == VoiceState.ringing) {
        c.reject();
      } else if (c.state == VoiceState.asking) {
        c.stop(); // a call still waiting for the other side's yes: the microphone could only open behind other apps, which Android refuses
      }
    }
  }

  // ---------------------------------------------------------------- the sound of the other device (we listen)
  bool listening(int peer) => _listening.contains(peer);

  Future<void> setSound(int peer, bool on) async {
    if (!on) {
      if (_listening.remove(peer)) _send({'t': 'ctrl', 'to': peer, 'op': 'audio', 'on': false});
      if (_listening.isEmpty) unawaited(device.soundStop());
      _watch();
      _changed();
      return;
    }
    if (_listening.contains(peer)) return;
    if (!_ok || !await device.soundStart()) return _say('sound_unsupported', error: true);
    if (_disposed || !_isPeer(peer)) {
      if (_listening.isEmpty) unawaited(device.soundStop());
      return;
    }
    _listening.add(peer);
    _send({'t': 'ctrl', 'to': peer, 'op': 'audio', 'on': true});
    _watch();
    _changed();
  }

  /// `{t:'audio', state:'err'}` from the device we asked: it cannot give its sound.
  void onAudioState(Map<String, dynamic> m) {
    final from = _from(m);
    if (m['state'] != 'err' || !_listening.remove(from)) return;
    if (_listening.isEmpty) unawaited(device.soundStop());
    _say(m['reason'] == 'off' ? 'sound_off_there' : 'sound_unavailable', error: true);
    _changed();
  }

  // ---------------------------------------------------------------- this phone's sound (we give it)
  int get sharingCount => _sharing.length;

  /// The person's switch. Switching on asks Android for the microphone/recording permission right then, never later in secret.
  Future<bool> setShare(bool on) async {
    if (on) {
      if (!_ok || !await device.captureSupported()) {
        _say('sound_unsupported', error: true);
        return false;
      }
      if (!await device.permission()) {
        _say('voice_err_perm', error: true);
        return false;
      }
    }
    shareSound = on;
    if (!on) {
      for (final p in _sharing) {
        _send({'t': 'audio', 'to': p, 'state': 'err', 'reason': 'off'}); // the viewer must not sit «listening» to nothing
      }
      _sharing.clear();
      unawaited(device.captureStop());
      _watch();
    }
    _changed();
    return true;
  }

  /// A viewer of this phone asks for its sound (`ctrl audio`) or stops it.
  Future<void> onSoundAsk(Map<String, dynamic> m) async {
    final from = _from(m);
    if (!_isPeer(from)) return;
    if (m['on'] != true) {
      _unshare(from);
      return;
    }
    if (_sharing.contains(from)) return;
    if (!shareSound || !_ok) {
      _send({'t': 'audio', 'to': from, 'state': 'err', 'reason': 'off'});
      return;
    }
    if (_sharing.isEmpty && !await device.captureStart()) {
      _send({'t': 'audio', 'to': from, 'state': 'err'});
      return;
    }
    if (_disposed || !_isPeer(from) || !shareSound) {
      if (_sharing.isEmpty) unawaited(device.captureStop());
      return;
    }
    _sharing.add(from);
    _watch();
    _changed();
  }

  /// The capture ended by itself: nobody is left «sharing» in silence; the viewers are told and the switch goes back off.
  void _onCaptureFail() {
    if (_sharing.isEmpty) return;
    for (final p in _sharing) {
      _send({'t': 'audio', 'to': p, 'state': 'err'});
    }
    _sharing.clear();
    shareSound = false;
    unawaited(device.captureStop());
    _say('sound_unavailable', error: true);
    _changed();
  }

  void _unshare(int peer) {
    if (!_sharing.remove(peer)) return;
    if (_sharing.isEmpty) unawaited(device.captureStop());
    _changed();
  }

  void _onDevice(Uint8List opus) {
    if (_sharing.isEmpty || opus.isEmpty || opus.length > kAudioFrameMax) return;
    for (final p in _sharing) {
      _sendBinary(_frame(p, 3, opus));
    }
  }

  // ---------------------------------------------------------------- messages and ends
  int _from(Map<String, dynamic> m) => m['from'] is num ? (m['from'] as num).toInt() : -1;

  /// `{t:'voice'}` from a device of a session of this phone (viewing it, or a viewer of it).
  void onVoice(Map<String, dynamic> m) {
    final from = _from(m);
    if (!_isPeer(from)) return;
    if (m['op'] == 'req') {
      // cannot do it here, or already talking to somebody else: say no at once, or the asker waits for ever
      if (!_ok || _calls.entries.any((e) => e.key != from && e.value.state != VoiceState.off)) {
        _send({'t': 'voice', 'to': from, 'op': 'no'});
        return;
      }
      _call(from).onMessage(m);
    } else {
      _calls[from]?.onMessage(m);
    }
  }

  /// A binary frame of kind 3 (the other device's sound) or 6 (its voice); anything not asked for is dropped.
  void onBinary(Uint8List buf) {
    if (buf.length < 6 || buf.length - 5 > kAudioFrameMax) return;
    final from = ByteData.sublistView(buf).getUint32(0);
    final payload = Uint8List.sublistView(buf, 5);
    if (buf[4] == 6) {
      if (_calls[from]?.active == true) device.play(payload, sound: false);
    } else if (buf[4] == 3) {
      if (_listening.contains(from)) device.play(payload, sound: true);
    }
  }

  /// The session with [peer] is over: its call, its sound, everything of it stops.
  void endPeer(int peer) {
    final c = _calls.remove(peer);
    if (c != null) {
      c.dispose();
      _settleVoice();
    }
    if (_listening.remove(peer) && _listening.isEmpty) unawaited(device.soundStop());
    _unshare(peer);
    _watch();
    _changed();
  }

  /// A peer that is no longer one of ours while its call or sound lingered (a link that died without a word).
  void _watch() {
    final busy = _calls.values.any((c) => c.state != VoiceState.off) || _listening.isNotEmpty || _sharing.isNotEmpty;
    if (!busy) {
      _prune?.cancel();
      _prune = null;
      return;
    }
    _prune ??= Timer.periodic(const Duration(seconds: 2), (_) {
      for (final p in {..._calls.keys, ..._listening, ..._sharing}) {
        if (!_isPeer(p)) endPeer(p);
      }
    });
  }

  static Uint8List _frame(int peer, int kind, Uint8List opus) {
    final f = Uint8List(5 + opus.length);
    ByteData.sublistView(f)
      ..setUint32(0, peer)
      ..setUint8(4, kind);
    f.setRange(5, f.length, opus);
    return f;
  }

  @override
  void dispose() {
    _disposed = true;
    _prune?.cancel();
    for (final c in _calls.values) {
      c.dispose();
    }
    _calls.clear();
    _listening.clear();
    _sharing.clear();
    unawaited(device.micStop());
    unawaited(device.voiceStop());
    unawaited(device.soundStop());
    unawaited(device.captureStop());
    device.dispose();
    super.dispose();
  }
}
