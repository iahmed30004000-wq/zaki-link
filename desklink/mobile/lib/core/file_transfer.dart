// File transfer over the UNCHANGED desktop protocol (app/ui/app.js): JSON {t:'file', op: offer|accept|ack|done|cancel, tid, ...}
// and binary frames [u32 peer][u8 2][u32 tid][data]. The phone sends files it picked (it waits for the other PC's owner to press
// "accept") and receives files only after the person taps "accept" here. Nothing is ever written before that, a file is never
// opened or run, and nothing is held in memory beyond one window of pieces.
//
// This class has no Android code in it: the picker and the saving go through [FileIO] (the real one is in platform_io.dart,
// tests use a fake), and sending / the gates are given by the viewer.
import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';

import '../config/defaults.dart';
import '../l10n/ar.dart';

/// A file the person picked: readable in pieces, never loaded whole.
abstract class PickedFile {
  String get name;
  int get size;
  Future<Uint8List> read(int offset, int length);
  Future<void> release();
}

/// Where a received file is being written. [finish] returns the name it was saved under (null: it could not be completed).
abstract class FileSink {
  Future<void> write(Uint8List data);
  Future<String?> finish();
  Future<void> abort();
}

class FileIOException implements Exception {
  const FileIOException(this.code);
  final String code; // 'space' | 'failed'
  @override
  String toString() => 'FileIOException($code)';
}

abstract class FileIO {
  /// The system file picker (several files). Empty when the person cancelled.
  Future<List<PickedFile>> pick();

  /// Files other apps shared to this one («Share -> Zaki Link») that wait to be sent; asking takes them (an empty list the next time).
  Future<List<PickedFile>> takeShared();

  /// Free bytes where received files go; null when unknown.
  Future<int?> freeBytes();

  /// Starts a received file. Throws [FileIOException].
  Future<FileSink> openSink(String name, int size);
}

final _controlChars = RegExp(r'[\u0000-\u001f\u007f\u200e\u200f\u202a-\u202e\u2066-\u2069]');
const _reserved = {
  'CON', 'PRN', 'AUX', 'NUL', //
  'COM1', 'COM2', 'COM3', 'COM4', 'COM5', 'COM6', 'COM7', 'COM8', 'COM9',
  'LPT1', 'LPT2', 'LPT3', 'LPT4', 'LPT5', 'LPT6', 'LPT7', 'LPT8', 'LPT9',
};

/// A name that is safe as a file name on the phone: no folders, no control or direction-override characters, no characters
/// Windows or Android refuse, no trailing dots/spaces, not too long (the extension is kept), never empty.
String sanitizeFileName(String raw, {int max = 120}) {
  var s = raw.split(RegExp(r'[\\/]')).last;
  s = s.replaceAll(_controlChars, '_').replaceAll(RegExp(r'[<>:"|?*]'), '_');
  s = s.replaceAll(RegExp(r'^[. ]+|[. ]+$'), '');
  if (s.runes.length > max) {
    final dot = s.lastIndexOf('.');
    final ext = dot > 0 && s.length - dot <= 12 ? s.substring(dot) : '';
    s = String.fromCharCodes(s.runes.take(max - ext.runes.length)) + ext;
  }
  final stem = s.split('.').first.toUpperCase();
  if (s.isEmpty) return 'file';
  if (_reserved.contains(stem)) return '_$s';
  return s;
}

const _riskyExt = {
  'apk', 'xapk', 'apks', 'exe', 'msi', 'bat', 'cmd', 'scr', 'com', 'pif', 'lnk', 'ps1', 'vbs', 'vbe', 'js', 'jse', 'wsf', 'hta', 'jar', 'reg', 'sh', 'dex', //
};

/// Files that can install or run code: shown with a warning on the accept card.
bool isRiskyName(String name) {
  final base = name.replaceAll(RegExp(r'[. ]+$'), '').toLowerCase();
  final dot = base.lastIndexOf('.');
  return dot >= 0 && _riskyExt.contains(base.substring(dot + 1));
}

enum TransferState {
  offered, // incoming: waiting for the person's answer
  waiting, // outgoing: waiting for the other PC's owner
  active,
  done, // outgoing: every piece sent
  saved, // incoming: complete and saved
  failed,
  canceled,
  declined,
}

