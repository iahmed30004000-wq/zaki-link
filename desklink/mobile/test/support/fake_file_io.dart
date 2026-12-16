// The phone's file picker and the folder received files are saved in, for tests: everything stays in memory.
import 'dart:typed_data';

import 'package:zaki_link_mobile/core/file_transfer.dart';

class FakePicked implements PickedFile {
  FakePicked(this.name, this.bytes);
  @override
  final String name;
  final Uint8List bytes;
  bool released = false;
  int reads = 0;
  @override
  int get size => bytes.length;
  @override
  Future<Uint8List> read(int offset, int length) async {
    reads++;
    final end = offset + length > bytes.length ? bytes.length : offset + length;
    return Uint8List.sublistView(bytes, offset, end);
  }

  @override
  Future<void> release() async => released = true;
}

class FakeSink implements FileSink {
  FakeSink(this.name, this.expected);
  final String name;
  final int expected;
  final List<int> data = [];
  bool finished = false, aborted = false;
  @override
  Future<void> write(Uint8List d) async => data.addAll(d);
  @override
  Future<String?> finish() async {
    finished = true;
    return name;
  }

  @override
  Future<void> abort() async => aborted = true;
}

class FakeFileIO implements FileIO {
  List<FakePicked> toPick = [];
  int pickCalls = 0;
  int? free; // null: unknown
  Object? openError; // thrown by openSink
  final List<FakeSink> sinks = [];

  @override
  Future<List<PickedFile>> pick() async {
    pickCalls++;
    final r = toPick;
    toPick = [];
    return r;
  }

  List<FakePicked> shared = [];
  @override
  Future<List<PickedFile>> takeShared() async {
    final r = shared;
    shared = [];
    return r;
  }

  @override
  Future<int?> freeBytes() async => free;

  @override
  Future<FileSink> openSink(String name, int size) async {
    final e = openError;
    if (e != null) throw e;
    final s = FakeSink(name, size);
    sinks.add(s);
    return s;
  }
}

/// A repeatable byte pattern, so a wrong order or a lost piece shows up as a different file.
Uint8List patternBytes(int n) => Uint8List.fromList(List.generate(n, (i) => (i * 31 + i ~/ 251) & 0xff));
