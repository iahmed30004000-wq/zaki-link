// The first screen: the other PC's number + password, and the state of the link to the relay.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/account_gate.dart';
import '../core/device_book.dart';
import '../core/protocol.dart';
import '../core/relay.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'device_name_dialog.dart';
import 'host_page.dart';
import 'settings_page.dart';
import 'update_banner.dart';
import 'theme.dart';

final RegExp _digitsAndSpaces = RegExp(r'^[\d\s]*$');
final RegExp _nonDigit = RegExp(r'\D');

/// Shows 123456789 as "123 456 789" while the person types.
class IdFormatter extends TextInputFormatter {
  @override
  TextEditingValue formatEditUpdate(
    TextEditingValue old,
    TextEditingValue next,
  ) {
    // a user name (or a pasted name + password) is left exactly as typed; only a number is shown in groups of three
    if (!_digitsAndSpaces.hasMatch(next.text)) return next;
    final d = next.text.replaceAll(_nonDigit, '');
    final digits = d.length > 9 ? d.substring(0, 9) : d;
    final text = fmtId(digits);
    return TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
  }
}

class ConnectPage extends StatefulWidget {
  const ConnectPage({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<ConnectPage> createState() => _ConnectPageState();
}

class _ConnectPageState extends State<ConnectPage> {
  final TextEditingController _id = TextEditingController();
  final TextEditingController _pw = TextEditingController();
  final FocusNode _pwFocus = FocusNode();
  bool _showPw = false;
  bool _keepPw = true; // «keep this device's password»: ticked for a new device, and not ticked again for one the person said no to
  String _hint = '';
  Set<String> _saved = {}; // devices whose password is kept on this phone

  ViewerController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    _prefill();
    _id.addListener(_onIdText);
    c.devices.addListener(_loadSaved);
    c.addListener(_onController);
    _loadSaved();
  }

  /// The PC refused the saved password (it changed): the device stays in the list, its number is put in the box and the password is asked for.
  void _onController() {
    final id = c.takeNeedPassword();
    if (id == null || !mounted) return;
    setState(() {
      _saved = {..._saved}..remove(id);
      _id.text = fmtId(id);
      _pw.clear();
      _keepPw = true;
    });
    _pwFocus.requestFocus();
  }

  /// A name + password pasted from the other device's «copy» button fills both boxes.
  void _onIdText() {
    final text = _id.text;
    if (!text.contains(kLabelUser) && !text.contains(kLabelPw)) return;
    final cred = parseCredentials(text);
    if (cred == null) return;
    _id.text = cred.id != null ? fmtId('${cred.id}') : cred.alias!;
    _pw.text = cred.password!;
    setState(() => _hint = t('cred_pasted'));
  }

  Future<void> _loadSaved() async {
    final ids = c.devices.ids;
    final have = <String>{};
    for (final id in ids) {
      if (await c.identities.passwordFor(id) != null) have.add(id);
    }
    if (mounted) setState(() => _saved = have);
  }

  Future<void> _prefill() async {
    final last = c.settings.lastDeviceId;
    if (last.isEmpty) return;
    _id.text = fmtId(last);
    if (c.settings.rememberPassword) {
      final pw = await c.identities.passwordFor(last);
      if (pw != null && mounted && _pw.text.isEmpty) _pw.text = pw;
    }
  }

  @override
  void dispose() {
    _id.removeListener(_onIdText);
    c.devices.removeListener(_loadSaved);
    c.removeListener(_onController);
    _pwFocus.dispose();
    _id.dispose();
    _pw.dispose();
    super.dispose();
  }

  void _go() {
    FocusScope.of(context).unfocus();
    setState(() => _hint = '');
    c.connect(_id.text, _pw.text, keepPw: _keepPw);
  }

  /// One tap on a device: connect with its saved password, or fill in its number and ask for the password.
  Future<void> _tapDevice(DeviceEntry d) async {
    if (c.connecting) return;
    FocusScope.of(context).unfocus();
    if (await c.connectSaved(d.id)) {
      if (mounted) setState(() => _hint = '');
      return;
    }
    if (!mounted) return;
    setState(() {
      _id.text = fmtId(d.id);
      _pw.clear();
      _keepPw = !d.noPassword;
      _hint = t('dev_enter_pw');
    });
    _pwFocus.requestFocus();
  }

  Future<void> _forget(DeviceEntry d) async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        content: Text(t('dev_forget_confirm')),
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
    );
    if (ok == true) await c.forgetDevice(d.id);
  }

  /// «Last connected: 5 minutes ago» (an older entry without a time says it is not known).
  String _whenText(DeviceEntry d) {
    if (d.lastAt <= 0) return t('ago_none');
    final s = DateTime.now().difference(DateTime.fromMillisecondsSinceEpoch(d.lastAt)).inSeconds;
    if (s < 60) return t('ago_now');
    if (s < 3600) return t('ago_min', {'n': s ~/ 60});
    if (s < 86400) return t('ago_hour', {'n': s ~/ 3600});
    return t('ago_day', {'n': s ~/ 86400});
  }

  /// «Forget the saved password»: only the password goes (the device stays, and the box is not ticked again for it).
  Future<void> _forgetPassword(DeviceEntry d) async {
    await c.forgetDevicePassword(d.id);
    if (!mounted) return;
    setState(() {
      _saved = {..._saved}..remove(d.id);
      _hint = t('dev_pw_forgot');
    });
  }

  /// «Clear all»: after a confirmation, every device, its password and its trust key.
  Future<void> _clearAll() async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        content: Text(t('dev_clear_confirm')),
        actions: [
          TextButton(
            key: const ValueKey('clear-all-no'),
            onPressed: () => Navigator.pop(ctx, false),
            child: Text(t('no')),
          ),
          FilledButton(
            key: const ValueKey('clear-all-yes'),
            onPressed: () => Navigator.pop(ctx, true),
            child: Text(t('yes')),
          ),
        ],
      ),
    );
    if (ok == true) {
      await c.clearBook();
      if (mounted) setState(() => _saved = {});
    }
  }

  Widget _deviceTile(DeviceEntry d) => Material(
    color: Colors.transparent,
    child: ListTile(
      key: ValueKey('dev-${d.id}'),
      dense: true,
      contentPadding: const EdgeInsets.symmetric(horizontal: 4),
      enabled: !c.connecting && c.online,
      onTap: () => _tapDevice(d),
      onLongPress: () => _forget(d),
      leading: IconButton(
        key: ValueKey('fav-${d.id}'),
        tooltip: t(d.favorite ? 'dev_remove_fav' : 'dev_add_fav'),
        icon: Icon(
          d.favorite ? Icons.star : Icons.star_border,
          color: d.favorite ? const Color(0xFFFFC857) : kMutedColor,
        ),
        onPressed: () => c.devices.setFavorite(d.id, !d.favorite),
      ),
      title: Text(
        d.title.isEmpty ? t('dev_unnamed') : d.title,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
      subtitle: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            fmtId(d.id),
            textDirection: TextDirection.ltr,
            style: const TextStyle(letterSpacing: 1.5),
          ),
          Text(
            _whenText(d),
            key: ValueKey('when-${d.id}'),
            style: const TextStyle(fontSize: 11.5, color: kMutedColor),
          ),
        ],
      ),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          IconButton(
            key: ValueKey('rename-${d.id}'),
            tooltip: t('dev_rename'),
            icon: const Icon(Icons.edit, size: 18, color: kMutedColor),
            onPressed: () => showDeviceNameDialog(context, c.devices, d.id),
          ),
          if (c.isTrusted(int.tryParse(d.id) ?? -1))
            Icon(
              Icons.verified_user,
              key: ValueKey('trusted-${d.id}'),
              size: 18,
              color: kBrandLight,
              semanticLabel: t('dev_trusted'),
            )
          else if (_saved.contains(d.id))
            IconButton(
              key: ValueKey('forget-pw-${d.id}'),
              tooltip: t('dev_forget_pw'),
              icon: const Icon(Icons.key, size: 18, color: kBrandLight),
              onPressed: () => _forgetPassword(d),
            )
          else
            const Icon(Icons.chevron_left, color: kMutedColor),
        ],
      ),
    ),
  );

  List<Widget> _deviceList() {
    final fav = c.devices.favorites, rec = c.devices.recents;
    if (fav.isEmpty && rec.isEmpty) return const [];
    Widget head(String text) => Padding(
      padding: const EdgeInsets.only(top: 6, bottom: 2),
      child: Text(
        text,
        style: const TextStyle(
          color: kBrandLight,
          fontWeight: FontWeight.w700,
          fontSize: 13,
        ),
      ),
    );
    return [
      Container(
        key: const ValueKey('device-list'),
        padding: const EdgeInsets.fromLTRB(12, 6, 12, 8),
        decoration: BoxDecoration(
          color: kPanelColor,
          borderRadius: BorderRadius.circular(12),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (fav.isNotEmpty) ...[
              head(t('dev_favorites')),
              for (final d in fav) _deviceTile(d),
            ],
            if (rec.isNotEmpty) ...[
              head(t('dev_recent')),
              for (final d in rec) _deviceTile(d),
            ],
            Padding(
              padding: const EdgeInsets.only(top: 4),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      t('dev_tap_hint'),
                      style: const TextStyle(fontSize: 11.5, color: kMutedColor),
                    ),
                  ),
                  TextButton(
                    key: const ValueKey('clear-all'),
                    onPressed: c.connecting ? null : _clearAll,
                    child: Text(t('dev_clear_all'), style: const TextStyle(fontSize: 12)),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
      const SizedBox(height: 18),
    ];
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Listenable.merge([c, c.devices, if (c.host != null) c.host!]),
      builder: (context, _) {
        final busy = c.connecting;
        final state = c.wsState;
        final (chipText, chipColor) = switch (state) {
          WsState.on => (t('server_on'), const Color(0xFF1F9D55)),
          WsState.wait => (t('server_wait'), const Color(0xFFD9A441)),
          WsState.off => (t('server_off'), const Color(0xFFE5675A)),
        };
        return Scaffold(
          appBar: AppBar(
            backgroundColor: kBarColor,
            title: Row(
              children: [
                Image.asset('assets/logo.png', width: 28, height: 28),
                const SizedBox(width: 10),
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      t('app_name'),
                      style: const TextStyle(
                        fontWeight: FontWeight.w700,
                        fontSize: 18,
                      ),
                    ),
                    Text(
                      t('tagline'),
                      style: const TextStyle(fontSize: 12, color: kMutedColor),
                    ),
                  ],
                ),
              ],
            ),
            actions: [
              if (c.host != null)
                IconButton(
                  key: const ValueKey('b-host'),
                  tooltip: t('host_open'),
                  icon: Icon(c.host!.on ? Icons.screen_share : Icons.screen_share_outlined),
                  onPressed: () => Navigator.of(context).push(
                    MaterialPageRoute<void>(
                      builder: (_) => HostPage(controller: c),
                    ),
                  ),
                ),
              IconButton(
                key: const ValueKey('b-settings'),
                tooltip: t('settings'),
                icon: const Icon(Icons.settings),
                onPressed: () => Navigator.of(context).push(
                  MaterialPageRoute<void>(
                    builder: (_) => SettingsPage(controller: c),
                  ),
                ),
              ),
            ],
          ),
          body: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 480),
              child: ListView(
                padding: const EdgeInsets.all(18),
                children: [
                  if (c.updates != null) UpdateBanner(updates: c.updates!),
                  Row(
                    children: [
                      Container(
                        width: 10,
                        height: 10,
                        decoration: BoxDecoration(
                          color: chipColor,
                          shape: BoxShape.circle,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Text(
                        chipText,
                        key: const ValueKey('server-state'),
                        style: const TextStyle(fontSize: 13),
                      ),
                      const Spacer(),
                      if (state == WsState.on)
                        Text(
                          '${t('my_id')}: ${fmtId(c.me.id)}',
                          key: const ValueKey('my-id'),
                          style: const TextStyle(
                            fontSize: 12,
                            color: kMutedColor,
                          ),
                        ),
                    ],
                  ),
                  const SizedBox(height: 14),
                  Container(
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: kPanelColor,
                      borderRadius: BorderRadius.circular(12),
                    ),
                    child: Text(
                      t('connect_hint'),
                      style: const TextStyle(fontSize: 13.5, height: 1.5),
                    ),
                  ),
                  const SizedBox(height: 18),
                  ..._deviceList(),
                  TextField(
                    key: const ValueKey('in-id'),
                    controller: _id,
                    enabled: !busy,
                    keyboardType: TextInputType.text,
                    autocorrect: false,
                    enableSuggestions: false,
                    textAlign: TextAlign.center,
                    textDirection: TextDirection.ltr,
                    style: const TextStyle(fontSize: 22, letterSpacing: 2),
                    inputFormatters: [LengthLimitingTextInputFormatter(300), IdFormatter()],
                    decoration: InputDecoration(
                      labelText: t('remote_id'),
                      border: const OutlineInputBorder(),
                    ),
                    textInputAction: TextInputAction.next,
                  ),
                  const SizedBox(height: 14),
                  TextField(
                    key: const ValueKey('in-pw'),
                    controller: _pw,
                    focusNode: _pwFocus,
                    enabled: !busy,
                    obscureText: !_showPw,
                    autocorrect: false,
                    enableSuggestions: false,
                    textAlign: TextAlign.center,
                    textDirection: TextDirection.ltr,
                    style: const TextStyle(fontSize: 20, letterSpacing: 2),
                    decoration: InputDecoration(
                      labelText: t('password'),
                      border: const OutlineInputBorder(),
                      suffixIcon: IconButton(
                        tooltip: t(_showPw ? 'hide_password' : 'show_password'),
                        icon: Icon(
                          _showPw ? Icons.visibility_off : Icons.visibility,
                        ),
                        onPressed: () => setState(() => _showPw = !_showPw),
                      ),
                    ),
                    onSubmitted: (_) => _go(),
                  ),
                  CheckboxListTile(
                    key: const ValueKey('keep-pw'),
                    value: _keepPw,
                    onChanged: busy ? null : (v) => setState(() => _keepPw = v ?? true),
                    dense: true,
                    visualDensity: VisualDensity.compact,
                    contentPadding: EdgeInsets.zero,
                    controlAffinity: ListTileControlAffinity.leading,
                    title: Text(t('keep_pw'), style: const TextStyle(fontSize: 13.5)),
                  ),
                  if (_hint.isNotEmpty && c.error.isEmpty)
                    Padding(
                      padding: const EdgeInsets.only(top: 12),
                      child: Text(
                        _hint,
                        key: const ValueKey('dev-hint'),
                        style: const TextStyle(
                          color: kBrandLight,
                          fontSize: 14,
                        ),
                      ),
                    ),
                  if (c.error.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(top: 12),
                      child: Text(
                        c.error,
                        key: const ValueKey('err'),
                        style: TextStyle(
                          color: Theme.of(context).colorScheme.error,
                          fontSize: 14,
                        ),
                      ),
                    ),
                  const SizedBox(height: 18),
                  FilledButton(
                    key: const ValueKey('btn-connect'),
                    onPressed: busy || !c.online ? null : _go,
                    style: FilledButton.styleFrom(
                      minimumSize: const Size.fromHeight(50),
                    ),
                    child: busy
                        ? Row(
                            mainAxisAlignment: MainAxisAlignment.center,
                            children: [
                              const SizedBox(
                                width: 18,
                                height: 18,
                                child: CircularProgressIndicator(
                                  strokeWidth: 2.5,
                                ),
                              ),
                              const SizedBox(width: 10),
                              Text(c.connectingLabel),
                            ],
                          )
                        : Text(
                            t('connect'),
                            style: const TextStyle(fontSize: 17),
                          ),
                  ),
                  if (busy)
                    TextButton(
                      key: const ValueKey('btn-cancel'),
                      onPressed: c.cancelConnect,
                      child: Text(t('close')),
                    ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}
