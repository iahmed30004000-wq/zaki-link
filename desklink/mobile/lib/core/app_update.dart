// The phone updates itself, like the Windows app: it reads `android.json` from the relay's update files (server/updates.js:
// `GET /update/files/<name>`, the same store the Windows installer is published to), downloads the APK it names, checks the
// SHA-256, and hands the file to Android's installer (one tap on the system's own confirmation: Android always asks for an
// install from outside the Play Store). Nothing is installed without that tap, and an APK signed with another key is refused
// by Android itself, so the feed is not what protects the phone: the signature is.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../config/defaults.dart';
import 'settings.dart';

/// What `android.json` says about the newest build.
class UpdateInfo {
  const UpdateInfo({
    required this.version,
    required this.build,
    required this.file,
    required this.size,
    required this.sha256,
    required this.notes,
  });
  final String version; // 1.2.0
  final int build; // Android's versionCode: only this number decides what is newer
  final String file; // a file name in the relay's update store
  final int size;
  final String sha256;
  final String notes;
}

final _versionRe = RegExp(r'^\d{1,4}\.\d{1,4}\.\d{1,4}$');
final _fileRe = RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,120}\.apk$');
final _shaRe = RegExp(r'^[0-9a-fA-F]{64}$');

/// Reads the feed; null when anything is missing or out of shape (a half-read feed never leads to a download).
UpdateInfo? parseFeed(String body) {
  try {
    final j = jsonDecode(body);
    if (j is! Map) return null;
    final version = j['version'], build = j['build'], file = j['file'], size = j['size'], sum = j['sha256'];
    if (version is! String || !_versionRe.hasMatch(version)) return null;
    if (build is! int || build < 1) return null;
    if (file is! String || !_fileRe.hasMatch(file)) return null;
    if (size is! int || size < 1 || size > kUpdateMaxBytes) return null;
    if (sum is! String || !_shaRe.hasMatch(sum)) return null;
    final notes = j['notes'];
    return UpdateInfo(
      version: version,
      build: build,
      file: file,
      size: size,
      sha256: sum.toLowerCase(),
      notes: notes is String ? (notes.length > 600 ? notes.substring(0, 600) : notes) : '',
    );
  } catch (_) {
    return null;
  }
}

/// The relay's web address for the update files, from the relay setting (`wss://host` -> `https://host`).
/// Only https is used, apart from this very machine (tests, a relay on the same network namespace): an APK is never
/// fetched in clear text over a network.
Uri? updateBase(String server) {
  final u = Uri.tryParse(server);
  if (u == null || u.host.isEmpty) return null;
  final local = u.host == '127.0.0.1' || u.host == 'localhost';
  if (u.scheme == 'wss' || u.scheme == 'https') return Uri(scheme: 'https', host: u.host, port: u.hasPort ? u.port : null);
  if ((u.scheme == 'ws' || u.scheme == 'http') && local) return Uri(scheme: 'http', host: u.host, port: u.hasPort ? u.port : null);
  return null;
}

bool isNewer(UpdateInfo info, int currentBuild) => info.build > currentBuild;

enum UpdateState { idle, checking, none, available, downloading, ready, error }

/// The system side: where the APK may be kept (a folder the installer can read through the app's FileProvider) and the
/// hand-over to Android's installer. 'started' | 'needs_permission' (Android opened the page where the person allows
/// installing from this app; tapping «تحديث» again installs) | 'failed'.
abstract class UpdateInstaller {
  Future<Directory> workDir();
  Future<String> install(String path);
}

class ApkInstaller implements UpdateInstaller {
  const ApkInstaller();
  static const _channel = MethodChannel('io.zakiai.zakilink/update');
  @override
  Future<Directory> workDir() async {
    final p = await _channel.invokeMethod<String>('dir');
    final d = Directory(p ?? '${Directory.systemTemp.path}/zl-update');
    if (!d.existsSync()) d.createSync(recursive: true);
    return d;
  }

  @override
  Future<String> install(String path) async {
    try {
      return await _channel.invokeMethod<String>('install', {'path': path}) ?? 'failed';
    } catch (_) {
      return 'failed';
    }
  }
}

class _DigestSink implements Sink<Digest> {
  Digest? _v;
  Digest get value => _v!;
  @override
  void add(Digest data) => _v = data;
  @override
  void close() {}
}

class UpdateService extends ChangeNotifier {
  UpdateService({
    required this.settings,
    this.installer = const ApkInstaller(),
    this.currentBuild = kAppBuild,
    DateTime Function()? now,
  }) : _now = now ?? DateTime.now;

