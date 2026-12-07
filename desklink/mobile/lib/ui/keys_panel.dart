// Special keys (sticky Ctrl / Alt / Shift / Win, Esc, Tab, arrows, F1-F12 ...) and the "send text" box.
import 'package:material_ui/material_ui.dart';

import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';

const List<(String, String)> _mods = [
  ('ControlLeft', 'k_ctrl'),
  ('AltLeft', 'k_alt'),
  ('ShiftLeft', 'k_shift'),
  ('MetaLeft', 'k_win'),
];
const List<(String, String)> _main = [
  ('Escape', 'k_esc'),
  ('Tab', 'k_tab'),
  ('Enter', 'k_enter'),
  ('Backspace', 'k_back'),
  ('Delete', 'k_del'),
  ('Home', 'k_home'),
  ('End', 'k_end'),
  ('PageUp', 'k_pgup'),
  ('PageDown', 'k_pgdn'),
];
// keys the panel was missing (the host knows all of them)
const List<(String, String)> _extra = [
  ('Insert', 'k_ins'),
  ('PrintScreen', 'k_prtsc'),
  ('Space', 'k_space'),
  ('CapsLock', 'k_caps'),
  ('NumLock', 'k_numlock'),
  ('ContextMenu', 'k_menu'),
];
// a modifier pressed on its own
const List<(String, String)> _alone = [
  ('MetaLeft', 'k_alone_win'),
  ('AltLeft', 'k_alone_alt'),
];
const List<(String, String)> _arrows = [
  ('ArrowLeft', '←'),
  ('ArrowUp', '↑'),
  ('ArrowDown', '↓'),
  ('ArrowRight', '→'),
];
const List<(String, String)> _short = [
  ('KeyC', 'k_copy'),
  ('KeyX', 'k_cut'),
  ('KeyV', 'k_paste'),
  ('KeyZ', 'k_undo'),
  ('KeyY', 'k_redo'),
  ('KeyA', 'k_all'),
];

/// Every key code this panel can send (a test checks the Windows host knows each of them).
Set<String> get kPanelKeyCodes => {
  for (final (c, _) in [..._mods, ..._main, ..._arrows, ..._short, ..._extra, ..._alone]) c,
  for (var i = 1; i <= 12; i++) 'F$i',
  'ControlLeft', // the shortcuts above are sent with it
};

String _label(String l) => l.startsWith('k_') ? t(l) : l;

class KeysPanel extends StatelessWidget {
  const KeysPanel({super.key, required this.controller});
  final ViewerController controller;

