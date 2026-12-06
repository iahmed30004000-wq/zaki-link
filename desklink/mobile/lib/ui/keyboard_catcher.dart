// The on-screen keyboard (Arabic and English): an invisible text field that always holds the sentinel; what the keyboard
// changes in it is sent to the other PC as key presses (core/key_diff.dart). A Bluetooth keyboard's special keys are
// sent as real key events.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/key_diff.dart';
import '../core/remote_keys.dart';

/// Special keys of a hardware keyboard -> the key codes the host understands.
final Map<LogicalKeyboardKey, String> kHardwareKeys = {
  LogicalKeyboardKey.enter: 'Enter',
  LogicalKeyboardKey.numpadEnter: 'Enter',
  LogicalKeyboardKey.backspace: 'Backspace',
  LogicalKeyboardKey.delete: 'Delete',
  LogicalKeyboardKey.escape: 'Escape',
  LogicalKeyboardKey.tab: 'Tab',
  LogicalKeyboardKey.arrowLeft: 'ArrowLeft',
  LogicalKeyboardKey.arrowRight: 'ArrowRight',
  LogicalKeyboardKey.arrowUp: 'ArrowUp',
  LogicalKeyboardKey.arrowDown: 'ArrowDown',
  LogicalKeyboardKey.home: 'Home',
  LogicalKeyboardKey.end: 'End',
  LogicalKeyboardKey.pageUp: 'PageUp',
  LogicalKeyboardKey.pageDown: 'PageDown',
  LogicalKeyboardKey.f1: 'F1', LogicalKeyboardKey.f2: 'F2', LogicalKeyboardKey.f3: 'F3', LogicalKeyboardKey.f4: 'F4',
  LogicalKeyboardKey.f5: 'F5', LogicalKeyboardKey.f6: 'F6', LogicalKeyboardKey.f7: 'F7', LogicalKeyboardKey.f8: 'F8',
  LogicalKeyboardKey.f9: 'F9', LogicalKeyboardKey.f10: 'F10', LogicalKeyboardKey.f11: 'F11', LogicalKeyboardKey.f12: 'F12',
};

class KeyboardCatcher extends StatefulWidget {
  const KeyboardCatcher({super.key, required this.keys, required this.focusNode, required this.enabled});
  final RemoteKeys keys;
  final FocusNode focusNode;
  final bool enabled;
  @override
  State<KeyboardCatcher> createState() => _KeyboardCatcherState();
}

class _KeyboardCatcherState extends State<KeyboardCatcher> {
  final TextEditingController _c = TextEditingController(text: kSentinel);
  String _prev = kSentinel;

  @override
  void initState() {
    super.initState();
    _reset();
    widget.focusNode.addListener(_onFocus);
  }

  @override
  void dispose() {
    widget.focusNode.removeListener(_onFocus);
    _c.dispose();
    super.dispose();
  }

  void _onFocus() {
    if (!widget.focusNode.hasFocus) widget.keys.releaseAll();
    _reset();
  }

  void _reset() {
    _prev = kSentinel;
    _c.value = const TextEditingValue(text: kSentinel, selection: TextSelection.collapsed(offset: kSentinel.length));
  }

  void _changed(String next) {
    if (!widget.enabled) return;
    final composing = _c.value.composing.isValid && !_c.value.composing.isCollapsed;
    final d = diffText(_prev, next);
    for (var i = 0; i < d.deleted; i++) {
      widget.keys.tap('Backspace');
    }
    if (d.inserted.isNotEmpty) widget.keys.typeText(d.inserted);
    if (composing) {
      _prev = next; // a word still being composed: keep comparing against it
    } else {
      _reset();
    }
  }

  KeyEventResult _onKey(FocusNode node, KeyEvent e) {
    if (!widget.enabled) return KeyEventResult.ignored;
    final code = kHardwareKeys[e.logicalKey];
    if (code == null) return KeyEventResult.ignored;
    if (e is KeyDownEvent || e is KeyRepeatEvent) {
      if (e is KeyRepeatEvent) widget.keys.up(code);
      widget.keys.down(code);
    } else if (e is KeyUpEvent) {
      widget.keys.up(code);
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      width: 1,
      height: 1,
      child: Opacity(
        opacity: 0.01,
        child: Focus(
          onKeyEvent: _onKey,
          child: TextField(
            key: const ValueKey('kb-catcher'),
            controller: _c,
            focusNode: widget.focusNode,
            keyboardType: TextInputType.multiline,
            textInputAction: TextInputAction.newline,
            maxLines: null,
            autocorrect: false,
            enableSuggestions: false,
            enableIMEPersonalizedLearning: false,
            enableInteractiveSelection: false,
            showCursor: false,
            autofillHints: null,
            onChanged: _changed,
            decoration: const InputDecoration(border: InputBorder.none, isCollapsed: true, contentPadding: EdgeInsets.zero),
          ),
        ),
      ),
    );
  }
}
