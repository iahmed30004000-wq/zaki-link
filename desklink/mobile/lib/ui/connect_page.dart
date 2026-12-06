// The first screen: the other PC's number + password, and the state of the link to the relay.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/protocol.dart';
import '../core/relay.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'settings_page.dart';
import 'theme.dart';

/// Shows 123456789 as "123 456 789" while the person types.
class IdFormatter extends TextInputFormatter {
  @override
  TextEditingValue formatEditUpdate(TextEditingValue old, TextEditingValue next) {
    final d = next.text.replaceAll(RegExp(r'\D'), '');
    final digits = d.length > 9 ? d.substring(0, 9) : d;
    final text = fmtId(digits);
    return TextEditingValue(text: text, selection: TextSelection.collapsed(offset: text.length));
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
  bool _showPw = false;

  ViewerController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    _prefill();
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
    _id.dispose();
    _pw.dispose();
    super.dispose();
  }

  void _go() {
    FocusScope.of(context).unfocus();
    c.connect(_id.text, _pw.text);
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: c,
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
            title: Row(children: [
              Image.asset('assets/logo.png', width: 28, height: 28),
              const SizedBox(width: 10),
              Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(t('app_name'), style: const TextStyle(fontWeight: FontWeight.w700, fontSize: 18)),
                Text(t('tagline'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
              ]),
            ]),
            actions: [
              IconButton(
                key: const ValueKey('b-settings'),
                tooltip: t('settings'),
                icon: const Icon(Icons.settings),
                onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => SettingsPage(controller: c))),
              ),
            ],
          ),
          body: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 480),
              child: ListView(padding: const EdgeInsets.all(18), children: [
                Row(children: [
                  Container(width: 10, height: 10, decoration: BoxDecoration(color: chipColor, shape: BoxShape.circle)),
                  const SizedBox(width: 8),
                  Text(chipText, key: const ValueKey('server-state'), style: const TextStyle(fontSize: 13)),
                  const Spacer(),
                  if (state == WsState.on) Text('${t('my_id')}: ${fmtId(c.me.id)}', key: const ValueKey('my-id'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                ]),
                const SizedBox(height: 14),
                Container(
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(color: kPanelColor, borderRadius: BorderRadius.circular(12)),
                  child: Text(t('connect_hint'), style: const TextStyle(fontSize: 13.5, height: 1.5)),
                ),
                const SizedBox(height: 18),
                TextField(
                  key: const ValueKey('in-id'),
                  controller: _id,
                  enabled: !busy,
                  keyboardType: TextInputType.number,
                  textAlign: TextAlign.center,
                  textDirection: TextDirection.ltr,
                  style: const TextStyle(fontSize: 22, letterSpacing: 2),
                  inputFormatters: [IdFormatter()],
                  decoration: InputDecoration(labelText: t('remote_id'), border: const OutlineInputBorder()),
                  textInputAction: TextInputAction.next,
                ),
                const SizedBox(height: 14),
                TextField(
                  key: const ValueKey('in-pw'),
                  controller: _pw,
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
                      icon: Icon(_showPw ? Icons.visibility_off : Icons.visibility),
                      onPressed: () => setState(() => _showPw = !_showPw),
                    ),
                  ),
                  onSubmitted: (_) => _go(),
                ),
                if (c.error.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 12),
                    child: Text(c.error, key: const ValueKey('err'), style: TextStyle(color: Theme.of(context).colorScheme.error, fontSize: 14)),
                  ),
                const SizedBox(height: 18),
                FilledButton(
                  key: const ValueKey('btn-connect'),
                  onPressed: busy || !c.online ? null : _go,
                  style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(50)),
                  child: busy
                      ? Row(mainAxisAlignment: MainAxisAlignment.center, children: [
                          const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2.5)),
                          const SizedBox(width: 10),
                          Text(c.connectingLabel),
                        ])
                      : Text(t('connect'), style: const TextStyle(fontSize: 17)),
                ),
                if (busy)
                  TextButton(key: const ValueKey('btn-cancel'), onPressed: c.cancelConnect, child: Text(t('close'))),
              ]),
            ),
          ),
        );
      },
    );
  }
}