  final AppSettings settings;
  final UpdateInstaller installer;
  final int currentBuild;
  final DateTime Function() _now;

  UpdateState state = UpdateState.idle;
  UpdateInfo? info;
  double progress = 0; // 0..1 while downloading
  String? error; // an l10n key (upd_err_*) when state == error
  String? path; // the downloaded, checked file
  String lastInstall = ''; // what Android's hand-over answered the last time
  bool _busy = false;

  /// «Not now» on the window that asks: not asked again until the app is opened next time (kept in memory only, so a new start asks again).
  bool postponed = false;
  DateTime? _leftAt;
  Timer? _timer;

  /// The hourly look (the first one is the caller's, at the start): the window shows by itself when something newer is found. The timer
  /// ticks every 30 minutes and `check()` itself keeps a request to once per [kUpdateEvery].
  void startAutoCheck({Duration every = const Duration(minutes: 30)}) {
    _timer?.cancel();
    _timer = Timer.periodic(every, (_) => unawaited(check().then((_) => tryAuto()))); // the spacing inside check() makes it once an hour; a busy phone is tried again here
  }

  /// The app went behind other apps / came back: after a while away it counts as «opened again» (a postponed question is asked again).
  void left() => _leftAt = _now();
  void opened() {
    final l = _leftAt;
    _leftAt = null;
    var changed = false;
    if (l != null && _now().difference(l) > const Duration(minutes: 10) && postponed) {
      postponed = false;
      changed = true;
    }
    if (lastInstall == 'started') {
      lastInstall = ''; // back from Android's installer screen without an install (the person said no): the offer is there again
      changed = true;
    }
    if (changed) notifyListeners();
    unawaited(check(fresh: true).then((_) => tryAuto()));
  }

  /// Set by the app: true when nobody is using the phone for something else (no session, no question, no call): the automatic update
  /// only starts then, never in the middle of work.
  bool Function()? idle;
  int _autoTriedBuild = 0;

  /// The AUTOMATIC update (the switch «look for a newer version by itself», on by default): when a newer version is known and the phone is
  /// idle, it is downloaded, checked and handed to Android's installer at once, with no question first (the window only shows what is
  /// happening). Android itself asks for the last tap (an install from outside the Play Store always needs it: no app can skip that).
  /// One attempt per version per run: if the person said no to Android's screen, the window asks again instead of looping.
  void tryAuto() {
    final i = info;
    if (!settings.autoUpdate || i == null || state != UpdateState.available || _autoTriedBuild == i.build) return;
    if (!(idle?.call() ?? false)) return;
    _autoTriedBuild = i.build;
    unawaited(_autoRun());
  }

  /// download, then hand to Android only if the phone is STILL idle (a session or a question may have started meanwhile: then the
  /// file stays ready and the window asks later)
  Future<void> _autoRun() async {
    await download();
    if (state != UpdateState.ready || !(idle?.call() ?? false)) return;
    await install();
  }

