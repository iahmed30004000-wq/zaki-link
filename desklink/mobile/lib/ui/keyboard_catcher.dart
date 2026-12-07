// The on-screen keyboard (Arabic and English): an invisible text field that always holds the sentinel; what the keyboard
// changes in it is sent to the other PC as key presses (core/key_diff.dart). A Bluetooth keyboard's special keys are
// sent as real key events.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/hw_keys.dart';
import '../core/key_diff.dart';
import '../core/remote_keys.dart';

export '../core/hw_keys.dart' show kHardwareKeys;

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
    final hk = HardwareKeyboard.instance;
    final chord = hk.isControlPressed || hk.isAltPressed || hk.isMetaPressed;
    final code = hardwareCode(e.physicalKey, e.logicalKey, chord: chord);
    if (e is KeyUpEvent) {
      // a shortcut key is let go after its modifier: it still must be released if it was pressed here
      final phys = kPhysicalCodes[e.physicalKey];
      final up = code ?? (phys != null && widget.keys.held.contains(phys) ? phys : null);
      if (up == null) return KeyEventResult.ignored;
      widget.keys.up(up);
      return KeyEventResult.handled;
    }
    if (code == null) return KeyEventResult.ignored;
    if (e is KeyRepeatEvent) {
      if (kHardwareModifiers.containsValue(code)) return KeyEventResult.handled; // a held modifier stays held
      widget.keys.up(code);
    }
    widget.keys.down(code);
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
