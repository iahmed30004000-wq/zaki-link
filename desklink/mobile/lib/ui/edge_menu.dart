// The quick menu on the screen edge (like AnyDesk's): a thin handle you tap or swipe inwards, a panel that slides out and
// back smoothly, and a dim layer that closes it when touched. The entries are data (see session_page.dart), the side and the
// speed come from Settings.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../config/defaults.dart';
import '../l10n/ar.dart';
import 'theme.dart';

class MenuEntry {
  const MenuEntry({
    required this.id,
    required this.icon,
    required this.label,
    required this.onTap,
    this.active = false,
    this.danger = false,
    this.detail,
  });
  final String id; // used as the widget key: `menu-<id>`
  final IconData icon;
  final String label;
  final String? detail; // a second small line (the current state)
  final VoidCallback onTap;
  final bool active;
  final bool danger;
}

class EdgeMenuController extends ChangeNotifier {
  bool _open = false;
  bool get isOpen => _open;
  void open() => _set(true);
  void close() => _set(false);
  void toggle() => _set(!_open);
  void _set(bool v) {
    if (_open == v) return;
    _open = v;
    notifyListeners();
  }
}

class EdgeMenu extends StatefulWidget {
  const EdgeMenu({
    super.key,
    required this.controller,
    required this.entries,
    this.rightSide = true,
    this.animMs = 240,
    this.haptics = false,
  });
  final EdgeMenuController controller;
  final List<MenuEntry> entries;
  final bool rightSide;
  final int animMs;
  final bool haptics;

  @override
  State<EdgeMenu> createState() => _EdgeMenuState();
}

