// The remote screen: the decoded picture, zoomed / panned locally, the virtual pointer, and the touch input.
import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/gestures.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';

/// Where a picture of [w] x [h] sits when it fits [area] (letterboxed, centred).
Rect fitRect(Rect area, double w, double h) {
  if (w <= 0 || h <= 0) return area;
  final k = (area.width / w) < (area.height / h) ? area.width / w : area.height / h;
  final fw = w * k, fh = h * k;
  return Rect.fromLTWH(area.left + (area.width - fw) / 2, area.top + (area.height - fh) / 2, fw, fh);
}

class ScreenView extends StatefulWidget {
  const ScreenView({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<ScreenView> createState() => _ScreenViewState();
}

class _ScreenViewState extends State<ScreenView> {
  final Stopwatch _clock = Stopwatch()..start();
  Timer? _longTimer;
  Size _last = Size.zero;
  ui.Size _pic = const ui.Size(16, 9);

  ViewerController get c => widget.controller;
  double get _now => _clock.elapsedMicroseconds / 1000.0;

  @override
  void initState() {
    super.initState();
    c.listenGestures(_onGesture);
  }

  void _onGesture(GestureEvent e) {
    if (e is Down && c.settings.haptics) HapticFeedback.selectionClick();
  }

  @override
  void dispose() {
    _longTimer?.cancel();
    super.dispose();
  }

  void _layout(Size size) {
    final vp = Offset.zero & size;
    final img = c.frame;
    if (img != null) _pic = ui.Size(img.width.toDouble(), img.height.toDouble());
    final pic = fitRect(vp, _pic.width, _pic.height);
    c.viewportBox = () => vp;
    c.pictureBox = () => pic;
    if (img != null) scheduleMicrotask(c.applyPendingFit);
    if (size != _last) {
      _last = size;
      final v = c.gestures.view;
      // re-clamp the zoom for the new size (rotation, keyboard)
      scheduleMicrotask(() => c.gestures.setView(v.scale, v.tx, v.ty));
    }
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: c,
      builder: (context, _) => LayoutBuilder(builder: (context, box) {
        _layout(Size(box.maxWidth, box.maxHeight));
        final s = c.sess;
        final protectedDesk = s?.protectedDesk == true;
        return Listener(
          behavior: HitTestBehavior.opaque,
          onPointerDown: (e) {
            c.gestures.pointerDown(e.pointer, e.localPosition.dx, e.localPosition.dy, _now);
            _longTimer ??= Timer(Duration(milliseconds: c.settings.longMs + 20), () {
              _longTimer = null;
              c.gestures.tick(_now);
            });
          },
          onPointerMove: (e) => c.gestures.pointerMove(e.pointer, e.localPosition.dx, e.localPosition.dy, _now),
          onPointerUp: (e) {
            _longTimer?.cancel();
            _longTimer = null;
            c.gestures.pointerUp(e.pointer, e.localPosition.dx, e.localPosition.dy, _now);
          },
          onPointerCancel: (_) {
            _longTimer?.cancel();
            _longTimer = null;
            c.gestures.cancel();
          },
          child: ColoredBox(
            color: kStageColor,
            child: Stack(fit: StackFit.expand, children: [
              CustomPaint(painter: _ScreenPainter(c.frame, c.gestures.drawn(), protectedDesk, c.frameCount)),
              if (c.frame == null && !protectedDesk)
                Center(
                  child: Column(mainAxisSize: MainAxisSize.min, children: [
                    const SizedBox(width: 28, height: 28, child: CircularProgressIndicator(strokeWidth: 3)),
                    const SizedBox(height: 12),
                    Text(t('waiting_screen'), style: const TextStyle(color: kMutedColor)),
                  ]),
                ),
              if (c.frame != null)
                for (final o in c.others) _GhostPointer(peer: o, drawn: c.gestures.drawn(), size: c.settings.pointerSize, label: !c.noLabels),
              if (c.settings.showPointer && c.gestures.mode == TouchMode.trackpad && c.canControl && c.frame != null)
                CustomPaint(painter: PointerPainter(c.gestures.drawn(), c.gestures.cursor.x, c.gestures.cursor.y, c.settings.pointerSize)),
            ]),
          ),
        );
      }),
    );
  }
}

class _ScreenPainter extends CustomPainter {
  _ScreenPainter(this.image, this.dest, this.blurred, this.version);
  final ui.Image? image;
  final Rect dest;
  final bool blurred;
  final int version;