class FileTransfer {
  FileTransfer({required this.tid, required this.out, required this.name, required this.size});
  final int tid;
  final bool out;
  final String name;
  final int size;
  int done = 0; // outgoing: sent; incoming: written to the file
  int got = 0; // incoming: received (written or queued to be)
  int acked = 0; // outgoing: what the other side confirmed
  int ackedSent = 0; // incoming: what we confirmed
  TransferState state = TransferState.waiting;
  String? savedName;
  PickedFile? source;
  FileSink? sink;
  Future<void> queue = Future.value();
  Timer? timer;
  DateTime progressAt = DateTime.now();
  bool finished = false;
  bool accepting = false; // the person tapped accept and the file is being opened: a second tap does nothing
  bool get risky => isRiskyName(name);
  bool get open => !finished && state != TransferState.done && state != TransferState.saved;
  double get fraction => size == 0 ? 1 : (done / size).clamp(0, 1).toDouble();
}

class FileTransfers extends ChangeNotifier {
  FileTransfers({
    required this.io,
    required this.blocked,
    required this.maxBytes,
    required this.sendJson,
    required this.sendChunk,
    required this.say,
    required this.touching,
    Duration? offerWait,
    Duration? stall,
  }) : _offerWait = offerWait ?? Duration(seconds: kFile.offerWaitSec),
       _stall = stall ?? Duration(seconds: kFile.stallSec);

  final FileIO io;

  /// null when files may move right now, else the l10n key of the reason (setting off, no permission, link down ...).
  final String? Function() blocked;
  final int Function() maxBytes;
  final void Function(Map<String, Object?> m) sendJson; // the viewer adds `to`
  final void Function(int tid, Uint8List data) sendChunk; // the viewer builds the binary frame
  final void Function(String text, {bool error, int seconds}) say;
  final bool Function() touching; // a finger is on the screen: leave room for the mouse
  final Duration _offerWait, _stall;

  final Map<int, FileTransfer> _byTid = {};
  final List<FileTransfer> _items = [];
  static const _keep = 12; // finished entries kept in the list
  static const _waitingOutMax = 20; // our offers the other side has not answered yet (each holds an open file)

  List<FileTransfer> get items => List.unmodifiable(_items);
  List<FileTransfer> get offers => [for (final x in _items) if (x.state == TransferState.offered) x];
  bool get busy => _items.any((x) => x.open);

  int _newTid() {
    final r = Random.secure();
    for (;;) {
      final v = r.nextInt(0xffffffff) + 1;
      if (!_byTid.containsKey(v)) return v;
    }
  }

  void _add(FileTransfer x) {
    _byTid[x.tid] = x;
    _items.add(x);
    notifyListeners();
  }

  void _end(FileTransfer x, TransferState st) {
    x.finished = true;
    x.state = st;
    x.timer?.cancel();
    x.timer = null;
    _byTid.remove(x.tid);
    final src = x.source;
    x.source = null;
    if (src != null) unawaited(src.release().catchError((_) {}));
    final sink = x.sink;
    if (sink != null && st != TransferState.saved) {
      x.sink = null;
      unawaited(sink.abort().catchError((_) {}));
    }
    // keep only the latest finished entries
    final done = _items.where((e) => !e.open).toList();
    for (var i = 0; i < done.length - _keep; i++) {
      _items.remove(done[i]);
    }
    notifyListeners();
  }

  void _cancelToPeer(int tid) => sendJson({'t': 'file', 'op': 'cancel', 'tid': tid});

  void _armOfferTimer(FileTransfer x) {
    x.timer?.cancel();
    x.timer = Timer(_offerWait, () {
      if (x.finished) return;
      _cancelToPeer(x.tid);
      say(t(x.out ? 'file_no_answer' : 'file_offer_expired'), error: true);
      _end(x, x.out ? TransferState.failed : TransferState.declined);
    });
  }

  void _fail(FileTransfer x, {String key = 'file_failed'}) {
    if (x.finished) return;
    _cancelToPeer(x.tid);
    say(t(key, {'name': x.name}), error: true);
    _end(x, TransferState.failed);
  }

  // ------------------------------------------------------------------ sending (phone -> PC)
  /// "Send a file": the system picker, then an offer per file. The other PC's owner must accept each one.
  Future<void> sendPicked() async {
    final why = blocked();
    if (why != null) return say(t(why), error: true);
    final List<PickedFile> files;
    try {
      files = await io.pick();
    } catch (_) {
      return say(t('file_pick_failed'), error: true);
    }
    offerFiles(files);
  }

