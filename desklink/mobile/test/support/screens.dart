// Screenshots for the pull request / docs: the widget tree rendered to a PNG by the test itself (no device needed).
// They are NOT compared with anything: they only make the screens reviewable. Pictures of the "remote PC" are synthetic.
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show GlobalKey;
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as img;

/// A font with Arabic letters for the tests (the real app uses the phone's own font). null when none is installed.
Future<String?> loadTestFont() async {
  // the icons font of the Flutter SDK (flutter test does not load it by itself)
  final root = Platform.environment['FLUTTER_ROOT'];
  if (root != null) {
    final icons = File('$root/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf');
    if (icons.existsSync()) {
      final l = FontLoader('MaterialIcons')..addFont(Future.value(ByteData.sublistView(icons.readAsBytesSync())));
      await l.load();
    }
  }
  const candidates = [
    '/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',
    '/usr/share/fonts/dejavu/DejaVuSans.ttf',
    '/Library/Fonts/Arial Unicode.ttf',
  ];
  for (final p in candidates) {
    final f = File(p);
    if (f.existsSync()) {
      final loader = FontLoader('TestArabic')..addFont(Future.value(ByteData.sublistView(f.readAsBytesSync())));
      await loader.load();
      return 'TestArabic';
    }
  }
  return null;
}

/// Where the screenshots go: SCREENS_DIR, or build/screens.
Directory screensDir() {
  final d = Directory(Platform.environment['SCREENS_DIR'] ?? 'build/screens');
  d.createSync(recursive: true);
  return d;
}

Future<void> shot(WidgetTester tester, GlobalKey boundary, String name) async {
  await tester.pump(const Duration(milliseconds: 400)); // let button / switch animations finish
  await tester.runAsync(() async {
    final ro = boundary.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final image = await ro.toImage(pixelRatio: 2);
    final bytes = (await image.toByteData(format: ui.ImageByteFormat.png))!;
    File('${screensDir().path}/$name.png').writeAsBytesSync(bytes.buffer.asUint8List());
  });
}

/// A picture that looks like a PC desktop: wallpaper, a window with text lines, a taskbar.
Uint8List desktopJpeg({int w = 960, int h = 540}) {
  final im = img.Image(width: w, height: h);
  for (var y = 0; y < h; y++) {
    for (var x = 0; x < w; x++) {
      im.setPixelRgb(x, y, 20 + (x * 40 ~/ w), 70 + (y * 60 ~/ h), 120 + (x * 80 ~/ w));
    }
  }
  img.fillRect(im, x1: 90, y1: 60, x2: w - 140, y2: h - 110, color: img.ColorRgb8(245, 247, 250));
  img.fillRect(im, x1: 90, y1: 60, x2: w - 140, y2: 96, color: img.ColorRgb8(40, 90, 140));
  for (var i = 0; i < 9; i++) {
    img.fillRect(im, x1: 120, y1: 130 + i * 36, x2: 120 + 420 - (i % 3) * 90, y2: 144 + i * 36, color: img.ColorRgb8(190, 200, 212));
  }
  img.fillRect(im, x1: 600, y1: 130, x2: w - 170, y2: 330, color: img.ColorRgb8(215, 228, 240));
  img.fillRect(im, x1: 0, y1: h - 44, x2: w, y2: h, color: img.ColorRgb8(18, 28, 40));
  for (var i = 0; i < 6; i++) {
    img.fillRect(im, x1: 16 + i * 52, y1: h - 36, x2: 16 + i * 52 + 36, y2: h - 8, color: img.ColorRgb8(80 + i * 20, 150, 200 - i * 20));
  }
  return Uint8List.fromList(img.encodeJpg(im, quality: 85));
}

/// One frame of the widget tree as a bitmap (for the animated demo).
Future<img.Image> grab(WidgetTester tester, GlobalKey boundary, {double pixelRatio = 0.8}) async {
  late img.Image out;
  await tester.runAsync(() async {
    final ro = boundary.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final image = await ro.toImage(pixelRatio: pixelRatio);
    final bytes = (await image.toByteData(format: ui.ImageByteFormat.rawRgba))!;
    out = img.Image.fromBytes(width: image.width, height: image.height, bytes: bytes.buffer, numChannels: 4);
  });
  return out;
}

/// Writes frames as an animated GIF ([ms] per frame; the last one stays [holdMs]).
void writeGif(String name, List<img.Image> frames, {int ms = 70, int holdMs = 900}) {
  final enc = img.GifEncoder(repeat: 0, samplingFactor: 20);
  for (var i = 0; i < frames.length; i++) {
    enc.addFrame(frames[i], duration: ((i == frames.length - 1 ? holdMs : ms) / 10).round());
  }
  File('${screensDir().path}/$name').writeAsBytesSync(enc.finish()!);
}
