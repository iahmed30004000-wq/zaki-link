// The sound hub against a pretend phone: a voice call needs both yeses; the device sound needs the person's switch; both stop with the
// session; a frame nobody asked for is dropped.
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/audio/audio_hub.dart';
import 'package:zaki_link_mobile/core/audio/voice_call.dart';

import 'support/fake_audio_device.dart';

void main() {
  late FakeAudioDevice dev;
  late AudioHub hub;
  late List<Map<String, dynamic>> sent;
  late List<Uint8List> bins;
  late List<String> said;
  late Set<int> peers;

  Future<void> make({bool canDo = true}) async {
    dev = FakeAudioDevice()..canDo = canDo;
    hub = AudioHub(device: dev, ask: const Duration(seconds: 30));
    sent = [];
    bins = [];
    said = [];
    peers = {5};
    hub.bind(send: sent.add, sendBinary: bins.add, isPeer: peers.contains, say: (k, {bool error = false}) => said.add(k));
    await hub.init();
  }

  Uint8List frame(int peer, int kind, List<int> p) {
    final f = Uint8List(5 + p.length);
    ByteData.sublistView(f)
      ..setUint32(0, peer)
      ..setUint8(4, kind);
    f.setRange(5, f.length, p);
    return f;
  }

  tearDown(() => hub.dispose());

  test('we call: permission first, «req» out, the microphone opens only after the other side\'s «ok»', () async {
    await make();
    await hub.toggleCall(5);
    expect(dev.permissionAsks, 1);
    expect(sent, [{'t': 'voice', 'to': 5, 'op': 'req'}]);
    expect(dev.mic, isFalse, reason: 'asking opens nothing');
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    expect(hub.livePeer, 5);
    expect(dev.mic, isTrue);
    expect(dev.voice, isTrue);
  });

  test('the microphone permission is refused: no request is sent at all', () async {
    await make();
    dev.permissionAnswer = false;
    await hub.toggleCall(5);
    expect(sent, isEmpty);
    expect(said, ['voice_err_perm']);
  });

  test('a phone with no Opus declines at once, both ways', () async {
    await make(canDo: false);
    await hub.toggleCall(5);
    expect(said, ['voice_unsupported']);
    expect(sent, isEmpty);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    expect(sent, [{'t': 'voice', 'to': 5, 'op': 'no'}], reason: 'the asker must not wait for ever');
    await hub.setSound(5, true);
    expect(said.last, 'sound_unsupported');
  });

  test('they call: it only rings; the microphone opens after OUR yes; «no» closes it', () async {
    await make();
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    expect(hub.ringing, 5);
    expect(dev.mic, isFalse);
    expect(sent, isEmpty);
    await hub.answer(true);
    await Future<void>.delayed(Duration.zero);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'ok'});
    expect(dev.mic, isTrue);
    await hub.toggleCall(5);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'end'});
    await Future<void>.delayed(Duration.zero);
    expect(dev.mic, isFalse, reason: 'the microphone closes when the call ends');
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    await hub.answer(false);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'no'});
    expect(dev.mic, isFalse);
  });

  test('answering yes but refusing Android\'s question: the call is declined, the microphone never opens', () async {
    await make();
    dev.permissionAnswer = false;
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    await hub.answer(true);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'no'});
    expect(dev.mic, isFalse);
  });

  test('a call from somebody who is not one of our sessions is ignored; a second call while talking is refused', () async {
    await make();
    hub.onVoice({'t': 'voice', 'from': 99, 'op': 'req'});
    expect(hub.ringing, isNull);
    expect(sent, isEmpty);
    peers.add(6);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    hub.onVoice({'t': 'voice', 'from': 6, 'op': 'req'});
    expect(sent.single, {'t': 'voice', 'to': 6, 'op': 'no'});
    expect(hub.ringing, 5);
  });

  test('voice goes out as kind 6 only while the call is on and not muted; what arrives plays only for a live call', () async {
    await make();
    dev.micPacket([1, 2, 3]);
    expect(bins, isEmpty, reason: 'no call: nothing leaves the phone');
    await hub.toggleCall(5);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    dev.micPacket([1, 2, 3]);
    expect(bins.single, frame(5, 6, [1, 2, 3]));
    await hub.toggleMute();
    expect(dev.muteOn, isTrue);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'mute', 'on': true});
    dev.micPacket([4]);
    expect(bins, hasLength(1), reason: 'muted: nothing goes');
    hub.onBinary(frame(5, 6, [9, 9]));
    expect(dev.played.single.b, [9, 9]);
    expect(dev.played.single.sound, isFalse);
    hub.onBinary(frame(7, 6, [8]));
    expect(dev.played, hasLength(1), reason: 'another device\'s voice is dropped');
  });

  test('the microphone failing (a phone call came in) ends the call and says so', () async {
    await make();
    await hub.toggleCall(5);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    dev.onMicFail!();
    await Future<void>.delayed(Duration.zero);
    expect(hub.livePeer, isNull);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'end'});
    expect(said, contains('voice_err_other'));
  });

  test('the session ends: the call stops and the microphone closes', () async {
    await make();
    await hub.toggleCall(5);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    hub.endPeer(5);
    await Future<void>.delayed(Duration.zero);
    expect(hub.livePeer, isNull);
    expect(dev.mic, isFalse);
    expect(dev.voice, isFalse);
  });

  test('we listen to the other device: the ask goes out, kind 3 plays only for who we asked, off stops it', () async {
    await make();
    hub.onBinary(frame(5, 3, [1]));
    expect(dev.played, isEmpty, reason: 'nobody asked: dropped');
    await hub.setSound(5, true);
    expect(sent.last, {'t': 'ctrl', 'to': 5, 'op': 'audio', 'on': true});
    expect(dev.sound, isTrue);
    hub.onBinary(frame(5, 3, [1, 2]));
    expect(dev.played.single.sound, isTrue);
    hub.onBinary(frame(6, 3, [1]));
    expect(dev.played, hasLength(1));
    await hub.setSound(5, false);
    expect(sent.last, {'t': 'ctrl', 'to': 5, 'op': 'audio', 'on': false});
    expect(dev.sound, isFalse);
  });

  test('the other device cannot give its sound: we stop listening and say why', () async {
    await make();
    await hub.setSound(5, true);
    hub.onAudioState({'t': 'audio', 'from': 5, 'state': 'err', 'reason': 'off'});
    expect(hub.listening(5), isFalse);
    expect(dev.sound, isFalse);
    expect(said.last, 'sound_off_there');
  });

  test('OUR sound: OFF at the start; a viewer who asks is told «err» and nothing is captured', () async {
    await make();
    expect(hub.shareSound, isFalse);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    expect(sent.single, {'t': 'audio', 'to': 5, 'state': 'err', 'reason': 'off'});
    expect(dev.capture, isFalse);
    dev.soundPacket([1]);
    expect(bins, isEmpty);
  });

  test('OUR sound, switched on: the permission is asked at the switch; only asking viewers get kind 3; the switch off cuts it', () async {
    await make();
    expect(await hub.setShare(true), isTrue);
    expect(dev.permissionAsks, 1);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    expect(dev.capture, isTrue);
    expect(hub.sharingCount, 1);
    dev.soundPacket([7, 7]);
    expect(bins.single, frame(5, 3, [7, 7]));
    await hub.onSoundAsk({'t': 'ctrl', 'from': 99, 'op': 'audio', 'on': true}); // not a session of ours
    expect(hub.sharingCount, 1);
    await hub.setShare(false);
    expect(dev.capture, isFalse);
    dev.soundPacket([1]);
    expect(bins, hasLength(1));
  });

  test('refusing the permission leaves the switch OFF; a capture that will not open is told as «err»', () async {
    await make();
    dev.permissionAnswer = false;
    expect(await hub.setShare(true), isFalse);
    expect(hub.shareSound, isFalse);
    dev.permissionAnswer = true;
    await hub.setShare(true);
    dev.captureOpens = false;
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    expect(sent.last, {'t': 'audio', 'to': 5, 'state': 'err'});
    expect(hub.sharingCount, 0);
  });

  test('the viewer leaves or says off: the capture stops with the last one', () async {
    await make();
    await hub.setShare(true);
    peers.add(6);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    await hub.onSoundAsk({'t': 'ctrl', 'from': 6, 'op': 'audio', 'on': true});
    hub.endPeer(5);
    expect(dev.capture, isTrue);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 6, 'op': 'audio', 'on': false});
    expect(dev.capture, isFalse);
  });

  test('a frame that is not ours (too short, too long) is dropped', () async {
    await make();
    await hub.toggleCall(5);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    hub.onBinary(frame(5, 6, []));
    hub.onBinary(frame(5, 6, List.filled(kAudioFrameMax + 1, 1)));
    expect(dev.played, isEmpty);
    expect(hub.stateOf(5), VoiceState.on);
  });

  test('the app leaves the screen: a live call GOES ON (the microphone stays open), a ring is declined; the phone\'s sound goes on', () async {
    await make();
    await hub.setShare(true);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    await hub.toggleCall(5);
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'});
    await Future<void>.delayed(Duration.zero);
    expect(dev.mic, isTrue);
    hub.onBackground();
    await Future<void>.delayed(Duration.zero);
    expect(hub.livePeer, 5, reason: 'the call is not ended by going behind other apps');
    expect(dev.mic, isTrue, reason: 'the microphone stays open as long as the call lasts');
    expect(sent.last, isNot({'t': 'voice', 'to': 5, 'op': 'end'}));
    expect(dev.capture, isTrue, reason: 'the phone\'s own sound goes on too');
    await hub.toggleCall(5); // the person ends it
    await Future<void>.delayed(Duration.zero);
    expect(hub.livePeer, isNull);
    expect(dev.mic, isFalse, reason: 'it closes only when the call is ended');
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'req'});
    hub.onBackground();
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'no'});
    expect(dev.mic, isFalse);
  });

  test('the app leaves the screen while our question is still waiting: the question ends, so the microphone never opens behind other apps', () async {
    await make();
    await hub.toggleCall(5);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'req'});
    hub.onBackground();
    await Future<void>.delayed(Duration.zero);
    expect(sent.last, {'t': 'voice', 'to': 5, 'op': 'end'});
    hub.onVoice({'t': 'voice', 'from': 5, 'op': 'ok'}); // a late yes changes nothing
    await Future<void>.delayed(Duration.zero);
    expect(dev.mic, isFalse);
    expect(hub.livePeer, isNull);
  });

  test('a phone that cannot capture its own sound (before Android 10) cannot switch the sharing on', () async {
    await make();
    dev.canCapture = false;
    expect(await hub.setShare(false), isTrue);
    expect(await hub.setShare(true), isFalse);
    expect(hub.shareSound, isFalse);
    expect(said.last, 'sound_unsupported');
  });

  test('the capture ends by itself: the viewers are told, the switch goes off, nobody is left «sharing»', () async {
    await make();
    await hub.setShare(true);
    await hub.onSoundAsk({'t': 'ctrl', 'from': 5, 'op': 'audio', 'on': true});
    dev.onCaptureFail!();
    expect(sent.last, {'t': 'audio', 'to': 5, 'state': 'err'});
    expect(hub.sharingCount, 0);
    expect(hub.shareSound, isFalse);
    expect(dev.capture, isFalse);
  });
}
