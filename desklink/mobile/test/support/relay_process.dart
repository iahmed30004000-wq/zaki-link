// Starts the REAL relay (desklink/server/server.js) on a free port for a test, so the app is tested against the
// unchanged server and not against a copy of what we think it does.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

class RelayProcess {
  RelayProcess._(this.process, this.port, this.dataDir);
  final Process process;
  final int port;
  final Directory dataDir;
  String get url => 'ws://127.0.0.1:$port';

  static bool get available {
    try {
      return Process.runSync('node', ['--version']).exitCode == 0 && File(_serverJs).existsSync();
    } catch (_) {
      return false;
    }
  }

  static String get _serverJs {
    // flutter test runs with the package root (desklink/mobile) as the working directory
    return '${Directory.current.path}/../server/server.js';
  }

  static Future<RelayProcess> start({Map<String, String> env = const {}}) async {
    final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
    final port = probe.port;
    await probe.close();
    final dir = Directory.systemTemp.createTempSync('zl-relay-');
    final p = await Process.start('node', [_serverJs], environment: {
      'PORT': '$port',
      'HOST': '127.0.0.1',
      'DATA_DIR': dir.path,
      'GRACE_MS': '3000',
      ...env,
    });
    p.stdout.transform(utf8.decoder).listen((_) {});
    p.stderr.transform(utf8.decoder).listen((_) {});
    final r = RelayProcess._(p, port, dir);
    for (var i = 0; i < 100; i++) {
      try {
        final c = HttpClient();
        final req = await c.getUrl(Uri.parse('http://127.0.0.1:$port/health'));
        final res = await req.close();
        await res.drain<void>();
        c.close();
        if (res.statusCode == 200) return r;
      } catch (_) {}
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
    await r.stop();
    throw StateError('the relay did not start');
  }

  Future<void> stop() async {
    process.kill();
    await process.exitCode.timeout(const Duration(seconds: 5), onTimeout: () => -1);
    try {
      dataDir.deleteSync(recursive: true);
    } catch (_) {}
  }
}