  /// Offers files that are already open (the picker's, or what another app shared): the other side's owner must accept each one.
  /// What cannot go now is released and said.
  int offerFiles(List<PickedFile> files) {
    var offered = 0;
    for (final f in files) {
      // a name another app chose is cleaned before it is shown or sent; no more than a few offers wait at once
      if (_items.where((e) => e.out && e.state == TransferState.waiting).length >= _waitingOutMax) {
        say(t('file_blocked_now', {'name': f.name}), error: true);
        unawaited(f.release().catchError((_) {}));
        continue;
      }
      if (blocked() != null || f.size > maxBytes() || f.size < 0) {
        say(t(f.size > maxBytes() ? 'file_too_big' : 'file_blocked_now', {'name': f.name}), error: true);
        unawaited(f.release().catchError((_) {}));
        continue;
      }
      final x = FileTransfer(tid: _newTid(), out: true, name: sanitizeFileName(f.name, max: kFile.nameMax), size: f.size)..source = f;
      _add(x);
      sendJson({'t': 'file', 'op': 'offer', 'tid': x.tid, 'name': x.name, 'size': x.size});
      _armOfferTimer(x);
      offered++;
    }
    return offered;
  }

  Future<void> _stream(FileTransfer x) async {
    final src = x.source;
    if (src == null) return;
    x.progressAt = DateTime.now();
    try {
      var off = 0;
      while (off < x.size && !x.finished) {
        while (off - x.acked >= kFile.windowBytes && !x.finished) {
          if (DateTime.now().difference(x.progressAt) > _stall) return _fail(x);
          await Future<void>.delayed(const Duration(milliseconds: 8));
        }
        if (x.finished) return;
        if (blocked() != null) return _fail(x);
        if (touching()) await Future<void>.delayed(Duration(milliseconds: kFile.touchPauseMs));
        final len = min(kFile.chunkBytes, x.size - off);
        final data = await src.read(off, len);
        if (x.finished) return;
        if (data.length != len) throw const FileIOException('failed');
        sendChunk(x.tid, data);
        off += len;
        x.done = off;
        x.progressAt = DateTime.now();
        notifyListeners();
      }
      if (x.finished) return;
      sendJson({'t': 'file', 'op': 'done', 'tid': x.tid});
      x.done = x.size;
      say(t('file_sent', {'name': x.name}));
      _end(x, TransferState.done);
    } catch (_) {
      _fail(x);
    }
  }

  // ------------------------------------------------------------------ messages from the other PC
  void onMessage(Map<String, dynamic> m) {
    final rawTid = m['tid'];
    if (rawTid is! num) return;
    final tid = rawTid.toInt() & 0xffffffff;
    if (m['op'] == 'offer') return _onOffer(tid, m);
    final x = _byTid[tid];
    if (x == null || x.finished) return;
    switch (m['op']) {
      case 'accept':
        if (x.out && x.state == TransferState.waiting) {
          x.timer?.cancel();
          x.state = TransferState.active;
          notifyListeners();
          unawaited(_stream(x));
        }
      case 'ack':
        final got = m['done'];
        if (x.out && got is num && got.toInt() > x.acked && got.toInt() <= x.done) {
          x.acked = got.toInt();
          x.progressAt = DateTime.now();
        }
      case 'cancel':
        say(t(x.out ? 'file_peer_canceled_out' : 'file_peer_canceled_in', {'name': x.name}), error: true);
        _end(x, TransferState.canceled);
      case 'done':
        if (!x.out && x.state == TransferState.active) unawaited(_finishIncoming(x));
    }
  }

  void _onOffer(int tid, Map<String, dynamic> m) {
    final why = blocked();
    if (why != null) {
      _cancelToPeer(tid);
      return say(t(why), error: true);
    }
    final size = m['size'];
    final name = m['name'];
    if (m['set'] != null) {
      _cancelToPeer(tid);
      return say(t('file_set_declined'), error: true);
    }
    if (_byTid.containsKey(tid) || name is! String || name.trim().isEmpty || size is! int || size < 0) return _cancelToPeer(tid);
    final clean = sanitizeFileName(name, max: kFile.nameMax);
    if (size > maxBytes()) {
      _cancelToPeer(tid);
      return say(t('file_too_big_in', {'name': clean}), error: true);
    }
    if (offers.length >= kFile.pendingOffersMax) return _cancelToPeer(tid);
    final x = FileTransfer(tid: tid, out: false, name: clean, size: size)..state = TransferState.offered;
    _add(x);
    _armOfferTimer(x); // the banner over the screen (and the Files entry) show it; nothing else to say
  }

