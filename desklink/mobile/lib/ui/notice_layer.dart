// Short messages («تم إرسال النص…», «عاد الاتصال»…) shown at the TOP of the screen, over everything, never taking touches:
// a snack bar at the bottom would sit on top of the keyboard / special keys panels the person is using.
import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../core/viewer.dart';

class NoticeLayer extends StatefulWidget {
  const NoticeLayer({super.key, required this.controller, required this.child});
  final ViewerController controller;
  final Widget child;
  @override
  State<NoticeLayer> createState() => _NoticeLayerState();
}

class _Shown {
  _Shown(this.notice);
  final Notice notice;
  Timer? timer;
}

class _NoticeLayerState extends State<NoticeLayer> {
  final List<_Shown> _shown = [];
  StreamSubscription<Notice>? _sub;

  @override
  void initState() {
    super.initState();
    _sub = widget.controller.notices.listen(_add);
  }

  void _add(Notice n) {
    final s = _Shown(n);
    s.timer = Timer(Duration(seconds: n.seconds), () {
      if (mounted) setState(() => _shown.remove(s));
    });
    setState(() {
      _shown.add(s);
      while (_shown.length > 3) {
        _shown.removeAt(0).timer?.cancel();
      }
    });
  }

  @override
  void dispose() {
    _sub?.cancel();
    for (final s in _shown) {
      s.timer?.cancel();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final top = MediaQuery.paddingOf(context).top + 56;
    return Stack(children: [
      widget.child,
      if (_shown.isNotEmpty)
        Positioned(
          top: top,
          left: 12,
          right: 12,
          child: IgnorePointer(
            child: Column(mainAxisSize: MainAxisSize.min, children: [
              for (final s in _shown)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: Material(
                    key: const ValueKey('notice'),
                    color: s.notice.error ? const Color(0xFF5A1F1A) : const Color(0xE6102A38),
                    elevation: 4,
                    borderRadius: BorderRadius.circular(10),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
                      child: Text(s.notice.text, textAlign: TextAlign.center, style: const TextStyle(fontSize: 13.5, height: 1.4, color: Color(0xFFE8F1F5))),
                    ),
                  ),
                ),
            ]),
          ),
        ),
    ]);
  }
}
