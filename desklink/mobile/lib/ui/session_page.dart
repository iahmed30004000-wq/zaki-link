// The open session: the remote screen full size, a slim top bar, a notice line, and the keyboard / special keys / text panels.
import 'package:material_ui/material_ui.dart';

import '../core/gestures.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'keyboard_catcher.dart';
import 'keys_panel.dart';
import 'screen_view.dart';
import 'theme.dart';

enum _Panel { none, keys, text }

class SessionPage extends StatefulWidget {
  const SessionPage({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<SessionPage> createState() => _SessionPageState();
}

class _SessionPageState extends State<SessionPage> {
  final FocusNode _kbFocus = FocusNode(debugLabel: 'remote keyboard');
  _Panel _panel = _Panel.none;

  ViewerController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    _kbFocus.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _kbFocus.dispose();
    super.dispose();
  }

  void _toggleKeyboard() {
    if (_kbFocus.hasFocus) {
      _kbFocus.unfocus();
    } else {
      _kbFocus.requestFocus();
    }
  }

  void _showPanel(_Panel p) => setState(() => _panel = _panel == p ? _Panel.none : p);

  String? _note() {
    final s = c.sess;
    if (s == null) return null;
    if (c.linkDown) return t('link_down');
    if (s.peerDown) return t('peer_down');
    if (s.protectedDesk) return t('desk_protected');
    if (!s.info.control) return t('view_only_note');
    return null;
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Listenable.merge([c, c.settings]),
      builder: (context, _) {
        final control = c.canControl;
        final note = _note();
        final zoomed = c.gestures.view.scale > 1.001;
        return PopScope(
          canPop: false,
          onPopInvokedWithResult: (didPop, _) {
            if (didPop) return;
            if (_panel != _Panel.none) {
              setState(() => _panel = _Panel.none);
            } else if (_kbFocus.hasFocus) {
              _kbFocus.unfocus();
            } else {
              c.endSession();
            }
          },
          child: Scaffold(
            backgroundColor: kStageColor,
            resizeToAvoidBottomInset: true,
            body: SafeArea(
              child: Column(children: [
                _TopBar(
                  controller: c,
                  keyboardOpen: _kbFocus.hasFocus,
                  panel: _panel,
                  zoomed: zoomed,
                  onKeyboard: _toggleKeyboard,
                  onKeys: () => _showPanel(_Panel.keys),
                  onText: () => _showPanel(_Panel.text),
                ),
                if (note != null)
                  Container(
                    key: const ValueKey('note'),
                    width: double.infinity,
                    color: const Color(0xFF3A2A12),
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                    child: Text(note, textAlign: TextAlign.center, style: const TextStyle(fontSize: 13, color: Color(0xFFFFD58A))),
                  ),
                Expanded(
                  child: Stack(children: [
                    ScreenView(controller: c),
                    KeyboardCatcher(keys: c.keys, focusNode: _kbFocus, enabled: control),
                  ]),
                ),
                if (_panel == _Panel.keys && control) KeysPanel(controller: c),
                if (_panel == _Panel.text && control)
                  TextPanel(onSend: (text) => c.keys.pasteText(text, thenPaste: true)),
              ]),
            ),
          ),
        );
      },
    );
  }
}

class _TopBar extends StatelessWidget {
  const _TopBar({
    required this.controller,
    required this.keyboardOpen,
    required this.panel,
    required this.zoomed,
    required this.onKeyboard,
    required this.onKeys,
    required this.onText,
  });
  final ViewerController controller;
  final bool keyboardOpen, zoomed;
  final _Panel panel;
  final VoidCallback onKeyboard, onKeys, onText;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    final control = c.canControl;
    final qLabel = t(switch (c.settings.quality) { 'balanced' => 'q_balanced', 'custom' => 'q_custom', _ => 'q_speed' });
    final direct = c.gestures.mode == TouchMode.direct;
    Widget btn(String key, IconData icon, String tip, VoidCallback onTap, {bool on = false, Color? color}) => IconButton(
          key: ValueKey(key),
          tooltip: tip,
          onPressed: onTap,
          isSelected: on,
          icon: Icon(icon, color: color ?? (on ? kBrandLight : null)),
          visualDensity: VisualDensity.compact,
        );
    return Container(
      color: kBarColor,
      height: 48,
      padding: const EdgeInsets.symmetric(horizontal: 4),
      child: Row(children: [
        Expanded(
          child: SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: Row(children: [
              TextButton.icon(
                key: const ValueKey('b-quality'),
                onPressed: c.cycleQuality,
                icon: const Icon(Icons.speed, size: 18),
                label: Text(qLabel),
              ),
              if (control) btn('b-mode', direct ? Icons.touch_app : Icons.mouse, t(direct ? 'mode_direct' : 'mode_trackpad'), () => c.setTouchMode(direct ? TouchMode.trackpad : TouchMode.direct)),
              if (control) btn('b-kb', Icons.keyboard, t('keyboard'), onKeyboard, on: keyboardOpen),
              if (control) btn('b-keys', Icons.keyboard_command_key, t('special_keys'), onKeys, on: panel == _Panel.keys),
              if (control) btn('b-text', Icons.content_paste_go, t('send_text'), onText, on: panel == _Panel.text),
              if (control) btn('b-lang', Icons.translate, t('kbd_lang'), c.switchRemoteLanguage),
              if (zoomed) btn('b-zoom', Icons.zoom_out_map, t('reset_zoom'), c.gestures.resetView),
            ]),
          ),
        ),
        btn('b-end', Icons.power_settings_new, t('disconnect'), c.endSession, color: const Color(0xFFE5675A)),
      ]),
    );
  }
}
