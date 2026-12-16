// The phone updates itself from the relay's update files (server/updates.js, the same store the Windows app uses): it checks
// android.json, downloads the APK, verifies it, and hands it to Android to install. Everything but the final system install
// dialog is tested here against the REAL relay.
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:zaki_link_mobile/config/defaults.dart';
import 'package:zaki_link_mobile/core/app_update.dart';
import 'package:zaki_link_mobile/core/settings.dart';

import 'support/relay_process.dart';

class FakeInstaller implements UpdateInstaller {
  FakeInstaller(this.dir);
  final Directory dir;
  final installed = <String>[];
  String answer = 'started';
  @override
  Future<Directory> workDir() async => dir;
  @override
  Future<String> install(String path) async {
    installed.add(path);
    return answer;
  }
}

String feedJson({int build = 5, String version = '1.2.0', String file = 'zakilink-android-1.2.0.apk', required List<int> apk, String? sha, String notes = 'ميزة جديدة'}) =>
    jsonEncode({
      'version': version,
      'build': build,
      'file': file,
      'size': apk.length,
      'sha256': sha ?? sha256.convert(apk).toString(),
      'notes': notes,
      'pub_date': '2026-01-01T00:00:00Z',
    });

void main() {
  group('the feed and the addresses', () {
    final apk = List<int>.generate(100, (i) => i);
    test('a good feed is read', () {
      final i = parseFeed(feedJson(apk: apk))!;
      expect((i.version, i.build, i.file, i.size, i.notes), ('1.2.0', 5, 'zakilink-android-1.2.0.apk', 100, 'ميزة جديدة'));
    });
    test('a bad feed is refused, never half-read', () {
      for (final bad in [
        '', 'not json', '[]', '{}',
        feedJson(apk: apk, version: 'x'),
        feedJson(apk: apk, build: 0),
        feedJson(apk: apk, file: '../x.apk'),
        feedJson(apk: apk, file: 'a/b.apk'),
        feedJson(apk: apk, file: 'app.exe'),
        feedJson(apk: apk, sha: 'abc'),
        jsonEncode({'version': '1.0.0', 'build': 2, 'file': 'a.apk', 'size': 0, 'sha256': 'a' * 64}),
        jsonEncode({'version': '1.0.0', 'build': 2, 'file': 'a.apk', 'size': 900 * 1024 * 1024, 'sha256': 'a' * 64}),
      ]) {
        expect(parseFeed(bad), isNull, reason: bad);
      }
    });
    test('the update address comes from the relay setting; only https (or this machine) is allowed', () {
      expect(updateBase('wss://link.example.org'), Uri.parse('https://link.example.org'));
      expect(updateBase('wss://link.example.org:8443'), Uri.parse('https://link.example.org:8443'));
      expect(updateBase('ws://127.0.0.1:8080'), Uri.parse('http://127.0.0.1:8080'));
      expect(updateBase('ws://localhost:1'), Uri.parse('http://localhost:1'));
      expect(updateBase('ws://192.168.1.5:8080'), isNull, reason: 'an APK is never fetched over plain http from the network');
      expect(updateBase('ws://link.example.org'), isNull);
      expect(updateBase('junk'), isNull);
    });
    test('newer means a higher build number', () {
      final i = parseFeed(feedJson(apk: apk, build: 5))!;
      expect(isNewer(i, 4), isTrue);
      expect(isNewer(i, 5), isFalse);
      expect(isNewer(i, 6), isFalse, reason: 'never a downgrade');
    });
    test('the build number in the app equals pubspec.yaml', () {
      final line = File('pubspec.yaml').readAsLinesSync().firstWhere((l) => l.startsWith('version:'));
      expect(int.parse(line.split('+')[1].trim()), kAppBuild);
    });
  });

  group('against the real relay', () {
    late RelayProcess relay;
    late Directory work;
    late FakeInstaller installer;
    late AppSettings settings;
    late DateTime clock;
    final apk = List<int>.generate(70000, (i) => (i * 7) & 255);

    Future<void> put(String name, List<int> body) async {
      final c = HttpClient();
      final r = await c.putUrl(Uri.parse('http://127.0.0.1:${relay.port}/update/files/$name'));
      r.headers.set('authorization', 'Bearer t0ken');
      r.add(body);
      final res = await r.close();
      await res.drain<void>();
      expect(res.statusCode, 200, reason: 'publishing $name');
      c.close();
    }

    Future<UpdateService> service({int build = 2, String? server}) async {
      SharedPreferences.setMockInitialValues({});
      final prefs = await SharedPreferences.getInstance();
      settings = AppSettings(prefs);
      settings.update((s) => s.server = server ?? relay.url);
      installer = FakeInstaller(work);
      return UpdateService(settings: settings, installer: installer, currentBuild: build, now: () => clock);
    }

    setUpAll(() async {
      if (!RelayProcess.available) return;
      relay = await RelayProcess.start(env: {'UPDATE_TOKEN': 't0ken'});
    });
    tearDownAll(() async {
      if (RelayProcess.available) await relay.stop();
    });
    setUp(() {
      work = Directory.systemTemp.createTempSync('zl-upd-');
      clock = DateTime.utc(2026, 1, 10, 12);
      final f = File('${relay.dataDir.path}/updates/android.json');
      if (f.existsSync()) f.deleteSync();
    });
    tearDown(() => work.deleteSync(recursive: true));

    test('nothing published yet: no update, no error', () async {
      final u = await service();
      await u.check(manual: true);
      expect(u.state, UpdateState.none);
      expect(u.error, isNull);
    });

    test('the same or an older build published: «you are on the latest»', () async {
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 2)));
      final u = await service(build: 2);
      await u.check(manual: true);
      expect(u.state, UpdateState.none);
    });

    test('a newer build: found, downloaded, checked, then handed to Android', () async {
      await put('zakilink-android-1.2.0.apk', apk);
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service(build: 2);
      await u.check(manual: true);
      expect(u.state, UpdateState.available);
      expect(u.info!.version, '1.2.0');
      final seen = <double>[];
      u.addListener(() => seen.add(u.progress));
      await u.download();
      expect(u.state, UpdateState.ready);
      expect(seen.any((p) => p > 0 && p < 1) || seen.contains(1.0), isTrue, reason: 'progress is shown');
      final file = File(u.path!);
      expect(file.readAsBytesSync(), apk, reason: 'byte for byte what was published');
      expect(file.path.startsWith(work.path), isTrue);
      expect(await u.install(), 'started');
      expect(installer.installed, [u.path]);
    });

    test('the AUTOMATIC update: a newer version found by the automatic look goes to Android at once when the phone is idle; busy = it waits; once per version', () async {
      await put('zakilink-android-1.2.0.apk', apk);
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service(build: 2);
      var idle = false;
      u.idle = () => idle;
      await u.check();
      expect(u.state, UpdateState.available, reason: 'found, but the phone is busy: nothing is started');
      expect(installer.installed, isEmpty);
      idle = true;
      u.tryAuto();
      for (var i = 0; i < 100 && installer.installed.isEmpty; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 50));
      }
      expect(installer.installed, hasLength(1), reason: 'downloaded, checked and handed to Android with no question');
      expect(File(installer.installed.single).readAsBytesSync(), apk);
      // the person said no on Android's screen: the same version is not started again by itself (the window asks instead)
      await u.dismiss();
      await u.check(manual: true);
      expect(u.state, UpdateState.available);
      u.tryAuto();
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(installer.installed, hasLength(1), reason: 'one automatic attempt per version');
      // the switch off: never by itself
      settings.update((x) => x.autoUpdate = false);
      u.tryAuto();
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(installer.installed, hasLength(1), reason: 'switched off: nothing starts by itself');
    });

    test('the automatic update: a spoiled download (bad checksum) is not retried in a loop; a phone that got busy meanwhile keeps the file for the window', () async {
      await put('zakilink-android-1.2.0.apk', apk);
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5, sha: '0' * 64)));
      final u = await service(build: 2);
      u.idle = () => true;
      await u.check();
      for (var i = 0; i < 40 && u.state != UpdateState.error; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 50));
      }
      expect(u.state, UpdateState.error);
      u.tryAuto();
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(u.state, UpdateState.error, reason: 'not started again');
      expect(installer.installed, isEmpty);
    });

    test('a manual look never starts the automatic update', () async {
      await put('zakilink-android-1.2.0.apk', apk);
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service(build: 2);
      u.idle = () => true;
      await u.check(manual: true);
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(u.state, UpdateState.available);
      expect(installer.installed, isEmpty);
    });

    test('a corrupt download is deleted and never offered to Android', () async {
      await put('zakilink-android-1.2.0.apk', apk.reversed.toList());
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service();
      await u.check(manual: true);
      await u.download();
      expect(u.state, UpdateState.error);
      expect(u.error, 'upd_err_sum');
      expect(work.listSync(), isEmpty, reason: 'the bad file is removed');
      expect(await u.install(), 'failed');
      expect(installer.installed, isEmpty);
    });

    test('the file is missing on the relay: a clear error, nothing installed', () async {
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5, file: 'gone.apk')));
      final u = await service();
      await u.check(manual: true);
      await u.download();
      expect(u.state, UpdateState.error);
      expect(u.error, 'upd_err_net');
    });

    test('Android asks the person to allow installing first: the file is kept for the second tap', () async {
      await put('zakilink-android-1.2.0.apk', apk);
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service();
      await u.check(manual: true);
      await u.download();
      installer.answer = 'needs_permission';
      expect(await u.install(), 'needs_permission');
      expect(u.state, UpdateState.ready, reason: 'still ready: tapping again installs');
      installer.answer = 'started';
      expect(await u.install(), 'started');
      expect(installer.installed.length, 2);
    });

    test('the question about a new version: «not now» holds until the app is opened again after a while away; the hourly look does not shake an offer', () async {
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service();
      await u.check();
      expect(u.state, UpdateState.available);
      expect(u.postponed, isFalse);
      u.postpone();
      expect(u.postponed, isTrue);
      u.left();
      clock = clock.add(const Duration(minutes: 3));
      u.opened();
      expect(u.postponed, isTrue, reason: 'a short look away is not «opened again»');
      u.left();
      clock = clock.add(const Duration(minutes: 11));
      u.opened();
      expect(u.postponed, isFalse, reason: 'opened again: asked again');
      final first = u.info;
      clock = clock.add(const Duration(hours: 2));
      await u.check();
      expect(u.state, UpdateState.available, reason: 'the hourly look leaves an offer that is on screen alone');
      expect(identical(u.info, first), isTrue);
    });

    test('automatic check: only when the switch is on, and not more often than every hour', () async {
      await put('android.json', utf8.encode(feedJson(apk: apk, build: 5)));
      final u = await service();
      expect(settings.autoUpdate, isTrue, reason: 'on by default');
      settings.update((s) => s.autoUpdate = false);
      await u.check();
      expect(u.state, UpdateState.idle, reason: 'switched off: not even a request');
      settings.update((s) => s.autoUpdate = true);
      await u.check();
      expect(u.state, UpdateState.available);
      // a second automatic check right away does nothing (the state would be reset by a real request)
      await u.dismiss();
      await u.check();
      expect(u.state, UpdateState.idle, reason: 'asked a minute ago');
      clock = clock.add(const Duration(hours: 2));
      await u.check();
      expect(u.state, UpdateState.available, reason: 'two hours later it asks again');
      // «check now» ignores both the switch and the interval
      settings.update((s) => s.autoUpdate = false);
      await u.check(manual: true);
      expect(u.state, UpdateState.available);
    });

    test('a relay that cannot be reached is a clear error only when the person asked', () async {
      final u = await service(server: 'ws://127.0.0.1:1');
      await u.check();
      expect(u.state, UpdateState.idle, reason: 'the automatic check stays silent');
      await u.check(manual: true);
      expect(u.state, UpdateState.error);
      expect(u.error, 'upd_err_net');
    });

    test('an address that is not https is refused for downloading', () async {
      final u = await service(server: 'ws://192.168.1.5:8080');
      await u.check(manual: true);
      expect(u.state, UpdateState.error);
      expect(u.error, 'upd_err_unsafe');
    });
  });

  group('settings', () {
    test('the switch is kept, and put back by «reset»', () async {
      SharedPreferences.setMockInitialValues({});
      final p = await SharedPreferences.getInstance();
      final s = AppSettings(p);
      expect(s.autoUpdate, isTrue);
      s.update((x) => x.autoUpdate = false);
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(AppSettings(p).autoUpdate, isFalse);
      s.resetToDefaults();
      expect(s.autoUpdate, kDefaultAutoUpdate);
    });
    test('the time of the last automatic check is kept across runs', () async {
      SharedPreferences.setMockInitialValues({});
      final p = await SharedPreferences.getInstance();
      final s = AppSettings(p);
      expect(s.lastUpdateCheck, 0);
      s.update((x) => x.lastUpdateCheck = 1234567);
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(AppSettings(p).lastUpdateCheck, 1234567);
    });
  });
}
