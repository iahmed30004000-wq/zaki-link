// A stand-in for the desktop app's HOST side, speaking the relay protocol the way app/ui/app.js does: register, challenge,
// check the HMAC, accept (or reject), then send pictures and read what the viewer sends. It keeps every message.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:image/image.dart' as img;
import 'package:zaki_link_mobile/core/protocol.dart';

Uint8List sampleJpeg({int w = 64, int h = 48, int shade = 120}) {
  final im = img.Image(width: w, height: h);
  img.fill(im, color: img.ColorRgb8(shade, 60, 200 - shade ~/ 2));
  return Uint8List.fromList(img.encodeJpg(im, quality: 80));
}

class FakeHost {
  FakeHost(this.url, {this.id = 555000111, this.password = 'ABCD1234', this.control = true, this.files = false, this.acceptDelay = Duration.zero});
  final String url;
  final int id;
  String password;
  bool control;
  bool files; // the owner allowed file transfer for this session
  Duration acceptDelay;
  String name = 'مكتب';
  WebSocket? ws;
  final List<Map<String, dynamic>> got = [];
  final List<Uint8List> gotBinary = [];
  final _waiters = <({bool Function(Map<String, dynamic>) test, Completer<Map<String, dynamic>> c})>[];
  int? viewerId;
  String? lastNonce;
  String? rejectWith; // when set, answer the auth with this reject reason instead of accepting
  bool updating = false; // answer `incoming` with reject updating
  // restart + return (what app/ui/app.js does): after an accept it hands out a one-time token, a returning phone proves it with
  // the key 'RT:<token>' instead of the password, a restart request is answered by [restartAnswer]
  bool issueReturn = true;
  String? returnToken; // the last one handed out
  String? acceptToken; // the one this host will accept (once) instead of the password
  bool usedToken = false;
  String restartAnswer = 'ok'; // 'ok' | 'denied' | 'failed' | 'save' | 'none'
  bool restartAutostart = true;
  String? blankDeny; // when set, a `blank on` is answered with blank_denied and this reason
  bool blankOn = false; // what this stand-in PC has done: the screen is hidden
  // «ثق بهالجهاز» (app/ui/trust-gate.js): with [offerTrust] the PC hands out a long-lived key after a password accept; a returning
  // phone proves it with 'TT:<key>' instead of the password (not one-time; [acceptTrust] = null is what a revoke does)
  bool offerTrust = false;
  String? trustToken; // the last one handed out
  String? acceptTrust;
  int trustUses = 0;
  static var _tokenN = 0; // across hosts: a new app instance never repeats a token

  Future<void> start() async {
    ws = await WebSocket.connect(url);
    ws!.listen((d) {
      if (d is String) {
        final m = jsonDecode(d) as Map<String, dynamic>;
        got.add(m);
        _handle(m);
        for (final w in List.of(_waiters)) {
          if (w.test(m)) {
            _waiters.remove(w);
            w.c.complete(m);
          }
        }
      } else {
        gotBinary.add(Uint8List.fromList(d as List<int>));
      }
    });
    send({'t': 'register', 'id': id, 'key': 'host-key-0123456789abcdef0123456789'});
    await next((m) => m['t'] == 'registered');
  }

  void send(Map<String, Object?> m) => ws!.add(jsonEncode(m));