  // ------------------------------------------------------------------ the person's answers
  Future<void> accept(int tid) async {
    final x = _byTid[tid];
    if (x == null || x.out || x.state != TransferState.offered || x.accepting) return;
    x.accepting = true;
    final why = blocked();
    if (why != null) {
      _cancelToPeer(tid);
      say(t(why), error: true);
      return _end(x, TransferState.declined);
    }
    x.timer?.cancel();
    try {
      final free = await io.freeBytes();
      if (free != null && free < x.size + kFile.spareBytes) throw const FileIOException('space');
      final sink = await io.openSink(x.name, x.size);
      if (x.finished) {
        unawaited(sink.abort().catchError((_) {}));
        return;
      }
      x.sink = sink;
    } catch (e) {
      if (x.finished) return;
      _cancelToPeer(tid);
      say(t(e is FileIOException && e.code == 'space' ? 'file_no_space' : 'file_failed', {'name': x.name}), error: true);
      return _end(x, TransferState.failed);
    }
    x.state = TransferState.active;
    x.progressAt = DateTime.now();
    _armStall(x);
    sendJson({'t': 'file', 'op': 'accept', 'tid': tid});
    notifyListeners();
  }

  void _armStall(FileTransfer x) {
    x.timer?.cancel();
    x.timer = Timer.periodic(_stall ~/ 4, (_) {
      if (x.finished) return;
      if (DateTime.now().difference(x.progressAt) > _stall) _fail(x);
    });
  }

  /// The person said no (or [cancel] on one in progress).
  void decline(int tid) {
    final x = _byTid[tid];
    if (x == null || x.out || x.state != TransferState.offered) return;
    _cancelToPeer(tid);
    _end(x, TransferState.declined);
  }

  void cancel(int tid) {
    final x = _byTid[tid];
    if (x == null || x.finished) return;
    _cancelToPeer(tid);
    _end(x, TransferState.canceled);
  }

  /// The session ended or the line dropped: nothing carries on (a piece sent into a dead socket would corrupt the file).
  void cancelAll({bool notify = true}) {
    for (final x in List.of(_items)) {
      if (!x.open) continue;
      if (notify) _cancelToPeer(x.tid);
      _end(x, TransferState.canceled);
    }
  }

  // ------------------------------------------------------------------ binary pieces (kind 2)
  /// A whole binary frame: [u32 peer][u8 2][u32 tid][data].
  void onChunk(Uint8List frame) {
    if (frame.length < 9) return;
    final tid = ByteData.sublistView(frame).getUint32(5);
    final x = _byTid[tid];
    if (x == null || x.out || x.state != TransferState.active || x.finished) return;
    final data = Uint8List.sublistView(frame, 9);
    final sink = x.sink;
    if (sink == null) return;
    if (x.got + data.length > x.size) return _fail(x); // more than it offered
    x.progressAt = DateTime.now();
    x.got += data.length;
    final expectEnd = x.got; // pieces arrive in order and are written in order
    x.queue = x.queue
        .then((_) => sink.write(data))
        .then((_) {
          if (x.finished) return;
          x.done = expectEnd;
          if (x.done - x.ackedSent >= kFile.ackEveryBytes) {
            x.ackedSent = x.done;
            sendJson({'t': 'file', 'op': 'ack', 'tid': x.tid, 'done': x.done});
          }
          notifyListeners();
        })
        .catchError((Object _) {
          _fail(x);
        });
  }

  Future<void> _finishIncoming(FileTransfer x) async {
    await x.queue;
    if (x.finished) return;
    if (x.done != x.size) return _fail(x);
    final sink = x.sink;
    String? saved;
    try {
      saved = await sink?.finish();
    } catch (_) {
      saved = null;
    }
    if (x.finished) return;
    if (saved == null) return _fail(x);
    x.sink = null;
    x.savedName = saved;
    say(t('file_saved', {'name': saved}), seconds: 4);
    _end(x, TransferState.saved);
  }

  @override
  void dispose() {
    for (final x in _items) {
      x.timer?.cancel();
    }
    super.dispose();
  }
}
