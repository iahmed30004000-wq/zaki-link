// Settings: every number and address the app uses is here, with its range, and kept on the phone.
import 'package:material_ui/material_ui.dart';

import '../config/defaults.dart';
import '../core/app_update.dart';
import '../core/protocol.dart';
import '../core/settings.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';
import 'update_banner.dart';

class SettingsPage extends StatefulWidget {
  const SettingsPage({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<SettingsPage> createState() => _SettingsPageState();
}

class _SettingsPageState extends State<SettingsPage> {
  late final TextEditingController _server = TextEditingController(
    text: widget.controller.settings.server,
  );
  String? _serverErr;

  ViewerController get c => widget.controller;
  AppSettings get s => c.settings;

  @override
  void dispose() {
    _server.dispose();
    super.dispose();
  }

  void _saveServer() {
    final n = normalizeServer(_server.text);
    if (n == null) {
      setState(() => _serverErr = t('s_server_bad'));
      return;
    }
    setState(() => _serverErr = null);
    _server.text = n;
    s.update((x) => x.server = n);
  }

  void _toast(String key) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(t(key))));

  Future<bool> _confirm(String key) async =>
      await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          content: Text(t(key)),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: Text(t('no')),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: Text(t('yes')),
            ),
          ],
        ),
      ) ??
      false;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: s,
      builder: (context, _) => Scaffold(
        appBar: AppBar(backgroundColor: kBarColor, title: Text(t('settings'))),
        body: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 560),
            child: ListView(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 32),
              children: [
                _Section(t('s_server')),
                TextField(
                  key: const ValueKey('s-server'),
                  controller: _server,
                  keyboardType: TextInputType.url,
                  textDirection: TextDirection.ltr,
                  autocorrect: false,
                  decoration: InputDecoration(
                    labelText: t('s_server_addr'),
                    helperText: _serverErr == null
                        ? '${t('s_server_hint')}\n${t('s_server_apply')}'
                        : null,
                    helperMaxLines: 3,
                    errorText: _serverErr,
                    border: const OutlineInputBorder(),
                  ),
                  onSubmitted: (_) => _saveServer(),
                  onTapOutside: (_) => _saveServer(),
                ),
                _Section(t('s_picture')),
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  child: SegmentedButton<String>(
                    key: const ValueKey('s-quality'),
                    segments: [
                      for (final q in kQualityChoices)
                        ButtonSegment(value: q, label: Text(t('q_$q'))),
                    ],
                    selected: {s.quality},
                    onSelectionChanged: (v) =>
                        s.update((x) => x.quality = v.first),
                  ),
                ),
                if (s.quality == 'custom') ...[
                  _Slider(
                    keyName: 's-fps',
                    label: t('s_fps'),
                    unit: t('s_unit_fps'),
                    value: s.customFps.toDouble(),
                    min: kMinFps.toDouble(),
                    max: kMaxFps.toDouble(),
                    divisions: kMaxFps - kMinFps,
                    text: '${s.customFps}',
                    onChanged: (v) => s.update((x) => x.customFps = v.round()),
                  ),
                  _Slider(
                    keyName: 's-jpeg',
                    label: t('s_jpeg'),
                    value: s.customJpeg.toDouble(),
                    min: kMinJpegQuality.toDouble(),
                    max: kMaxJpegQuality.toDouble(),
                    divisions: (kMaxJpegQuality - kMinJpegQuality) ~/ 5,
                    text: '${s.customJpeg}%',
                    onChanged: (v) => s.update((x) => x.customJpeg = v.round()),
                  ),
                  _Slider(
                    keyName: 's-scale',
                    label: t('s_scale'),
                    value: s.customScale,
                    min: kMinScale,
                    max: kMaxScale,
                    divisions: 15,
                    text: '${(s.customScale * 100).round()}%',
                    onChanged: (v) =>
                        s.update((x) => x.customScale = (v * 20).round() / 20),
                  ),
                ] else
                  Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: Text(
                      '${s.qualityNumbers.fps} ${t('s_unit_fps')} · ${s.qualityNumbers.quality}% · ${(s.qualityNumbers.scale * 100).round()}%',
                      key: const ValueKey('quality-numbers'),
                      style: const TextStyle(color: kMutedColor, fontSize: 13),
                    ),
                  ),
                SwitchListTile(
                  key: const ValueKey('s-auto-quality'),
                  title: Text(t('s_auto_quality')),
                  subtitle: Text(t('s_auto_quality_hint')),
                  value: s.autoQuality,
                  onChanged: (v) => s.update((x) => x.autoQuality = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-fit-original'),
                  title: Text(t('s_fit_original')),
                  value: s.fit == 'original',
                  onChanged: (v) =>
                      s.update((x) => x.fit = v ? 'original' : 'fit'),
                ),
                _Row(
                  t('s_orientation'),
                  SegmentedButton<String>(
                    key: const ValueKey('s-orientation'),
                    segments: [
                      ButtonSegment(value: 'auto', label: Text(t('rot_auto'))),
                      ButtonSegment(
                        value: 'landscape',
                        label: Text(t('rot_landscape')),
                      ),
                      ButtonSegment(
                        value: 'portrait',
                        label: Text(t('rot_portrait')),
                      ),
                    ],
                    selected: {s.orientation},
                    onSelectionChanged: (v) =>
                        s.update((x) => x.orientation = v.first),
                  ),
                ),
                _Section(t('s_touch')),
                SwitchListTile(
                  key: const ValueKey('s-direct'),
                  title: Text(t('s_direct')),
                  subtitle: Text(t('s_direct_hint')),
                  value: s.directTouch,
                  onChanged: (v) => s.update((x) => x.directTouch = v),
                ),
                _Slider(
                  keyName: 's-sens',
                  label: t('s_sens'),
                  value: s.sensitivity,
                  min: kMinSensitivity,
                  max: kMaxSensitivity,
                  divisions: 14,
                  text: s.sensitivity.toStringAsFixed(1),
                  onChanged: (v) =>
                      s.update((x) => x.sensitivity = (v * 10).round() / 10),
                ),
                _Slider(
                  keyName: 's-wheel',
                  label: t('s_wheel'),
                  value: s.wheelK,
                  min: kMinWheelK,
                  max: kMaxWheelK,
                  divisions: 14,
                  text: s.wheelK.toStringAsFixed(1),
                  onChanged: (v) =>
                      s.update((x) => x.wheelK = (v * 2).round() / 2),
                ),
                _Slider(
                  keyName: 's-accel',
                  label: t('s_accel'),
                  value: s.acceleration,
                  min: kMinAccel,
                  max: kMaxAccel,
                  divisions: 20,
                  text: s.acceleration == 0
                      ? t('s_off')
                      : s.acceleration.toStringAsFixed(1),
                  onChanged: (v) =>
                      s.update((x) => x.acceleration = (v * 10).round() / 10),
                ),
                Text(
                  t('s_accel_hint'),
                  style: const TextStyle(color: kMutedColor, fontSize: 12),
                ),
                SwitchListTile(
                  key: const ValueKey('s-invert'),
                  title: Text(t('s_invert')),
                  value: s.invertScroll,
                  onChanged: (v) => s.update((x) => x.invertScroll = v),
                ),
                _Slider(
                  keyName: 's-long',
                  label: t('s_long'),
                  unit: t('s_unit_ms'),
                  value: s.longMs.toDouble(),
                  min: kMinLongMs.toDouble(),
                  max: kMaxLongMs.toDouble(),
                  divisions: (kMaxLongMs - kMinLongMs) ~/ 50,
                  text: '${s.longMs}',
                  onChanged: (v) => s.update((x) => x.longMs = v.round()),
                ),
                _Slider(
                  keyName: 's-tap-ms',
                  label: t('s_tap_ms'),
                  unit: t('s_unit_ms'),
                  value: s.tapMs.toDouble(),
                  min: kMinTapMs.toDouble(),
                  max: kMaxTapMs.toDouble(),
                  divisions: (kMaxTapMs - kMinTapMs) ~/ 20,
                  text: '${s.tapMs}',
                  onChanged: (v) => s.update((x) => x.tapMs = v.round()),
                ),
                _Slider(
                  keyName: 's-double-ms',
                  label: t('s_double_ms'),
                  unit: t('s_unit_ms'),
                  value: s.doubleMs.toDouble(),
                  min: kMinDoubleMs.toDouble(),
                  max: kMaxDoubleMs.toDouble(),
                  divisions: (kMaxDoubleMs - kMinDoubleMs) ~/ 50,
                  text: '${s.doubleMs}',
                  onChanged: (v) => s.update((x) => x.doubleMs = v.round()),
                ),
                _Slider(
                  keyName: 's-double-dist',
                  label: t('s_double_dist'),
                  value: s.doubleDist,
                  min: kMinDoubleDist,
                  max: kMaxDoubleDist,
                  divisions: (kMaxDoubleDist - kMinDoubleDist) ~/ 8,
                  text: '${s.doubleDist.round()}',
                  onChanged: (v) => s.update((x) => x.doubleDist = v.roundToDouble()),
                ),
                Text(
                  t('s_double_hint'),
                  style: const TextStyle(color: kMutedColor, fontSize: 12),
                ),
                SwitchListTile(
                  key: const ValueKey('s-pointer'),
                  title: Text(t('s_pointer')),
                  value: s.showPointer,
                  onChanged: (v) => s.update((x) => x.showPointer = v),
                ),
                _Slider(
                  keyName: 's-pointer-size',
                  label: t('s_pointer_size'),
                  value: s.pointerSize,
                  min: kMinPointerSize,
                  max: kMaxPointerSize,
                  divisions: ((kMaxPointerSize - kMinPointerSize) / kPointerSizeStep).round(),
                  text: '${(s.pointerSize * 100).round()}%',
                  onChanged: (v) => s.update(
                    (x) => x.pointerSize = (v / kPointerSizeStep).round() * kPointerSizeStep,
                  ),
                ),
                SwitchListTile(
                  key: const ValueKey('s-haptics'),
                  title: Text(t('s_haptics')),
                  value: s.haptics,
                  onChanged: (v) => s.update((x) => x.haptics = v),
                ),
                _Section(t('s_menu')),
                _Row(
                  t('s_menu_style'),
                  SegmentedButton<String>(
                    key: const ValueKey('s-menu-style'),
                    segments: [
                      ButtonSegment(
                        value: 'button',
                        label: Text(t('s_style_button')),
                      ),
                      ButtonSegment(
                        value: 'strip',
                        label: Text(t('s_style_strip')),
                      ),
                    ],
                    selected: {s.menuStyle},
                    onSelectionChanged: (v) =>
                        s.update((x) => x.menuStyle = v.first),
                  ),
                ),
                _Row(
                  t('s_menu_side'),
                  SegmentedButton<String>(
                    key: const ValueKey('s-menu-side'),
                    segments: [
                      ButtonSegment(
                        value: 'left',
                        label: Text(t('s_side_left')),
                      ),
                      ButtonSegment(
                        value: 'right',
                        label: Text(t('s_side_right')),
                      ),
                    ],
                    selected: {s.menuSide},
                    onSelectionChanged: (v) =>
                        s.update((x) => x.menuSide = v.first),
                  ),
                ),
                _Slider(
                  keyName: 's-menu-anim',
                  label: t('s_menu_speed'),
                  unit: t('s_unit_ms'),
                  value: s.menuAnimMs.toDouble(),
                  min: kMinMenuAnimMs.toDouble(),
                  max: kMaxMenuAnimMs.toDouble(),
                  divisions: (kMaxMenuAnimMs - kMinMenuAnimMs) ~/ 40,
                  text: '${s.menuAnimMs}',
                  onChanged: (v) => s.update((x) => x.menuAnimMs = v.round()),
                ),
                _Section(t('s_clipboard')),
                SwitchListTile(
                  key: const ValueKey('s-clip-sync'),
                  title: Text(t('s_clip_sync')),
                  subtitle: Text(t('clip_sync_hint')),
                  value: s.clipboardSync,
                  onChanged: (v) => s.update((x) => x.clipboardSync = v),
                ),
                _Section(t('s_files')),
                SwitchListTile(
                  key: const ValueKey('s-files'),
                  title: Text(t('s_files_on')),
                  subtitle: Text(t('s_files_hint')),
                  value: s.fileTransfer,
                  onChanged: (v) => s.update((x) => x.fileTransfer = v),
                ),
                _Slider(
                  keyName: 's-file-max',
                  label: t('s_file_max'),
                  value: s.fileMaxMb.toDouble(),
                  min: kMinFileMaxMb.toDouble(),
                  max: kMaxFileMaxMb.toDouble(),
                  divisions: (kMaxFileMaxMb - kMinFileMaxMb) ~/ kFileMaxStepMb,
                  text: '${s.fileMaxMb}',
                  unit: 'MB',
                  onChanged: (v) => s.update((x) => x.fileMaxMb = v.round()),
                ),
                _Section(t('s_mv_host')),
                SwitchListTile(
                  key: const ValueKey('s-mv-host'),
                  title: Text(t('s_mv_host_on')),
                  subtitle: Text(t('s_mv_host_hint')),
                  value: s.mvHost,
                  onChanged: (v) => s.update((x) => x.mvHost = v),
                ),
                if (s.mvHost) ...[
                  _Slider(
                    keyName: 's-mv-host-max',
                    label: t('s_mv_host_max'),
                    value: s.mvHostMax.toDouble(),
                    min: 2,
                    max: 8,
                    divisions: 6,
                    text: '${s.mvHostMax}',
                    onChanged: (v) => s.update((x) => x.mvHostMax = v.round()),
                  ),
                  _Row(
                    t('s_mv_host_mode'),
                    SegmentedButton<String>(
                      key: const ValueKey('s-mv-host-mode'),
                      segments: [
                        ButtonSegment(value: 'ask', label: Text(t('s_mv_mode_ask'))),
                        ButtonSegment(value: 'host', label: Text(t('s_mv_mode_host'))),
                      ],
                      selected: {s.mvHostMode},
                      onSelectionChanged: (v) => s.update((x) => x.mvHostMode = v.first),
                    ),
                  ),
                  SwitchListTile(
                    key: const ValueKey('s-mv-host-labels'),
                    title: Text(t('s_mv_host_labels')),
                    value: s.mvHostLabels,
                    onChanged: (v) => s.update((x) => x.mvHostLabels = v),
                  ),
                  SwitchListTile(
                    key: const ValueKey('s-mv-host-pointers'),
                    title: Text(t('s_mv_host_pointers')),
                    subtitle: Text(t('s_mv_host_pointers_hint')),
                    value: s.mvHostPointers,
                    onChanged: (v) => s.update((x) => x.mvHostPointers = v),
                  ),
                ],
                _Section(t('s_device')),
                SwitchListTile(
                  key: const ValueKey('s-awake'),
                  title: Text(t('s_keep_awake')),
                  value: s.keepAwake,
                  onChanged: (v) => s.update((x) => x.keepAwake = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-lock-end'),
                  title: Text(t('s_lock_end')),
                  subtitle: Text(t('s_lock_end_hint')),
                  value: s.lockOnEnd,
                  onChanged: (v) => s.update((x) => x.lockOnEnd = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-blank'),
                  title: Text(t('s_blank')),
                  subtitle: Text(t('s_blank_hint')),
                  value: s.blankButton,
                  onChanged: (v) => s.update((x) => x.blankButton = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-restart-btns'),
                  title: Text(t('s_restart_btns')),
                  subtitle: Text(t('s_restart_btns_hint')),
                  value: s.restartButtons,
                  onChanged: (v) => s.update((x) => x.restartButtons = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-auto-return'),
                  title: Text(t('s_auto_return')),
                  subtitle: Text(t('s_auto_return_hint')),
                  value: s.autoReturn,
                  onChanged: (v) => s.update((x) => x.autoReturn = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-chat-notify'),
                  title: Text(t('s_chat_notify')),
                  subtitle: Text(t('s_chat_notify_hint')),
                  value: s.chatNotify,
                  onChanged: (v) => c.setChatNotify(v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-resume'),
                  title: Text(t('s_resume')),
                  value: s.resumeSession,
                  onChanged: (v) => s.update((x) => x.resumeSession = v),
                ),
                SwitchListTile(
                  key: const ValueKey('s-remember'),
                  title: Text(t('s_remember')),
                  subtitle: Text(t('s_remember_hint')),
                  value: s.rememberPassword,
                  onChanged: (v) {
                    s.update((x) => x.rememberPassword = v);
                    if (!v) c.forgetSaved();
                  },
                ),
                ListTile(
                  key: const ValueKey('s-forget'),
                  leading: const Icon(Icons.delete_outline),
                  title: Text(t('s_forget')),
                  onTap: () async {
                    await c.forgetSaved();
                    if (mounted) _toast('s_forgot');
                  },
                ),
                ListTile(
                  key: const ValueKey('s-logout'),
                  leading: const Icon(Icons.logout),
                  title: Text(t('s_logout')),
                  subtitle: Text(t('s_logout_hint')),
                  onTap: () async {
                    final ok = await showDialog<bool>(
                      context: context,
                      builder: (ctx) => AlertDialog(
                        content: Text(t('s_logout_confirm')),
                        actions: [
                          TextButton(
                            key: const ValueKey('s-logout-no'),
                            onPressed: () => Navigator.pop(ctx, false),
                            child: Text(t('no')),
                          ),
                          FilledButton(
                            key: const ValueKey('s-logout-yes'),
                            onPressed: () => Navigator.pop(ctx, true),
                            child: Text(t('yes')),
                          ),
                        ],
                      ),
                    );
                    if (ok != true) return;
                    await c.logout();
                    if (mounted) _toast('s_logged_out');
                  },
                ),
                _Section(t('s_identity')),
                ListTile(
                  title: Text(
                    fmtId(c.me.id),
                    key: const ValueKey('s-my-id'),
                    textDirection: TextDirection.ltr,
                    style: const TextStyle(fontSize: 20, letterSpacing: 2),
                  ),
                  subtitle: Text(t('s_identity_hint')),
                ),
                ListTile(
                  key: const ValueKey('s-new-id'),
                  leading: const Icon(Icons.refresh),
                  title: Text(t('s_new_identity')),
                  enabled: c.sess == null && !c.connecting,
                  onTap: () async {
                    if (await _confirm('s_identity_hint') &&
                        await c.renewIdentity() &&
                        mounted)
                      { _toast('s_identity_done'); }
                  },
                ),
                const Divider(height: 28),
                OutlinedButton.icon(
                  key: const ValueKey('s-reset'),
                  icon: const Icon(Icons.restore),
                  label: Text(t('reset_defaults')),
                  onPressed: () async {
                    if (await _confirm('reset_confirm')) {
                      s.resetToDefaults();
                      _server.text = s.server;
                      if (mounted) _toast('reset_done');
                    }
                  },
                ),
                _Section(t('s_about')),
                ListTile(
                  key: const ValueKey('s-version'),
                  title: Text(
                    '${t('app_name')} · ${t('s_version')} $kAppVersion ($kAppBuild)',
                    textDirection: TextDirection.ltr,
                  ),
                ),
                if (c.updates != null) ...[
                  SwitchListTile(
                    key: const ValueKey('s-auto-update'),
                    title: Text(t('s_auto_update')),
                    subtitle: Text(t('s_auto_update_hint')),
                    value: s.autoUpdate,
                    onChanged: (v) => s.update((x) => x.autoUpdate = v),
                  ),
                  ListenableBuilder(
                    listenable: c.updates!,
                    builder: (context, _) {
                      final u = c.updates!;
                      return ListTile(
                        key: const ValueKey('s-check-update'),
                        leading: const Icon(Icons.system_update),
                        title: Text(t('s_check_update')),
                        subtitle: Text(updateStatusText(u)),
                        enabled: u.state != UpdateState.checking && u.state != UpdateState.downloading,
                        onTap: () => u.check(manual: true),
                      );
                    },
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row(this.label, this.child);
  final String label;
  final Widget child;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 6),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label),
        const SizedBox(height: 6),
        SizedBox(width: double.infinity, child: child),
      ],
    ),
  );
}

class _Section extends StatelessWidget {
  const _Section(this.title);
  final String title;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 22, bottom: 6),
    child: Text(
      title,
      style: const TextStyle(
        color: kBrandLight,
        fontWeight: FontWeight.w700,
        fontSize: 14,
      ),
    ),
  );
}

class _Slider extends StatelessWidget {
  const _Slider({
    required this.keyName,
    required this.label,
    required this.value,
    required this.min,
    required this.max,
    required this.text,
    required this.onChanged,
    this.divisions,
    this.unit,
  });
  final String keyName, label, text;
  final String? unit;
  final double value, min, max;
  final int? divisions;
  final ValueChanged<double> onChanged;
  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      Padding(
        padding: const EdgeInsets.only(top: 6),
        child: Row(
          children: [
            Expanded(child: Text(label)),
            Text(
              unit == null ? text : '$text $unit',
              style: const TextStyle(color: kMutedColor),
            ),
          ],
        ),
      ),
      Slider(
        key: ValueKey(keyName),
        value: value.clamp(min, max),
        min: min,
        max: max,
        divisions: divisions,
        onChanged: onChanged,
      ),
    ],
  );
}