class _EdgeMenuState extends State<EdgeMenu>
    with SingleTickerProviderStateMixin {
  late final AnimationController _anim = AnimationController(
    vsync: this,
    duration: Duration(milliseconds: widget.animMs),
    reverseDuration: Duration(milliseconds: widget.animMs),
  );
  late final CurvedAnimation _curve = CurvedAnimation(
    parent: _anim,
    curve: Curves.easeOutCubic,
    reverseCurve: Curves.easeInCubic,
  );
  double _swipe = 0;

  @override
  void initState() {
    super.initState();
    widget.controller.addListener(_sync);
    if (widget.controller.isOpen) _anim.value = 1;
  }

  @override
  void didUpdateWidget(EdgeMenu old) {
    super.didUpdateWidget(old);
    if (old.controller != widget.controller) {
      old.controller.removeListener(_sync);
      widget.controller.addListener(_sync);
    }
    if (old.animMs != widget.animMs) {
      _anim.duration = Duration(milliseconds: widget.animMs);
      _anim.reverseDuration = Duration(milliseconds: widget.animMs);
    }
  }

  @override
  void dispose() {
    widget.controller.removeListener(_sync);
    _curve.dispose();
    _anim.dispose();
    super.dispose();
  }

  void _sync() {
    if (widget.controller.isOpen) {
      if (widget.haptics) HapticFeedback.lightImpact();
      _anim.forward();
    } else {
      _anim.reverse();
    }
    setState(() {});
  }

  // inwards = towards the middle of the screen
  double _inward(double dx) => widget.rightSide ? -dx : dx;

  @override
  Widget build(BuildContext context) {
    final right = widget.rightSide;
    final edge = right ? Alignment.centerRight : Alignment.centerLeft;
    return AnimatedBuilder(
      animation: _curve,
      builder: (context, _) {
        final v = _curve.value;
        final shown = v > 0.001;
        return Stack(
          fit: StackFit.expand,
          children: [
            if (shown)
              GestureDetector(
                key: const ValueKey('menu-scrim'),
                behavior: HitTestBehavior.opaque,
                onTap: widget.controller.close,
                child: ColoredBox(color: Color.fromRGBO(0, 0, 0, 0.38 * v)),
              ),
            if (!widget.controller.isOpen && !shown)
              Align(
                alignment: edge,
                child: GestureDetector(
                  key: const ValueKey('menu-handle'),
                  behavior: HitTestBehavior.opaque, // a touch on the handle must not also click the remote screen under it
                  onTap: widget.controller.open,
                  onHorizontalDragStart: (_) => _swipe = 0,
                  onHorizontalDragUpdate: (d) {
                    _swipe += _inward(d.delta.dx);
                    if (_swipe >= kMenu.swipeOpenPx) {
                      _swipe = -1e9;
                      widget.controller.open();
                    }
                  },
                  child: Semantics(
                    button: true,
                    label: t('menu_open'),
                    child: SizedBox(
                      width: kMenu.edgePx,
                      height: kMenu.handleHeight + 32,
                      child: Align(
                        alignment: edge,
                        child: Container(
                          width: 6,
                          height: kMenu.handleHeight,
                          margin: const EdgeInsets.symmetric(horizontal: 3),
                          decoration: BoxDecoration(
                            color: Color.fromRGBO(
                              255,
                              255,
                              255,
                              kMenu.handleOpacity,
                            ),
                            borderRadius: BorderRadius.circular(3),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            if (shown)
              Align(
                alignment: edge,
                child: FractionalTranslation(
                  translation: Offset((right ? 1 : -1) * (1 - v), 0),
                  child: GestureDetector(
                    onHorizontalDragEnd: (d) {
                      // flicked back towards its edge: close
                      if (_inward(d.primaryVelocity ?? 0) < -250)
                        { widget.controller.close(); }
                    },
                    child: _Panel(
                      entries: widget.entries,
                      right: right,
                      controller: widget.controller,
                    ),
                  ),
                ),
              ),
          ],
        );
      },
    );
  }
}

class _Panel extends StatelessWidget {
  const _Panel({
    required this.entries,
    required this.right,
    required this.controller,
  });
  final List<MenuEntry> entries;
  final bool right;
  final EdgeMenuController controller;

  @override
  Widget build(BuildContext context) {
    final r = const Radius.circular(18);
    return SafeArea(
      child: Container(
        key: const ValueKey('menu-panel'),
        width: 232,
        margin: const EdgeInsets.symmetric(vertical: 8),
        constraints: BoxConstraints(
          maxHeight: MediaQuery.sizeOf(context).height - 16,
        ),
        decoration: BoxDecoration(
          color: const Color(0xF2162029),
          borderRadius: BorderRadius.only(
            topLeft: right ? r : Radius.zero,
            bottomLeft: right ? r : Radius.zero,
            topRight: right ? Radius.zero : r,
            bottomRight: right ? Radius.zero : r,
          ),
          boxShadow: const [
            BoxShadow(color: Color(0x66000000), blurRadius: 16),
          ],
        ),
        child: Material(
          color: Colors.transparent,
          child: SingleChildScrollView(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final e in entries)
                  InkWell(
                    key: ValueKey('menu-${e.id}'),
                    onTap: e.onTap,
                    child: Container(
                      constraints: const BoxConstraints(minHeight: 52),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 16,
                        vertical: 6,
                      ),
                      color: e.active ? const Color(0x331F9D8A) : null,
                      child: Row(
                        children: [
                          Icon(
                            e.icon,
                            size: 24,
                            color: e.danger
                                ? const Color(0xFFE5675A)
                                : (e.active
                                      ? kBrandLight
                                      : const Color(0xFFE6EDF3)),
                          ),
                          const SizedBox(width: 14),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Text(
                                  e.label,
                                  style: TextStyle(
                                    fontSize: 15,
                                    color: e.danger
                                        ? const Color(0xFFE5675A)
                                        : const Color(0xFFE6EDF3),
                                  ),
                                ),
                                if (e.detail != null)
                                  Text(
                                    e.detail!,
                                    style: const TextStyle(
                                      fontSize: 11.5,
                                      color: kMutedColor,
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
