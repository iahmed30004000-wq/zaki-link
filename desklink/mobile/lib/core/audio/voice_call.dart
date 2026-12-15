// The consent state machine of ONE voice call (a port of ZLVoice.Call in app/ui/voice.js, the same words on the wire:
// {t:'voice', op:'req'|'ok'|'no'|'end'|'mute', on?}). Pure logic: no audio, no socket. Nobody's microphone opens before the other
// side said yes.
//
//   off --request--> asking --ok--> on          off --req from peer--> ringing --accept--> on
//   asking --no / timeout--> off                 ringing --reject / timeout--> off          any --end--> off
// If both sides ask at the same moment, that counts as both agreeing.
import 'dart:async';

enum VoiceState { off, asking, ringing, on }

/// What happened, for whoever shows it to the person.
enum VoiceEvent { asking, ring, start, stopped, cancelled, denied, rejected, timeout, missed, peerMute }

class VoiceCall {
  VoiceCall({required this.send, required this.emit, this.ask = const Duration(seconds: 30)});

  final void Function(Map<String, dynamic> m) send; // without `t` and `to`: the owner adds them
  final void Function(VoiceEvent e) emit;
  final Duration ask;

  VoiceState state = VoiceState.off;
  bool peerMuted = false;
  Timer? _timer;

  bool get active => state == VoiceState.on;

  void _arm(bool on) {
    _timer?.cancel();
    _timer = null;
    if (!on) return;
    _timer = Timer(ask, () {
      _timer = null;
      if (state == VoiceState.asking) {
        state = VoiceState.off;
        send({'op': 'end'});
        emit(VoiceEvent.timeout);
      } else if (state == VoiceState.ringing) {
        state = VoiceState.off;
        send({'op': 'no'});
        emit(VoiceEvent.missed);
      }
    });
  }

  void _on() {
    state = VoiceState.on;
    peerMuted = false;
    _arm(false);
    emit(VoiceEvent.start);
  }

  bool request() {
    if (state == VoiceState.on || state == VoiceState.asking) return false;
    if (state == VoiceState.ringing) return accept();
    state = VoiceState.asking;
    _arm(true);
    send({'op': 'req'});
    emit(VoiceEvent.asking);
    return true;
  }

  bool accept() {
    if (state != VoiceState.ringing) return false;
    send({'op': 'ok'});
    _on();
    return true;
  }

  bool reject() {
    if (state != VoiceState.ringing) return false;
    state = VoiceState.off;
    _arm(false);
    send({'op': 'no'});
    emit(VoiceEvent.rejected);
    return true;
  }

  bool stop() {
    if (state == VoiceState.off) return false;
    final was = state;
    state = VoiceState.off;
    _arm(false);
    send({'op': 'end'});
    emit(was == VoiceState.on ? VoiceEvent.stopped : VoiceEvent.cancelled);
    return true;
  }

  void setMuted(bool on) {
    if (state == VoiceState.on) send({'op': 'mute', 'on': on});
  }

  /// A message from the peer (already known to belong to this session).
  void onMessage(Map<String, dynamic> m) {
    switch (m['op']) {
      case 'req':
        if (state == VoiceState.off) {
          state = VoiceState.ringing;
          _arm(true);
          emit(VoiceEvent.ring);
        } else if (state == VoiceState.asking) {
          send({'op': 'ok'}); // crossed requests: both agreed
          _on();
        } else if (state == VoiceState.on) {
          send({'op': 'ok'}); // the peer restarted its side
        }
      case 'ok':
        if (state == VoiceState.asking) _on();
      case 'no':
        if (state == VoiceState.asking) {
          state = VoiceState.off;
          _arm(false);
          emit(VoiceEvent.denied);
        }
      case 'end':
        if (state != VoiceState.off) {
          final was = state;
          state = VoiceState.off;
          _arm(false);
          emit(was == VoiceState.ringing ? VoiceEvent.missed : VoiceEvent.stopped);
        }
      case 'mute':
        if (state == VoiceState.on) {
          peerMuted = m['on'] == true;
          emit(VoiceEvent.peerMute);
        }
    }
  }

  void dispose() {
    _arm(false);
    state = VoiceState.off;
  }
}