  /// «Not now» on the window.
  void postpone() {
    postponed = true;
    notifyListeners();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _set(UpdateState s, {String? err}) {
    state = s;
    error = err;
    notifyListeners();
  }

  /// Looks at the feed. [manual]: the person pressed «check now»: ignores the switch and the 12-hour spacing and says what went
  /// wrong. The automatic check is silent when the relay cannot be reached (it is only a convenience).
  Future<void> check({bool manual = false, bool fresh = false}) async {
    if (_busy || state == UpdateState.downloading) return;
    // something newer is already known and on offer: the hourly look does not shake it
    if (!manual && info != null && (state == UpdateState.available || state == UpdateState.ready || (state == UpdateState.error && path == null))) return;
    final nowMs = _now().millisecondsSinceEpoch;
    if (!manual) {
      if (!settings.autoUpdate) return;
      // [fresh]: the app was just opened: a look at once (but not more than every 5 minutes); otherwise once per [kUpdateEvery]
      final spacing = fresh ? const Duration(minutes: 5) : kUpdateEvery;
      if (nowMs - settings.lastUpdateCheck < spacing.inMilliseconds && nowMs >= settings.lastUpdateCheck) return;
    }
    final base = updateBase(settings.server);
    if (base == null) {
      if (manual) _set(UpdateState.error, err: 'upd_err_unsafe');
      return;
    }
    _busy = true;
    _set(UpdateState.checking);
    if (!manual) settings.update((s) => s.lastUpdateCheck = nowMs);
    final client = HttpClient()..connectionTimeout = kUpdateTimeout;
    try {
      final req = await client.getUrl(base.replace(path: '/update/files/android.json')).timeout(kUpdateTimeout);
      final res = await req.close().timeout(kUpdateTimeout);
      if (res.statusCode == 404) {
        await res.drain<void>();
        _set(UpdateState.none); // nothing published yet
        return;
      }
      if (res.statusCode != 200) {
        await res.drain<void>();
        throw const HttpException('feed');
      }
      final bytes = <int>[];
      await for (final c in res.timeout(kUpdateTimeout)) {
        bytes.addAll(c);
        if (bytes.length > 16 * 1024) throw const FormatException('feed too big');
      }
      final i = parseFeed(utf8.decode(bytes));
      if (i == null) {
        if (manual) { _set(UpdateState.error, err: 'upd_err_feed'); } else { _set(UpdateState.idle); }
        return;
      }
      if (isNewer(i, currentBuild)) {
        info = i;
        _set(UpdateState.available);
      } else {
        info = null;
        _set(UpdateState.none);
      }
    } catch (_) {
      if (manual) { _set(UpdateState.error, err: 'upd_err_net'); } else { _set(UpdateState.idle); }
    } finally {
      client.close(force: true);
      _busy = false;
    }
    if (!manual) tryAuto(); // an automatic look that found something starts the automatic update
  }

  /// Fetches the APK into the app's update folder and checks size and SHA-256. A bad file is deleted.
  Future<void> download() async {
    final i = info;
    if (i == null || _busy || (state != UpdateState.available && state != UpdateState.error)) return;
    final base = updateBase(settings.server);
    if (base == null) return _set(UpdateState.error, err: 'upd_err_unsafe');
    _busy = true;
    progress = 0;
    _set(UpdateState.downloading);
    final client = HttpClient()..connectionTimeout = kUpdateTimeout;
    File? part;
    try {
      final dir = await installer.workDir();
      for (final f in dir.listSync()) {
        if (f is File) { try { f.deleteSync(); } catch (_) {} } // an older download is of no use any more
      }
      final dest = File('${dir.path}/${i.file}');
      part = File('${dest.path}.part');
      final req = await client.getUrl(base.replace(path: '/update/files/${i.file}')).timeout(kUpdateTimeout);
      final res = await req.close().timeout(kUpdateTimeout);
      if (res.statusCode != 200) {
        await res.drain<void>();
        throw const HttpException('apk');
      }
      final out = part.openWrite();
      final digest = _DigestSink();
      final hash = sha256.startChunkedConversion(digest);
      var got = 0;
      try {
        await for (final c in res.timeout(kUpdateTimeout)) {
          got += c.length;
          if (got > i.size) throw const FormatException('more than announced');
          hash.add(c);
          out.add(c);
          progress = got / i.size;
          notifyListeners();
        }
      } finally {
        await out.close();
      }
      hash.close();
      if (got != i.size || digest.value.toString() != i.sha256) {
        _drop(part);
        return _set(UpdateState.error, err: 'upd_err_sum');
      }
      if (dest.existsSync()) dest.deleteSync();
      part.renameSync(dest.path);
      path = dest.path;
      progress = 1;
      _set(UpdateState.ready);
    } on FileSystemException {
      _drop(part);
      _set(UpdateState.error, err: 'upd_err_disk');
    } catch (_) {
      _drop(part);
      _set(UpdateState.error, err: 'upd_err_net');
    } finally {
      client.close(force: true);
      _busy = false;
    }
  }

  void _drop(File? f) {
    try {
      if (f != null && f.existsSync()) f.deleteSync();
    } catch (_) {}
    path = null;
  }

  /// Hands the checked file to Android. 'needs_permission' keeps the file: the person allows it and taps again.
  Future<String> install() async {
    final p = path;
    if (state != UpdateState.ready || p == null || !File(p).existsSync()) return 'failed';
    final r = await installer.install(p);
    lastInstall = r;
    notifyListeners();
    return r;
  }

  /// One tap on «تحديث»: download if needed, then install.
  Future<void> updateNow() async {
    if (state == UpdateState.available || state == UpdateState.error) await download();
    if (state == UpdateState.ready) await install();
  }

  /// Hides the offer until the next check.
  Future<void> dismiss() async {
    if (state == UpdateState.downloading) return;
    postponed = false; // a later offer is a new question
    info = null;
    _set(UpdateState.idle);
  }
}
