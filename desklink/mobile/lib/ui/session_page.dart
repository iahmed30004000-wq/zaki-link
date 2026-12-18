// The open session: the remote screen takes the whole display; everything else is in the quick menu on the screen edge
// (touch mode, keyboard, special keys, screens, screenshot, clipboard, settings, end), plus a notice line and the panels.
import 'package:material_ui/material_ui.dart';

import '../core/audio/voice_call.dart';
import '../core/gestures.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'chat_sheet.dart';
import 'device_name_dialog.dart';
import 'edge_menu.dart';
import 'files_sheet.dart';
import 'keyboard_catcher.dart';
import 'keys_panel.dart';
import 'pointer_sheet.dart';
import 'rec_banner.dart';
import 'screen_sheet.dart';
import 'screen_view.dart';
import 'settings_page.dart';
import 'theme.dart';

enum _Panel { none, keys, clip }

class SessionPage extends StatefulWidget {
  const SessionPage({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<SessionPage> createState() => _SessionPageState();
}

class _SessionPageState extends State<SessionPage> {
  final FocusNode _kbFocus = FocusNode(debugLabel: 'remote keyboard');
  final EdgeMenuController _menu = EdgeMenuController();
  _Panel _panel = _Panel.none;

  ViewerController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    _kbFocus.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _menu.dispose();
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

  /// One confirmation on the phone (the PC shows no countdown and has no cancel button: its owner decided in advance).
  Future<void> _confirmRestart({required bool app}) async {
    var force = false;
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setD) => AlertDialog(
          key: ValueKey(app ? 'dlg-restart-app' : 'dlg-restart'),
          title: Text(t(app ? 'm_restart_app' : 'm_restart')),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(t(app ? 'restart_app_confirm' : 'restart_confirm')),
              if (!app)
                CheckboxListTile(
                  key: const ValueKey('restart-force'),
                  contentPadding: EdgeInsets.zero,
                  controlAffinity: ListTileControlAffinity.leading,
                  title: Text(t('restart_force')),
                  value: force,
                  onChanged: (v) => setD(() => force = v ?? false),
                ),
            ],
          ),
          actions: [
            TextButton(
              key: const ValueKey('restart-no'),
              onPressed: () => Navigator.pop(ctx, false),
              child: Text(t('no')),
            ),
            TextButton(
              key: const ValueKey('restart-yes'),
              onPressed: () => Navigator.pop(ctx, true),
              child: Text(t('restart_do')),
            ),
          ],
        ),
      ),
    );
    if (ok != true) return;
    if (app) {
      c.requestAppRestart();
    } else {
      c.requestRestart(force: force);
    }
  }

  void _showPanel(_Panel p) =>
      setState(() => _panel = _panel == p ? _Panel.none : p);

  String? _note() {
    final s = c.sess;
    if (s == null) return null;
    if (c.linkDown) return t('link_down');
    if (s.peerDown) return t('peer_down');
    if (s.protectedDesk) return t('desk_protected');
    if (!s.info.control) return t('view_only_note');
    return null;
  }

  List<MenuEntry> _entries() {
    final control = c.canControl;
    final direct = c.gestures.mode == TouchMode.direct;
    final dev = c.sess == null ? null : c.devices.find('${c.sess!.id}');
    VoidCallback act(VoidCallback f) => () {
      _menu.close();
      f();
    };
    return [
      if (control)
        MenuEntry(
          id: 'mouse',
          icon: direct ? Icons.touch_app : Icons.mouse,
          label: t('m_mouse'),
          detail: t(direct ? 'mode_direct_short' : 'mode_trackpad_short'),
          onTap: act(
            () =>
                c.setTouchMode(direct ? TouchMode.trackpad : TouchMode.direct),
          ),
        ),
      // more than one mouse (the host's switch is on): take the control / give it back / waiting for the host
      if (c.takeMode case final mode?)
        MenuEntry(
          id: 'take',
          icon: mode == 'release' ? Icons.back_hand : Icons.pan_tool_alt,
          label: t(mode == 'release' ? 'mv_release' : mode == 'waiting' ? 'mv_waiting' : 'mv_take'),
          detail: c.holderName == null ? null : t('mv_who', {'name': c.holderName!}),
          active: mode == 'release',
          onTap: act(mode == 'release' ? c.releaseControl : c.takeControl),
        ),
      if (control)
        MenuEntry(
          id: 'keyboard',
          icon: Icons.keyboard,
          label: t('m_keyboard'),
          active: _kbFocus.hasFocus,
          onTap: act(_toggleKeyboard),
        ),
      if (control)
        MenuEntry(
          id: 'keys',
          icon: Icons.keyboard_command_key,
          label: t('m_keys'),
          active: _panel == _Panel.keys,
          onTap: act(() => _showPanel(_Panel.keys)),
        ),
      if (control)
        MenuEntry(
          id: 'cad',
          icon: Icons.lock_open,
          label: t('k_cad'),
          onTap: act(() => c.sendCtrlAltDel()),
        ),
      MenuEntry(
        id: 'chat',
        icon: Icons.chat_bubble_outline,
        label: t('m_chat'),
        badge: c.chatUnread,
        onTap: act(() => showChatSheet(context, c)),
      ),
      // sound and voice: both ask the other side and never open in secret (the voice call needs its yes)
      if (c.audio case final a?) ...[
        if (c.sess != null)
          MenuEntry(
            id: 'sound',
            icon: a.listening(c.sess!.id) ? Icons.volume_up : Icons.volume_off,
            label: t('m_sound'),
            detail: t(a.listening(c.sess!.id) ? 'm_sound_on' : 'm_sound_off'),
            active: a.listening(c.sess!.id),
            onTap: act(() => a.setSound(c.sess!.id, !a.listening(c.sess!.id))),
          ),
        if (c.sess != null)
          MenuEntry(
            id: 'voice',
            icon: a.stateOf(c.sess!.id) == VoiceState.on ? Icons.call_end : Icons.call,
            label: t(switch (a.stateOf(c.sess!.id)) {
              VoiceState.on => 'm_voice_end',
              VoiceState.asking => 'm_voice_wait',
              VoiceState.ringing => 'm_voice_ring',
              VoiceState.off => 'm_voice',
            }),
            active: a.stateOf(c.sess!.id) != VoiceState.off,
            danger: a.stateOf(c.sess!.id) == VoiceState.on,
            onTap: act(() => a.toggleCall(c.sess!.id)),
          ),
        if (a.livePeer != null)
          MenuEntry(
            id: 'mute',
            icon: a.muted ? Icons.mic_off : Icons.mic,
            label: t(a.muted ? 'm_unmute' : 'm_mute'),
            active: a.muted,
            onTap: act(a.toggleMute),
          ),
      ],
      // always there: when files cannot move right now the sheet says why (and what to do) instead of the entry vanishing
      MenuEntry(
        id: 'files',
        icon: Icons.folder_open,
        label: t('m_files'),
        detail: c.filesAvailable
            ? (c.files.offers.isEmpty ? null : '${c.files.offers.length}')
            : t('files_unavailable_short'),
        badge: c.files.offers.length,
        onTap: act(() => showFilesSheet(context, c)),
      ),
      MenuEntry(
        id: 'screens',
        icon: Icons.desktop_windows,
        label: t('m_screens'),
        onTap: act(() => showScreenSheet(context, c)),
      ),
      if (control)
        MenuEntry(
          id: 'drag',
          icon: Icons.open_with,
          label: t('m_drag'),
          detail: t(c.dragMode ? 'drag_on' : 'drag_off'),
          active: c.dragMode,
          onTap: act(c.toggleDragMode),
        ),
      if (control)
        MenuEntry(
          id: 'pointer',
          icon: Icons.near_me,
          label: t('m_pointer'),
          detail: '${(c.settings.pointerSize * 100).round()}%',
          onTap: act(() => showPointerSheet(context, c.settings)),
        ),
      MenuEntry(
        id: 'quality',
        icon: Icons.high_quality,
        label: t('m_quality'),
        detail: t('q_${c.settings.quality}'),
        onTap: act(() => showScreenSheet(context, c)),
      ),
      if (dev != null)
        MenuEntry(
          id: 'save-device',
          icon: dev.favorite ? Icons.edit : Icons.bookmark_add,
          label: t(dev.favorite ? 'm_device_name' : 'm_save_device'),
          detail: dev.title.isEmpty ? null : dev.title,
          onTap: act(
            () => showDeviceNameDialog(
              context,
              c.devices,
              dev.id,
              markFavourite: !dev.favorite,
            ),
          ),
        ),
      MenuEntry(
        id: 'shot',
        icon: Icons.photo_camera,
        label: t('m_shot'),
        onTap: act(() => c.takeScreenshot()),
      ),
      MenuEntry(
        id: 'shot-copy',
        icon: Icons.content_copy,
        label: t('m_shot_copy'),
        onTap: act(() => c.copyScreenshot()),
      ),
      if (control)
        MenuEntry(
          id: 'clip',
          icon: Icons.content_paste,
          label: t('m_clip'),
          detail: t(
            c.settings.clipboardSync ? 'clip_sync_on' : 'clip_sync_off',
          ),
          active: _panel == _Panel.clip,
          onTap: act(() => _showPanel(_Panel.clip)),
        ),
      MenuEntry(
        id: 'settings',
        icon: Icons.settings,
        label: t('m_settings'),
        onTap: act(
          () => Navigator.of(context).push(
            MaterialPageRoute<void>(
              builder: (_) => SettingsPage(controller: c),
            ),
          ),
        ),
      ),
      if (c.blankAvailable)
        MenuEntry(
          id: 'blank',
          icon: c.sess?.blanked == true ? Icons.visibility : Icons.visibility_off,
          label: t(c.sess?.blanked == true ? 'm_blank_show' : 'm_blank'),
          active: c.sess?.blanked == true,
          onTap: act(() => c.requestBlank(c.sess?.blanked != true)),
        ),
      if (c.restartAvailable)
        MenuEntry(
          id: 'restart',
          icon: Icons.restart_alt,
          label: t('m_restart'),
          onTap: act(() => _confirmRestart(app: false)),
        ),
      if (c.restartAvailable)
        MenuEntry(
          id: 'restart-app',
          icon: Icons.refresh,
          label: t('m_restart_app'),
          onTap: act(() => _confirmRestart(app: true)),
        ),
      MenuEntry(
        id: 'end',
        icon: Icons.power_settings_new,
        label: t('m_end'),
        danger: true,
        pinned: true,
        onTap: c.endSession,
      ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Listenable.merge([c, c.settings, _menu, c.files, c.devices]),
      builder: (context, _) {
        final control = c.canControl;
        final note = _note();
        return PopScope(
          canPop: false,
          onPopInvokedWithResult: (didPop, _) {
            if (didPop) return;
            if (_menu.isOpen) {
              _menu.close();
            } else if (_panel != _Panel.none) {
              setState(() => _panel = _Panel.none);
            } else if (_kbFocus.hasFocus) {
              _kbFocus.unfocus();
            } else {
              _menu.open();
            }
          },
          child: Scaffold(
            backgroundColor: kStageColor,
            resizeToAvoidBottomInset: true,
            body: SafeArea(
              child: Column(
                children: [
                  if (c.sess?.recSince case final since?)
                    RecBanner(since: since),
                  if (note != null)
                    Container(
                      key: const ValueKey('note'),
                      width: double.infinity,
                      color: const Color(0xFF3A2A12),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 12,
                        vertical: 6,
                      ),
                      child: Text(
                        note,
                        textAlign: TextAlign.center,
                        style: const TextStyle(
                          fontSize: 13,
                          color: Color(0xFFFFD58A),
                        ),
                      ),
                    ),
                  Expanded(
                    child: Stack(
                      children: [
                        ScreenView(controller: c),
                        KeyboardCatcher(
                          keys: c.keys,
                          focusNode: _kbFocus,
                          enabled: control,
                        ),
                        EdgeMenu(
                          controller: _menu,
                          entries: _entries(),
                          rightSide: c.settings.menuSide == 'right',
                          animMs: c.settings.menuAnimMs,
                          haptics: c.settings.haptics,
                          style: c.settings.menuStyle,
                          buttonY: c.settings.menuButtonY,
                          badge: c.chatUnread + c.files.offers.length,
                          onButtonMoved: (right, y) => c.settings.update((x) {
                            x.menuSide = right ? 'right' : 'left';
                            x.menuButtonY = y;
                          }),
                        ),
                        OfferBanner(files: c.files),
                      ],
                    ),
                  ),
                  if (_panel == _Panel.keys && control)
                    KeysPanel(controller: c),
                  if (_panel == _Panel.clip && control)
                    ClipPanel(controller: c),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}
