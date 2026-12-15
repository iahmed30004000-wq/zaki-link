// The consent state machine of a voice call: the same words and the same rules as the Windows app's (app/ui/voice.js).
import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/audio/voice_call.dart';

void main() {
  late List<Map<String, dynamic>> sent;
  late List<VoiceEvent> events;
  VoiceCall make({Duration ask = const Duration(seconds: 30)}) {
    sent = [];
    events = [];
    return VoiceCall(send: sent.add, emit: events.add, ask: ask);
  }

  test('asking: «req» goes out and nothing opens; the other side\'s «ok» turns it on', () {
    final c = make();
    expect(c.request(), isTrue);
    expect(sent, [{'op': 'req'}]);
    expect(c.state, VoiceState.asking);
    expect(c.active, isFalse, reason: 'the microphone must not open before the other side said yes');
    c.onMessage({'op': 'ok'});
    expect(c.state, VoiceState.on);
    expect(events, [VoiceEvent.asking, VoiceEvent.start]);
  });

  test('a «no» ends the asking; «end» ends a live call', () {
    final c = make();
    c.request();
    c.onMessage({'op': 'no'});
    expect(c.state, VoiceState.off);
    expect(events.last, VoiceEvent.denied);
    c.request();
    c.onMessage({'op': 'ok'});
    c.onMessage({'op': 'end'});
    expect(c.state, VoiceState.off);
    expect(events.last, VoiceEvent.stopped);
  });

  test('a request from the other side only RINGS: it never turns itself on', () {
    final c = make();
    c.onMessage({'op': 'req'});
    expect(c.state, VoiceState.ringing);
    expect(c.active, isFalse);
    expect(sent, isEmpty, reason: 'we say nothing until the person answers');
    expect(c.accept(), isTrue);
    expect(sent, [{'op': 'ok'}]);
    expect(c.active, isTrue);
  });

  test('rejecting a ring says «no»', () {
    final c = make();
    c.onMessage({'op': 'req'});
    expect(c.reject(), isTrue);
    expect(sent, [{'op': 'no'}]);
    expect(c.state, VoiceState.off);
  });

  test('crossed requests count as both agreeing; a repeated «req» while on is answered «ok»', () {
    final c = make();
    c.request();
    sent.clear();
    c.onMessage({'op': 'req'});
    expect(sent, [{'op': 'ok'}]);
    expect(c.active, isTrue);
    sent.clear();
    c.onMessage({'op': 'req'});
    expect(sent, [{'op': 'ok'}]);
    expect(c.active, isTrue);
  });

  test('nobody answers: asking times out with «end», ringing times out with «no»', () async {
    final c = make(ask: const Duration(milliseconds: 40));
    c.request();
    await Future<void>.delayed(const Duration(milliseconds: 120));
    expect(c.state, VoiceState.off);
    expect(sent.last, {'op': 'end'});
    expect(events.last, VoiceEvent.timeout);
    c.onMessage({'op': 'req'});
    await Future<void>.delayed(const Duration(milliseconds: 120));
    expect(c.state, VoiceState.off);
    expect(sent.last, {'op': 'no'});
    expect(events.last, VoiceEvent.missed);
  });

  test('mute travels only while on, and the peer\'s mute is remembered', () {
    final c = make();
    c.setMuted(true);
    expect(sent, isEmpty);
    c.request();
    c.onMessage({'op': 'ok'});
    sent.clear();
    c.setMuted(true);
    expect(sent, [{'op': 'mute', 'on': true}]);
    c.onMessage({'op': 'mute', 'on': true});
    expect(c.peerMuted, isTrue);
    c.stop();
    expect(sent.last, {'op': 'end'});
  });

  test('an unknown message does nothing', () {
    final c = make();
    c.onMessage({'op': 'nonsense'});
    c.onMessage({'op': 'ok'});
    expect(c.state, VoiceState.off);
  });
}