  @override
  void paint(Canvas canvas, Size size) {
    final img = image;
    if (img == null) return;
    final paint = Paint()..filterQuality = FilterQuality.medium;
    if (blurred) paint.imageFilter = ui.ImageFilter.blur(sigmaX: 14, sigmaY: 14);
    canvas.save();
    canvas.clipRect(Offset.zero & size);
    canvas.drawImageRect(img, Rect.fromLTWH(0, 0, img.width.toDouble(), img.height.toDouble()), dest, paint);
    if (blurred) canvas.drawRect(dest, Paint()..color = const Color(0x73000000));
    canvas.restore();
  }

  @override
  bool shouldRepaint(_ScreenPainter old) => old.version != version || old.dest != dest || old.blurred != blurred || !identical(old.image, image);
}

/// The pointer arrow with its tip at [tip]; [size] 1 is the standard arrow (about 24 px tall), the person's choice scales it.
Path pointerPath(Offset tip, double size) {
  Offset at(double dx, double dy) => Offset(tip.dx + dx * size, tip.dy + dy * size);
  final pts = [at(0, 0), at(0, 20), at(5, 15), at(9, 24), at(12, 23), at(8, 14), at(15, 14)];
  return Path()..addPolygon(pts, true);
}

/// The virtual pointer of trackpad mode: an arrow with a light outline, [size] times the standard one.
class PointerPainter extends CustomPainter {
  PointerPainter(this.drawn, this.x, this.y, this.size);
  final Rect drawn;
  final double x, y, size;

  @override
  void paint(Canvas canvas, Size canvasSize) {
    final p = Offset(drawn.left + x * drawn.width, drawn.top + y * drawn.height);
    final path = pointerPath(p, size);
    canvas.drawPath(path, Paint()..color = const Color(0xFFFFFFFF));
    canvas.drawPath(path, Paint()..color = const Color(0xFF000000)..style = PaintingStyle.stroke..strokeWidth = 1.4);
  }

  @override
  bool shouldRepaint(PointerPainter old) => old.x != x || old.y != y || old.drawn != drawn || old.size != size;
}

/// Another viewer's pointer (more than one mouse): an arrow in its colour with its name, where it is on the shared screen.
class _GhostPointer extends StatelessWidget {
  _GhostPointer({required this.peer, required this.drawn, required this.size, required this.label}) : super(key: ValueKey('ghost-${peer.id}'));
  final Peer peer;
  final Rect drawn;
  final double size;
  final bool label;

  @override
  Widget build(BuildContext context) {
    final at = Offset(drawn.left + peer.x * drawn.width, drawn.top + peer.y * drawn.height);
    return Positioned(
      left: at.dx,
      top: at.dy,
      child: IgnorePointer(
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            CustomPaint(size: Size(16 * size, 24 * size), painter: _GhostPainter(peer.color, size)),
            if (label && peer.name.isNotEmpty)
              Positioned(
                left: 12 * size,
                top: 22 * size,
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
                  decoration: BoxDecoration(color: peer.color, borderRadius: BorderRadius.circular(4)),
                  child: Text(peer.name, style: const TextStyle(fontSize: 11, color: Colors.white)),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _GhostPainter extends CustomPainter {
  _GhostPainter(this.color, this.size);
  final Color color;
  final double size;
  @override
  void paint(Canvas canvas, Size s) {
    final path = pointerPath(Offset.zero, size);
    canvas.drawPath(path, Paint()..color = color);
    canvas.drawPath(path, Paint()..color = const Color(0xFFFFFFFF)..style = PaintingStyle.stroke..strokeWidth = 1.2);
  }

  @override
  bool shouldRepaint(_GhostPainter old) => old.color != color || old.size != size;
}