  void _handle(Map<String, dynamic> m) {
    switch (m['t']) {
      case 'incoming':
        viewerId = m['from'] as int;
        if (updating) {
          send({'t': 'reject', 'to': viewerId, 'reason': 'updating'});
          return;
        }
        lastNonce = 'nonce-${DateTime.now().microsecondsSinceEpoch}';
        send({'t': 'challenge', 'to': viewerId, 'nonce': lastNonce});
      case 'auth':
        final tokOk = acceptToken != null && m['mac'] == hmacHex('RT:$acceptToken', lastNonce!);
        if (tokOk) {
          acceptToken = null; // one time only
          usedToken = true;
        }
        final trustOk = acceptTrust != null && m['mac'] == hmacHex('TT:$acceptTrust', lastNonce!);
        if (trustOk) trustUses++;
        final ok = tokOk || trustOk || m['mac'] == hmacHex(normPw(password), lastNonce!);
        Future<void>.delayed(acceptDelay, () {
          if (!ok) {
            send({'t': 'reject', 'to': viewerId, 'reason': 'bad_password'});
          } else if (rejectWith != null) {
            send({'t': 'reject', 'to': viewerId, 'reason': rejectWith});
          } else {
            send({
              't': 'accept',
              'to': viewerId,
              'perms': {'control': control, 'files': files},
              'screens': [
                {'index': 0, 'width': 1920, 'height': 1080, 'primary': true},
                {'index': 1, 'width': 1280, 'height': 1024, 'primary': false},
              ],
              'name': name,
              'caps': {'fa': true, 'aq': true},
            });
            if (offerTrust && !trustOk && !tokOk) {
              trustToken = (('${id}t${++_tokenN}').codeUnits.fold<String>('', (a, b) => a + b.toRadixString(16))).padRight(64, 'b').substring(0, 64);
              acceptTrust = trustToken;
              send({'t': 'ctrl', 'to': viewerId, 'op': 'trust', 'token': trustToken});
            }
            if (issueReturn) {
              returnToken = (('${id}x${++_tokenN}').codeUnits.fold<String>('', (a, b) => a + b.toRadixString(16))).padRight(64, 'a').substring(0, 64);
              send({'t': 'ctrl', 'to': viewerId, 'op': 'return', 'token': returnToken, 'minutes': 15});
            }
          }
        });
      case 'ctrl':
        final op = m['op'];
        if (op == 'blank') {
          if (m['on'] == true && blankDeny != null) {
            send({'t': 'ctrl', 'to': viewerId, 'op': 'blank_denied', 'reason': blankDeny});
          } else {
            blankOn = m['on'] == true;
            send({'t': 'ctrl', 'to': viewerId, 'op': 'blank_ok', 'on': blankOn});
          }
        }
        if ((op == 'restart' || op == 'restart_app') && restartAnswer != 'none') {
          final what = op == 'restart' ? 'pc' : 'app';
          switch (restartAnswer) {
            case 'ok':
              send({'t': 'ctrl', 'to': viewerId, 'op': 'restart_ok', 'what': what, 'force': m['force'] == true, 'minutes': 30, 'autostart': restartAutostart});
            case 'denied':
              send({'t': 'ctrl', 'to': viewerId, 'op': 'restart_denied', 'what': what, 'reason': 'disabled'});
            case 'save':
              send({'t': 'ctrl', 'to': viewerId, 'op': 'restart_failed', 'what': what, 'reason': 'save'});
            default:
              send({'t': 'ctrl', 'to': viewerId, 'op': 'restart_failed', 'what': what, 'reason': 'failed'});
          }
        }
    }
  }

  /// the next message that satisfies [test] (already received ones do not count unless [fromStart])
  Future<Map<String, dynamic>> next(bool Function(Map<String, dynamic>) test, {bool fromStart = false, Duration timeout = const Duration(seconds: 8)}) {
    if (fromStart) {
      for (final m in got) {
        if (test(m)) return Future.value(m);
      }
    }
    final c = Completer<Map<String, dynamic>>();
    _waiters.add((test: test, c: c));
    return c.future.timeout(timeout, onTimeout: () => throw TimeoutException('no such message from the viewer; got: ${got.map((e) => e['t']).toList()}'));
  }

  List<Map<String, dynamic>> inputs([String? k]) => got.where((m) => m['t'] == 'input' && (k == null || m['k'] == k)).toList();
  /// file messages from the viewer (offer / accept / ack / done / cancel)
  List<Map<String, dynamic>> fileMsgs([String? op]) => got.where((m) => m['t'] == 'file' && (op == null || m['op'] == op)).toList();

  /// the file pieces the viewer sent: [peer][2][tid][data] -> (tid, data)
  List<({int tid, Uint8List data})> pieces() => [
    for (final b in gotBinary)
      if (b.length >= 9 && b[4] == 2) (tid: ByteData.sublistView(b).getUint32(5), data: Uint8List.sublistView(b, 9)),
  ];

  /// a piece of a file for the viewer: [u32 peer id][u8 kind=2][u32 tid][data]
  void sendPiece(int tid, Uint8List data) {
    final b = BytesBuilder()
      ..add((ByteData(4)..setUint32(0, viewerId!)).buffer.asUint8List())
      ..addByte(2)
      ..add((ByteData(4)..setUint32(0, tid)).buffer.asUint8List())
      ..add(data);
    ws!.add(b.toBytes());
  }

  List<Map<String, dynamic>> ctrls([String? op]) => got.where((m) => m['t'] == 'ctrl' && (op == null || m['op'] == op)).toList();

  /// a picture frame: [u32 peer id][u8 kind=1][jpeg]
  void sendJpeg(Uint8List jpeg) {
    final b = BytesBuilder()
      ..add((ByteData(4)..setUint32(0, viewerId!)).buffer.asUint8List())
      ..addByte(1)
      ..add(jpeg);
    ws!.add(b.toBytes());
  }

  Future<void> close() async => ws?.close();
}
