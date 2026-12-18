// A WebSocket that plays the relay AND the other PC in one object, for widget tests (no network, nothing real):
// register -> registered, connect -> challenge, auth -> accept (or reject on a wrong password), refresh -> a picture.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:zaki_link_mobile/core/platform_io.dart';
import 'package:zaki_link_mobile/core/protocol.dart';

import 'fake_host.dart' show sampleJpeg;

class FakePc {
  FakePc({this.id = 555000111, this.password = 'ABCD1234', this.control = true, this.files = false, Uint8List? picture}) : picture = picture ?? sampleJpeg(w: 320, h: 180);
  final int id;
  final String password;
  bool control;
  bool files;
  bool twoScreens = true;
  Map<String, Object?>? caps; // what the host says it can do in `accept` (null = an old host: no caps field at all)
  final Uint8List picture;
  final List<Map<String, dynamic>> received = [];
  String? rejectReason;
  String? trustKey; // «ثق بهالجهاز»: the long-lived key this PC accepts instead of the password ('TT:<key>')
}

class FakeRelaySocket extends Stream<dynamic> implements WebSocket {
  FakeRelaySocket(this.pc, {this.myId = 123456789});
  final FakePc pc;
  final int myId;
  final StreamController<dynamic> _out = StreamController<dynamic>(sync: true);
  bool closed = false;
  String? _nonce;
  int _viewer = 0;

  void _emit(Map<String, Object?> m) {
    if (!closed) _out.add(jsonEncode(m));
  }

  void _picture() {
    if (closed) return;
    final b = BytesBuilder()
      ..add((ByteData(4)..setUint32(0, pc.id)).buffer.asUint8List())
      ..addByte(1)
      ..add(pc.picture);
    _out.add(b.toBytes());
  }

  @override
  void add(dynamic data) {
    final m = jsonDecode(data as String) as Map<String, dynamic>;
    pc.received.add(m);
    switch (m['t']) {
      case 'register':
        _viewer = m['id'] as int;
        Timer.run(() => _emit({'t': 'registered', 'id': _viewer, 'sessions': <int>[]}));
      case 'ping':
        _emit({'t': 'pong'});
      case 'connect':
        if (m['to'] != pc.id) {
          _emit({'t': 'offline', 'to': m['to']});
        } else {
          _pwAsked = true;
          _nonce = 'n-${DateTime.now().microsecondsSinceEpoch}';
          _emit({'t': 'challenge', 'from': pc.id, 'nonce': _nonce});
        }
      case 'auth':
        final byKey = pc.trustKey != null && m['mac'] == hmacHex('TT:${pc.trustKey}', _nonce ?? '');
        if (!byKey && m['mac'] != hmacHex(normPw(pc.password), _nonce ?? '')) {
          _emit({'t': 'reject', 'from': pc.id, 'reason': 'bad_password'});
        } else if (pc.rejectReason != null) {
          _emit({'t': 'reject', 'from': pc.id, 'reason': pc.rejectReason});
        } else {
          _emit({
            't': 'accept',
            'from': pc.id,
            'perms': {'control': pc.control, 'files': pc.files},
            'screens': [
              {'index': 0, 'width': 1920, 'height': 1080, 'primary': true},
              if (pc.twoScreens)
                {'index': 1, 'width': 1280, 'height': 1024, 'primary': false},
            ],
            'name': 'مكتب أحمد',
            if (pc.caps != null) 'caps': pc.caps,
          });
        }
      case 'ctrl':
        if (m['op'] == 'refresh') Timer.run(_picture);
      case 'bye':
        break;
    }
  }

  bool _pwAsked = false;
  bool get passwordWasAsked => _pwAsked;

  /// the other PC sends something to the viewer
  void fromPc(Map<String, Object?> m) => _emit({...m, 'from': pc.id});
  /// somebody else (not this session's PC) sends something to the viewer
  void fromOther(int id, Map<String, Object?> m) => _emit({...m, 'from': id});
  /// the other PC sends a binary frame (file piece...)
  void fromPcBinary(Uint8List bytes) {
    if (!closed) _out.add(bytes);
  }
  void sendPicture() => _picture();

  @override
  int get readyState => closed ? WebSocket.closed : WebSocket.open;

  @override
  StreamSubscription<dynamic> listen(void Function(dynamic event)? onData, {Function? onError, void Function()? onDone, bool? cancelOnError}) =>
      _out.stream.listen(onData, onError: onError, onDone: onDone, cancelOnError: cancelOnError);

  @override
  Future<dynamic> close([int? code, String? reason]) async {
    if (closed) return;
    closed = true;
    await _out.close();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// The phone's clipboard, for tests.
class FakeClipboard implements ClipboardIO {
  String? text;
  final List<String> written = [];
  @override
  Future<String?> readText() async => text;
  @override
  Future<void> writeText(String t) async {
    text = t;
    written.add(t);
  }
}

/// "Save to the gallery" and "copy to the clipboard", for tests.
class FakeSaver implements ScreenshotSaver {
  final List<({String name, Uint8List png})> saved = [];
  final List<({String name, Uint8List png})> copied = [];
  bool ok = true;
  @override
  Future<bool> savePng(Uint8List png, String name) async {
    if (ok) saved.add((name: name, png: png));
    return ok;
  }

  @override
  Future<bool> copyPng(Uint8List png, String name) async {
    if (ok) copied.add((name: name, png: png));
    return ok;
  }
}