  @override
  Widget build(BuildContext context) {
    final keys = controller.keys;
    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) => Container(
        color: kBarColor,
        constraints: BoxConstraints(
          maxHeight: MediaQuery.sizeOf(context).height * 0.45,
        ),
        padding: const EdgeInsets.fromLTRB(8, 6, 8, 8),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Wrap(
                spacing: 6,
                runSpacing: 6,
                children: [
                  for (final (code, lab) in _mods)
                    FilterChip(
                      key: ValueKey('mod-$code'),
                      label: Text(_label(lab)),
                      selected: keys.mods.contains(code),
                      onSelected: (_) => keys.toggleMod(code),
                    ),
                ],
              ),
              Padding(
                padding: const EdgeInsets.only(top: 2, bottom: 6),
                child: Text(
                  t('mods_hint'),
                  style: const TextStyle(fontSize: 11, color: kMutedColor),
                ),
              ),
              Wrap(
                spacing: 6,
                runSpacing: 6,
                children: [
                  for (final (code, lab) in _alone)
                    _KeyBtn(
                      key: ValueKey('key-alone-$code'),
                      label: _label(lab),
                      onTap: () => keys.pressAlone(code),
                    ),
                ],
              ),
              const SizedBox(height: 6),
              Directionality(
                textDirection:
                    TextDirection.ltr, // arrows keep their physical positions
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    for (final (code, lab) in _arrows)
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 3),
                        child: _KeyBtn(label: lab, onTap: () => keys.tap(code)),
                      ),
                  ],
                ),
              ),
              const SizedBox(height: 6),
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: FilledButton.tonalIcon(
                  key: const ValueKey('key-cad'),
                  onPressed: controller.sendCtrlAltDel,
                  icon: const Icon(Icons.lock_open, size: 18),
                  label: Text(t('k_cad'), textDirection: TextDirection.ltr),
                ),
              ),
              const SizedBox(height: 6),
              Wrap(
                spacing: 6,
                runSpacing: 6,
                children: [
                  for (final (code, lab) in _main)
                    _KeyBtn(label: _label(lab), onTap: () => keys.tap(code)),
                  for (final (code, lab) in _extra)
                    _KeyBtn(
                      key: ValueKey('key-$code'),
                      label: _label(lab),
                      onTap: () => keys.tap(code),
                    ),
                  for (final (code, lab) in _short)
                    _KeyBtn(
                      key: ValueKey('key-$code'),
                      label: _label(lab),
                      onTap: () => keys.combo(['ControlLeft'], code),
                    ),
                  for (var i = 1; i <= 12; i++)
                    _KeyBtn(
                      label: '${t('k_fn')}${_arabicDigits(i)}',
                      onTap: () => keys.tap('F$i'),
                    ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}

String _arabicDigits(int n) => '$n'
    .split('')
    .map((d) => String.fromCharCode(0x0660 + int.parse(d)))
    .join();

class _KeyBtn extends StatelessWidget {
  const _KeyBtn({super.key, required this.label, required this.onTap});
  final String label;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => OutlinedButton(
    onPressed: onTap,
    style: OutlinedButton.styleFrom(
      minimumSize: const Size(52, 40),
      padding: const EdgeInsets.symmetric(horizontal: 10),
    ),
    child: Text(label),
  );
}

/// The clipboard: the sync switch, and a box to send text to the other PC.
class ClipPanel extends StatelessWidget {
  const ClipPanel({super.key, required this.controller});
  final ViewerController controller;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    return ListenableBuilder(
      listenable: c.settings,
      builder: (context, _) => Material(
        color: kBarColor,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(context).height * 0.6,
          ),
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                SwitchListTile(
                  key: const ValueKey('clip-sync'),
                  dense: true,
                  title: Text(t('clip_sync')),
                  subtitle: Text(
                    t('clip_sync_hint'),
                    style: const TextStyle(fontSize: 11.5),
                  ),
                  value: c.settings.clipboardSync,
                  onChanged: c.setClipboardSync,
                ),
                TextPanel(
                  onSend: (text) => c.keys.pasteText(text, thenPaste: true),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Text typed or pasted here goes to the other PC's clipboard and is pasted there (the way to write long or Arabic text).
class TextPanel extends StatefulWidget {
  const TextPanel({super.key, required this.onSend});
  final void Function(String text) onSend;
  @override
  State<TextPanel> createState() => _TextPanelState();
}

class _TextPanelState extends State<TextPanel> {
  final TextEditingController _c = TextEditingController();
  String _msg = '';

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  void _send() {
    final text = _c.text;
    if (text.isEmpty) {
      setState(() => _msg = t('paste_empty'));
      return;
    }
    widget.onSend(text);
    _c.clear();
    setState(() => _msg = t('paste_sent'));
  }

  @override
  Widget build(BuildContext context) {
    return Container(
      color: kBarColor,
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(context).height * 0.5,
      ),
      padding: const EdgeInsets.fromLTRB(10, 8, 10, 10),
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            TextField(
              key: const ValueKey('paste-box'),
              controller: _c,
              minLines: 2,
              maxLines: 4,
              decoration: InputDecoration(
                hintText: t('paste_box'),
                border: const OutlineInputBorder(),
              ),
            ),
            const SizedBox(height: 6),
            Text(
              _msg.isEmpty ? t('paste_hint') : _msg,
              style: const TextStyle(fontSize: 11.5, color: kMutedColor),
            ),
            const SizedBox(height: 6),
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: FilledButton(
                key: const ValueKey('paste-send'),
                onPressed: _send,
                child: Text(t('paste_send')),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
