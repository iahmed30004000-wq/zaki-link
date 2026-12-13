// The quick menu (like AnyDesk's): either a floating round button you tap (and drag to any place on either edge) or a thin
// strip handle on the screen edge you tap or swipe inwards; then a panel that slides out and back smoothly, and a dim layer
// that closes it when touched. The entries are data (see session_page.dart); the style, side, button place and speed come
// from Settings.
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
    this.badge = 0,
    this.pinned = false,
  });
  final bool pinned; // kept at the bottom of the panel outside the scrolling list (the end-session entry: always reachable)
  final String id; // used as the widget key: `menu-<id>`
  final IconData icon;
  final String label;
  final String? detail; // a second small line (the current state)
  final VoidCallback onTap;
  final bool active;
  final bool danger;
  final int
  badge; // unread count shown as a small red dot with the number (0 = nothing)
}

/// A small red count (`9+` above nine).
class UnreadDot extends StatelessWidget {
  const UnreadDot({super.key, required this.count});
  final int count;
  @override
  Widget build(BuildContext context) => Container(
    constraints: const BoxConstraints(minWidth: 18, minHeight: 18),
    padding: const EdgeInsets.symmetric(horizontal: 4),
    alignment: Alignment.center,
    decoration: const BoxDecoration(
      color: Color(0xFFE5675A),
      borderRadius: BorderRadius.all(Radius.circular(9)),
    ),
    child: Text(
      count > 9 ? '9+' : '$count',
      style: const TextStyle(
        fontSize: 11,
        fontWeight: FontWeight.w700,
        color: Colors.white,
      ),
    ),
  );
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
    this.style = 'button',
    this.buttonY = 0.5,
    this.onButtonMoved,
    this.badge = 0,
  });
  final EdgeMenuController controller;
  final int
  badge; // unread messages: shown on the closed menu's button / handle
  final List<MenuEntry> entries;
  final bool rightSide;
  final int animMs;
  final bool haptics;
  final String style; // 'button' | 'strip'
  final double buttonY; // the button's place, fraction of the height
  /// The button was dropped: the edge it snapped to and its new place.
  final void Function(bool rightSide, double y)? onButtonMoved;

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
            if (!widget.controller.isOpen && !shown && widget.style == 'button')
              _FloatingButton(
                right: right,
                y: widget.buttonY,
                badge: widget.badge,
                onOpen: widget.controller.open,
                onMoved: widget.onButtonMoved,
              ),
            if (!widget.controller.isOpen && !shown && widget.style != 'button')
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
                      child: Stack(
                        alignment: edge,
                        clipBehavior: Clip.none,
                        children: [
                          if (widget.badge > 0)
                            Positioned(
                              top: 0,
                              left: right ? 0 : null,
                              right: right ? null : 0,
                              child: KeyedSubtree(
                                key: const ValueKey('menu-fab-badge'),
                                child: UnreadDot(count: widget.badge),
                              ),
                            ),
                          Container(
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
                        ],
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
                      if (_inward(d.primaryVelocity ?? 0) < -250) {
                        widget.controller.close();
                      }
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

/// The round button. A short touch opens the menu; dragging moves it, and on release it snaps to the nearer side edge.
class _FloatingButton extends StatefulWidget {
  const _FloatingButton({
    required this.right,
    required this.y,
    required this.onOpen,
    required this.onMoved,
    this.badge = 0,
  });
  final int badge;
  final bool right;
  final double y;
  final VoidCallback onOpen;
  final void Function(bool rightSide, double y)? onMoved;

  @override
  State<_FloatingButton> createState() => _FloatingButtonState();
}

class _FloatingButtonState extends State<_FloatingButton> {
  Offset? _drag; // top-left while a finger is moving it

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, box) {
        final px = kMenu.buttonPx, m = kMenu.buttonMargin;
        final w = box.maxWidth, h = box.maxHeight;
        final travel = (h - px).clamp(0.0, double.infinity);
        final rest = Offset(
          widget.right ? w - px - m : m,
          (widget.y * travel).clamp(0.0, travel),
        );
        final at = _drag ?? rest;
        return Stack(
          children: [
            Positioned(
              left: at.dx,
              top: at.dy,
              width: px,
              height: px,
              child: GestureDetector(
                key: const ValueKey('menu-fab'),
                behavior: HitTestBehavior.opaque, // a touch on the button must not also click the remote screen under it
                onTap: widget.onOpen,
                onPanStart: (_) => setState(() => _drag = rest),
                onPanUpdate: (d) => setState(() {
                  final p = (_drag ?? rest) + d.delta;
                  _drag = Offset(
                    p.dx.clamp(0.0, (w - px).clamp(0.0, double.infinity)),
                    p.dy.clamp(0.0, travel),
                  );
                }),
                onPanEnd: (_) => _drop(w, travel, px),
                onPanCancel: () => setState(() => _drag = null),
                child: Semantics(
                  button: true,
                  label: t('menu_open'),
                  child: Container(
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: Color.fromRGBO(22, 32, 41, kMenu.buttonOpacity),
                      border: Border.all(color: kBrandLight, width: 2),
                      boxShadow: const [
                        BoxShadow(color: Color(0x66000000), blurRadius: 8),
                      ],
                    ),
                    child: Stack(
                      alignment: Alignment.center,
                      clipBehavior: Clip.none,
                      children: [
                        const Icon(Icons.menu, color: Color(0xFFE6EDF3)),
                        if (widget.badge > 0)
                          Positioned(
                            top: -6,
                            right: -6,
                            child: KeyedSubtree(
                              key: const ValueKey('menu-fab-badge'),
                              child: UnreadDot(count: widget.badge),
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ],
        );
      },
    );
  }

  void _drop(double w, double travel, double px) {
    final d = _drag;
    if (d == null) return;
    final right = d.dx + px / 2 > w / 2;
    final y = travel <= 0 ? 0.5 : (d.dy / travel).clamp(0.0, 1.0);
    setState(() => _drag = null);
    widget.onMoved?.call(right, y);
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
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.symmetric(vertical: 6),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (final e in entries.where((e) => !e.pinned)) _row(e),
                    ],
                  ),
                ),
              ),
              for (final e in entries.where((e) => e.pinned)) _row(e),
            ],
          ),
        ),
      ),
    );
  }

  Widget _row(MenuEntry e) => InkWell(
    key: ValueKey('menu-${e.id}'),
    onTap: e.onTap,
    child: Container(
      constraints: const BoxConstraints(minHeight: 52),
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
      color: e.active ? const Color(0x331F9D8A) : null,
      child: Row(
        children: [
          Icon(
            e.icon,
            size: 24,
            color: e.danger
                ? const Color(0xFFE5675A)
                : (e.active ? kBrandLight : const Color(0xFFE6EDF3)),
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
                    style: const TextStyle(fontSize: 11.5, color: kMutedColor),
                  ),
              ],
            ),
          ),
          if (e.badge > 0)
            KeyedSubtree(
              key: ValueKey('menu-${e.id}-badge'),
              child: UnreadDot(count: e.badge),
            ),
        ],
      ),
    ),
  );
}
