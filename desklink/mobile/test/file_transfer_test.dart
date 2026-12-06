// The file-transfer logic without any relay or Android: names, risky files, expiry, the limits of the inbox.
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:zaki_link_mobile/core/file_transfer.dart';

import 'support/fake_file_io.dart';

void main() {
  group('sanitizeFileName', () {
    test('keeps only the last part of a path and removes what Windows or Android refuse', () {
      expect(sanitizeFileName(r'C:\Users\x\..\secret/report.pdf'), 'report.pdf');
      expect(sanitizeFileName('../../etc/passwd'), 'passwd');
      expect(sanitizeFileName('a<b>c:d"e|f?g*h.txt'), 'a_b_c_d_e_f_g_h.txt');
      expect(sanitizeFileName('tab\there\u0000.txt'), 'tab_here_.txt');
    });
    test('direction overrides cannot disguise an extension', () {
      final n = sanitizeFileName('photo\u202Egpj.exe');
      expect(n.contains('\u202E'), isFalse);
      expect(n, 'photo_gpj.exe');
    });
    test('trailing dots and spaces go, reserved names are prefixed, empty becomes file', () {
      expect(sanitizeFileName('name. . '), 'name');
      expect(sanitizeFileName('CON'), '_CON');
      expect(sanitizeFileName('nul.txt'), '_nul.txt');
      expect(sanitizeFileName('...'), 'file');
      expect(sanitizeFileName(''), 'file');
      expect(sanitizeFileName('/'), 'file');
    });
    test('a long name is cut but keeps its extension', () {
      final n = sanitizeFileName('${'x' * 300}.pdf', max: 50);
      expect(n.length, 50);
      expect(n.endsWith('.pdf'), isTrue);
    });
  });

  test('risky files (they can install or run code) are recognised, also when disguised with trailing dots', () {
    for (final n in ['setup.apk', 'Run.EXE', 'a.bat', 'x.js', 'x.ps1', 'pic.jpg.apk', 'a.apk.']) {
      expect(isRiskyName(n), isTrue, reason: n);
    }
    for (final n in ['photo.jpg', 'doc.pdf', 'notes.txt', 'apk', 'a.apks.txt']) {
      expect(isRiskyName(n), isFalse, reason: n);
    }
  });

  group('FileTransfers', () {
    late FakeFileIO io;
    late List<Map<String, Object?>> sent;
    late List<String> said;
    String? blockedBy;
    late FileTransfers f;

    FileTransfers make({Duration? offerWait, Duration? stall}) => FileTransfers(
      io: io,
      blocked: () => blockedBy,
      maxBytes: () => 1000000,
      sendJson: sent.add,
      sendChunk: (tid, data) {},
      say: (text, {bool error = false, int seconds = 3}) => said.add(text),
      touching: () => false,
      offerWait: offerWait,
      stall: stall,
    );

    setUp(() {
      io = FakeFileIO();
      sent = [];
      said = [];
      blockedBy = null;
      f = make();
    });
    tearDown(() => f.dispose());

    Map<String, dynamic> offer(int tid, {String name = 'a.txt', Object? size = 10, Map<String, dynamic> extra = const {}}) => {'op': 'offer', 'tid': tid, 'name': name, 'size': size, ...extra};

    test('a bad offer (no name, negative or non-numeric size, duplicate id) is answered with cancel and creates nothing', () {
      f.onMessage(offer(1, name: ''));
      f.onMessage(offer(2, size: -5));
      f.onMessage(offer(3, size: 'big'));
      f.onMessage({'op': 'offer', 'tid': 4, 'size': 1});
      expect(f.items, isEmpty);
      expect(sent.where((m) => m['op'] == 'cancel').map((m) => m['tid']), [1, 2, 3, 4]);
      f.onMessage(offer(9));
      f.onMessage(offer(9));
      expect(f.offers.length, 1);
      expect(sent.where((m) => m['op'] == 'cancel' && m['tid'] == 9).length, 1, reason: 'the duplicate is declined, the first stays');
    });

    test('messages for an unknown transfer are ignored (no crash, nothing sent)', () {
      f.onMessage({'op': 'accept', 'tid': 77});
      f.onMessage({'op': 'ack', 'tid': 77, 'done': 5});
      f.onMessage({'op': 'done', 'tid': 77});
      f.onMessage({'op': 'cancel', 'tid': 77});
      f.onMessage({'op': 'offer'});
      f.onChunk(Uint8List(5));
      f.onChunk(Uint8List(20));
      expect(sent, isEmpty);
    });

    test('an offer nobody answers expires and the other PC is told', () async {
      f.dispose();
      f = make(offerWait: const Duration(milliseconds: 60));
      f.onMessage(offer(5));
      expect(f.offers.length, 1);
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(f.offers, isEmpty);
      expect(f.items.single.state, TransferState.declined);
      expect(sent.where((m) => m['op'] == 'cancel' && m['tid'] == 5), isNotEmpty);
    });

    test('accepting after the gates closed (setting turned off meanwhile) declines instead', () async {
      f.onMessage(offer(6));
      blockedBy = 'file_off';
      await f.accept(6);
      expect(io.sinks, isEmpty);
      expect(sent.where((m) => m['op'] == 'accept'), isEmpty);
      expect(sent.where((m) => m['op'] == 'cancel' && m['tid'] == 6), isNotEmpty);
    });

    test('a double tap on accept opens one file only', () async {
      f.onMessage(offer(8));
      await Future.wait([f.accept(8), f.accept(8)]);
      expect(io.sinks.length, 1);
      expect(sent.where((m) => m['op'] == 'accept').length, 1);
    });

    test('a file that cannot be opened fails cleanly: the PC is told, nothing is left', () async {
      io.openError = const FileIOException('failed');
      f.onMessage(offer(10));
      await f.accept(10);
      expect(f.items.single.state, TransferState.failed);
      expect(sent.where((m) => m['op'] == 'cancel'), isNotEmpty);
    });

    test('a transfer that stops moving is abandoned and its partial file removed', () async {
      f.dispose();
      f = make(stall: const Duration(milliseconds: 200));
      f.onMessage(offer(11, size: 1000));
      await f.accept(11);
      expect(f.items.single.state, TransferState.active);
      await Future<void>.delayed(const Duration(milliseconds: 600));
      expect(f.items.single.state, TransferState.failed);
      expect(io.sinks.single.aborted, isTrue);
      expect(sent.where((m) => m['op'] == 'cancel' && m['tid'] == 11), isNotEmpty);
    });

    test('cancelAll (session ended / line lost) cancels everything open and tells the PC only when it can', () async {
      f.onMessage(offer(12, size: 100));
      f.onMessage(offer(13, size: 100));
      await f.accept(12);
      sent.clear();
      f.cancelAll(notify: false);
      expect(sent, isEmpty, reason: 'the line is down: nothing can be sent');
      expect(f.items.every((x) => x.state == TransferState.canceled), isTrue);
      expect(io.sinks.single.aborted, isTrue);
      expect(f.busy, isFalse);
    });

    test('the offer carries the file\'s risk flag so the card can warn', () {
      f.onMessage(offer(14, name: 'update.apk'));
      expect(f.offers.single.risky, isTrue);
    });
  });
}
