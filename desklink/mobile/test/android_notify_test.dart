// What ships on Android for the chat notification (read from the source files, since no phone is at hand): the permission is declared
// but Android is asked for it in exactly one place, when the person switches the setting on; nothing is shown unless asked for.
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

String read(String p) => File(p).readAsStringSync();

void main() {
  final manifest = read('android/app/src/main/AndroidManifest.xml');
  final kotlin = Directory('android/app/src/main/kotlin').listSync(recursive: true).whereType<File>().where((f) => f.path.endsWith('.kt')).toList();

  test('the manifest declares POST_NOTIFICATIONS (Android 13+ asks nothing until the app requests it)', () {
    expect(manifest, contains('android.permission.POST_NOTIFICATIONS'));
  });

  test('the system permission dialogs are requested from exactly two places (the notification "request" call and the sound "permission" call), never at startup', () {
    final all = kotlin.map((f) => '${f.path}\n${f.readAsStringSync()}').toList();
    final asks = RegExp(r'requestPermissions\(').allMatches(all.join('\n')).length;
    expect(asks, 2);
    final bridge = kotlin.firstWhere((f) => f.path.endsWith('NotifyBridge.kt')).readAsStringSync();
    expect(bridge, matches(RegExp(r'"request"\s*->')));
    expect(RegExp(r'requestPermissions\(').allMatches(bridge).length, 1);
    // the microphone question lives in the sound bridge only, inside the "permission" call that the app makes after a yes
    final audio = kotlin.firstWhere((f) => f.path.endsWith('AudioBridge.kt')).readAsStringSync();
    expect(audio, matches(RegExp(r'"permission"\s*->')));
    expect(RegExp(r'requestPermissions\(').allMatches(audio).length, 1);
    expect(read('android/app/src/main/kotlin/io/zakiai/zakilink/MainActivity.kt'), isNot(contains('requestPermissions(')));
  });

  test('on the Dart side the permission question is asked from one place: switching the setting on', () {
    final hits = <String>[];
    for (final f in Directory('lib').listSync(recursive: true).whereType<File>().where((f) => f.path.endsWith('.dart'))) {
      for (final m in RegExp(r'\.ensurePermission\(').allMatches(f.readAsStringSync())) {
        hits.add('${f.path}:${m.start}');
      }
    }
    expect(hits, hasLength(1), reason: hits.join(', '));
    expect(hits.single, contains('viewer.dart'));
  });

  test('a notification shows the text only to the person: hidden on the lock screen, opens the app on a tap', () {
    final bridge = kotlin.firstWhere((f) => f.path.endsWith('NotifyBridge.kt')).readAsStringSync();
    expect(bridge, contains('VISIBILITY_PRIVATE'));
    expect(bridge, contains('setPublicVersion'));
    expect(bridge, contains('getLaunchIntentForPackage'));
  });
}
