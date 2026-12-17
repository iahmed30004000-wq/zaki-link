// «Share this phone» (step 9): the switch, the phone's number / user name / password to give to the other person, whether touches are
// possible, and who is looking right now. OFF every time the app starts. Everything that matters is a plain sentence.
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../core/account_gate.dart';
import '../core/file_transfer.dart';
import '../core/host/host_controller.dart';
import '../core/host/host_core.dart';
import '../core/host/host_mv.dart';
import '../core/protocol.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'files_sheet.dart';
import 'host_guide.dart';
import 'theme.dart';

class HostPage extends StatefulWidget {
  const HostPage({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<HostPage> createState() => _HostPageState();
}

class _HostPageState extends State<HostPage> with WidgetsBindingObserver {
  bool _show = false;
  final TextEditingController _chatText = TextEditingController();

  ViewerController get c => widget.controller;
  HostController get h => c.host!;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    h.refreshState();
    h.setChatOpen(true, notify: false); // the page is on screen: what arrives is read at once (no notify while the tree is building)
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    h.setChatOpen(false, notify: false);
    _chatText.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // back from Android's accessibility settings: look again
    if (state == AppLifecycleState.resumed) h.refreshState();
  }

  void _sendChat() {
    h.sendChat(_chatText.text);
    _chatText.clear();
  }

  void _say(String key) => ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(t(key))));

  Future<void> _editName() async {
    final ctl = TextEditingController(text: h.alias);
    final v = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(t('host_edit_user')),
        content: TextField(
          key: const ValueKey('host-user-field'),
          controller: ctl,
          autofocus: true,
          maxLength: 24,
          decoration: InputDecoration(helperText: t('host_user_hint')),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx), child: Text(t('no'))),
          FilledButton(onPressed: () => Navigator.pop(ctx, ctl.text), child: Text(t('yes'))),
        ],
      ),
    );
    ctl.dispose();
    if (v == null) return;
    final err = await h.setAlias(v);
    if (err != null && mounted) _say(err);
  }

  void _openGuide() => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => HostGuidePage(host: h)));

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Listenable.merge([h, c, c.hostFiles]),
      builder: (context, _) {
        return Scaffold(
          appBar: AppBar(backgroundColor: kBarColor, title: Text(t('host_title'))),
          body: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 560),
              child: ListView(
                padding: const EdgeInsets.fromLTRB(16, 12, 16, 32),
                children: [
                  Text(t('host_intro')),
                  const SizedBox(height: 8),
                  SwitchListTile(
                    key: const ValueKey('host-switch'),
                    title: Text(t('host_switch')),
                    subtitle: Text(t(h.on ? 'host_on' : 'host_off')),
                    value: h.on,
                    onChanged: h.starting
                        ? null
                        : (v) async {
                            if (v) {
                              await h.turnOn();
                            } else {
                              await h.turnOff();
                            }
                          },
                  ),
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16),
                    child: Text(t('host_switch_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                  ),
                  if (h.error != null)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
                      child: Text(t(h.error!), key: const ValueKey('host-error'), style: const TextStyle(color: Color(0xFFE5675A))),
                    ),
                  if (h.error == 'host_err_capture')
                    Padding(
                      padding: const EdgeInsets.fromLTRB(16, 4, 16, 0),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(t('host_err_capture_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                          // asks Android's question again: nothing is switched on unless the person answers it
                          TextButton.icon(
                            key: const ValueKey('host-retry'),
                            onPressed: h.starting ? null : () => h.turnOn(),
                            icon: const Icon(Icons.refresh),
                            label: Text(t('host_retry')),
                          ),
                        ],
                      ),
                    ),
                  const Divider(height: 28),
                  _Line(label: t('host_number'), value: fmtId(c.me.id), k: 'host-number'),
                  _Line(
                    label: t('host_user'),
                    value: h.alias,
                    k: 'host-user',
                    trailing: IconButton(key: const ValueKey('host-edit-user'), tooltip: t('host_edit_user'), icon: const Icon(Icons.edit), onPressed: _editName),
                  ),
                  _Line(
                    label: t('host_pw'),
                    // hidden while somebody is looking: what is on this screen is on theirs too
                    value: _show && !h.inSession ? h.password : '••••••••••••',
                    k: 'host-pw',
                    trailing: Row(mainAxisSize: MainAxisSize.min, children: [
                      IconButton(
                        key: const ValueKey('host-show-pw'),
                        tooltip: t(_show ? 'hide_password' : 'show_password'),
                        icon: Icon(_show ? Icons.visibility_off : Icons.visibility),
                        onPressed: h.inSession ? null : () => setState(() => _show = !_show),
                      ),
                      IconButton(
                      key: const ValueKey('host-new-pw'),
                      tooltip: t('host_new_pw'),
                      icon: const Icon(Icons.refresh),
                      onPressed: () async {
                        await h.renewPassword();
                        if (mounted) _say('host_new_pw_done');
                      },
                    ),
                    ]),
                  ),
                  const SizedBox(height: 8),
                  OutlinedButton.icon(
                    key: const ValueKey('host-copy'),
                    icon: const Icon(Icons.copy),
                    label: Text(t('host_copy')),
                    onPressed: h.inSession
                        ? null
                        : () async {
                      await Clipboard.setData(ClipboardData(text: copyText(h.alias, h.password)));
                      if (mounted) _say('host_copied');
                    },
                  ),
                  const Divider(height: 28),
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    title: Text(t('host_control')),
                    subtitle: Text(t(h.accessibilityOn ? 'host_control_on' : 'host_control_off'), key: const ValueKey('host-control-state')),
                    leading: Icon(h.accessibilityOn ? Icons.check_circle : Icons.info_outline, color: h.accessibilityOn ? const Color(0xFF1F9D55) : kMutedColor),
                  ),
                  if (!h.accessibilityOn)
                    Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: TextButton(
                        key: const ValueKey('host-open-accessibility'),
                        onPressed: h.device.openAccessibilitySettings,
                        child: Text(t('host_control_open')),
                      ),
                    ),
                  // Android 13+ from an APK: the system may refuse the switch («App was denied access») until restricted settings are allowed
                  if (!h.accessibilityOn && h.device.restrictedLikely)
                    Container(
                      key: const ValueKey('host-restricted'),
                      margin: const EdgeInsets.only(top: 6),
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(color: kBarColor, borderRadius: BorderRadius.circular(12), border: Border.all(color: const Color(0xFFE5B83C))),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Text(t('host_restricted_title'), style: const TextStyle(fontWeight: FontWeight.w700)),
                          const SizedBox(height: 4),
                          Text(t('host_restricted_body')),
                          const SizedBox(height: 10),
                          FilledButton(key: const ValueKey('host-open-appinfo'), onPressed: h.device.openAppInfo, child: Text(t('guide_open_appinfo'))),
                        ],
                      ),
                    )
                  else if (!h.accessibilityOn)
                    Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: TextButton(key: const ValueKey('host-restricted-hint'), onPressed: _openGuide, child: Text(t('host_restricted_hint'))),
                    ),
                  Align(
                    alignment: AlignmentDirectional.centerStart,
                    child: TextButton.icon(key: const ValueKey('host-guide-open'), icon: const Icon(Icons.menu_book), onPressed: _openGuide, label: Text(t('host_guide_open'))),
                  ),
                  if (h.missed.isNotEmpty) ...[
                    const Divider(height: 28),
                    Text(t('host_missed_title'), style: const TextStyle(fontWeight: FontWeight.w700)),
                    const SizedBox(height: 6),
                    for (final k in h.missed)
                      Padding(
                        key: ValueKey('host-missed-${k.viewer}'),
                        padding: const EdgeInsets.only(bottom: 6),
                        child: Text(t(k.why == 'off' ? 'host_missed_off' : 'host_missed_no_answer', {'id': fmtId(k.viewer)})),
                      ),
                    TextButton(key: const ValueKey('host-missed-clear'), onPressed: h.clearMissed, child: Text(t('host_missed_clear'))),
                  ],
                  if (c.audio case final a?) ...[
                    const Divider(height: 28),
                    SwitchListTile(
                      key: const ValueKey('host-sound-switch'),
                      contentPadding: EdgeInsets.zero,
                      title: Text(t('host_sound')),
                      subtitle: Text(t(a.shareSound ? 'host_sound_on' : 'host_sound_off')),
                      value: a.shareSound,
                      onChanged: a.supported || a.shareSound ? (v) => a.setShare(v) : null,
                    ),
                    Text(t('host_sound_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                    if (a.sharingCount > 0)
                      Padding(
                        padding: const EdgeInsets.only(top: 4),
                        child: Text(t('host_sound_now', {'n': '${a.sharingCount}'}), key: const ValueKey('host-sound-now')),
                      ),
                  ],
                  if (!h.core.trust.isEmpty) ...[
                    const Divider(height: 28),
                    Text(t('host_trusted'), style: const TextStyle(fontWeight: FontWeight.w700)),
                    const SizedBox(height: 4),
                    Text(t('host_trusted_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                    for (final r in h.core.trust.list)
                      ListTile(
                        key: ValueKey('host-trusted-${r.viewer}'),
                        contentPadding: EdgeInsets.zero,
                        title: Text(r.name.isNotEmpty ? r.name : fmtId(r.viewer)),
                        subtitle: Text('${fmtId(r.viewer)} · ${t(r.control ? 'host_with_control' : 'host_view_only')}'),
                        trailing: TextButton(
                          key: ValueKey('host-untrust-${r.viewer}'),
                          onPressed: () => h.core.revokeTrust(r.viewer),
                          child: Text(t('host_untrust')),
                        ),
                      ),
                    if (h.core.trust.list.length > 1)
                      TextButton(key: const ValueKey('host-untrust-all'), onPressed: h.core.revokeAllTrust, child: Text(t('host_untrust_all'))),
                  ],
                  const Divider(height: 28),
                  Text(t('host_sessions'), style: const TextStyle(fontWeight: FontWeight.w700)),
                  const SizedBox(height: 6),
                  if (h.core.sessions.isEmpty) Text(t('host_none'), style: const TextStyle(color: kMutedColor)),
                  if (h.core.mvOn && h.core.sessions.length > 1)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 6),
                      child: Text(
                        t(h.core.holder == null ? (h.core.hostHeld ? 'host_mv_you_hold' : 'host_mv_nobody') : 'host_mv_one_holds'),
                        key: const ValueKey('host-mv-line'),
                        style: const TextStyle(fontSize: 12, color: kMutedColor),
                      ),
                    ),
                  if (h.core.mvOn && h.core.holder != null)
                    Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: TextButton(key: const ValueKey('host-mv-take'), onPressed: h.core.mvHostTake, child: Text(t('host_mv_take_back'))),
                    ),
                  for (final s in h.core.sessions)
                    ListTile(
                      key: ValueKey('host-session-${s.id}'),
                      contentPadding: EdgeInsets.zero,
                      leading: h.core.mvOn
                          ? Container(key: ValueKey('host-color-${s.id}'), width: 14, height: 14, decoration: BoxDecoration(color: mvColorValue(s.color), shape: BoxShape.circle))
                          : null,
                      title: Text(s.name.isNotEmpty ? s.name : fmtId(s.id)),
                      subtitle: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(t(s.grant == HostGrant.control ? 'host_with_control' : 'host_view_only')),
                          Text(t('host_frames', {'n': '${s.sent}'}), key: ValueKey('host-frames-${s.id}'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                          if (h.core.noPictures(s))
                            Text(t('host_no_frames'), key: ValueKey('host-noframes-${s.id}'), style: const TextStyle(fontSize: 12, color: Color(0xFFE5675A))),
                        ],
                      ),
                      trailing: !h.core.mvOn
                          ? TextButton(
                              key: ValueKey('host-end-${s.id}'),
                              onPressed: () => h.endSession(s.id),
                              child: Text(t('host_end')),
                            )
                          : Wrap(
                        crossAxisAlignment: WrapCrossAlignment.center,
                        children: [
                          if (h.core.mvOn && s.control && h.core.holder != s.id)
                            TextButton(key: ValueKey('host-mv-give-${s.id}'), onPressed: () => h.core.mvGive(s.id), child: Text(t(h.core.asked.contains(s.id) ? 'host_mv_give_asked' : 'host_mv_give'))),
                          if (h.core.mvOn && h.core.sessions.length > 1)
                            TextButton(
                              key: ValueKey('host-mv-watch-${s.id}'),
                              onPressed: () => h.core.mvSetControl(s.id, !s.control),
                              child: Text(t(s.control ? 'host_mv_watch_only' : 'host_mv_allow')),
                            ),
                          TextButton(
                            key: ValueKey('host-end-${s.id}'),
                            onPressed: () => h.endSession(s.id),
                            child: Text(t('host_end')),
                          ),
                        ],
                      ),
                    ),
                  if (h.core.hasSession) ..._sessionTools(),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

extension _HostTools on _HostPageState {
  /// chat and files with whoever is in (only while somebody is)
  List<Widget> _sessionTools() {
    final lines = h.chat.length > 30 ? h.chat.sublist(h.chat.length - 30) : h.chat;
    final why = c.hostFilesBlockedReason;
    return [
      const Divider(height: 28),
      Text(t('host_chat'), style: const TextStyle(fontWeight: FontWeight.w700)),
      const SizedBox(height: 6),
      if (lines.isEmpty) Text(t('host_chat_empty'), style: const TextStyle(color: kMutedColor)),
      for (var i = 0; i < lines.length; i++)
        Padding(
          key: ValueKey('host-chat-line-$i'),
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Text(
            '${lines[i].mine ? t('host_chat_me') : (lines[i].who.isEmpty ? t('host_chat_them') : lines[i].who)}: ${lines[i].text}',
            style: TextStyle(color: lines[i].mine ? kBrandLight : null),
          ),
        ),
      Row(
        children: [
          Expanded(
            child: TextField(
              key: const ValueKey('host-chat-input'),
              controller: _chatText,
              maxLength: 2000,
              minLines: 1,
              maxLines: 4,
              textInputAction: TextInputAction.send,
              decoration: InputDecoration(hintText: t('host_chat_hint'), counterText: ''),
              onSubmitted: (_) => _sendChat(),
            ),
          ),
          IconButton(key: const ValueKey('host-chat-send'), tooltip: t('host_chat_send'), icon: const Icon(Icons.send), onPressed: _sendChat),
        ],
      ),
      const Divider(height: 28),
      Text(t('host_files'), style: const TextStyle(fontWeight: FontWeight.w700)),
      const SizedBox(height: 6),
      if (why != null) ...[
        Text(t(why), key: const ValueKey('host-files-blocked'), style: const TextStyle(color: Color(0xFFFFD58A))),
        if (why == 'file_off') Text(t('files_blocked_fix'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
      ] else
        FilledButton.icon(
          key: const ValueKey('host-files-send'),
          onPressed: c.hostFiles.sendPicked,
          icon: const Icon(Icons.upload_file),
          label: Text(t('host_files_send')),
        ),
      if (why == null) Padding(padding: const EdgeInsets.only(top: 4), child: Text(t('host_files_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor))),
      for (final x in c.hostFiles.items.reversed) TransferTile(item: x, files: c.hostFiles),
    ];
  }
}

class _Line extends StatelessWidget {
  const _Line({required this.label, required this.value, required this.k, this.trailing});
  final String label;
  final String value;
  final String k;
  final Widget? trailing;
  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(label, style: const TextStyle(fontSize: 12, color: kMutedColor)),
                // numbers and Latin names read left to right even in the right-to-left screen
                Directionality(
                  textDirection: TextDirection.ltr,
                  child: SelectableText(value, key: ValueKey(k), style: const TextStyle(fontSize: 20, fontWeight: FontWeight.w600, letterSpacing: 1.5)),
                ),
              ],
            ),
          ),
          ?trailing,
        ],
      ),
    );
  }
}

/// The question on top of everything (any screen): somebody typed the right password; the person decides, every time.
class HostAskLayer extends StatelessWidget {
  const HostAskLayer({super.key, required this.host, required this.child, this.files});
  final HostController? host;

  /// the files of the phone as a host: an offer from the viewer is seen on any screen
  final FileTransfers? files;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final h = host;
    if (h == null) return child;
    return ListenableBuilder(
      listenable: h,
      builder: (context, _) {
        final q = h.ask;
        return Stack(
          children: [
            child,
            if (files != null) OfferBanner(files: files!),
            if (q != null)
              Positioned.fill(
                child: Material(
                  key: const ValueKey('host-ask'),
                  color: const Color(0xCC000000),
                  child: Center(
                    child: Padding(
                      padding: const EdgeInsets.all(24),
                      child: Container(
                        constraints: const BoxConstraints(maxWidth: 420),
                        padding: const EdgeInsets.all(20),
                        decoration: BoxDecoration(color: kBarColor, borderRadius: BorderRadius.circular(14)),
                        child: SingleChildScrollView(
                          child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            Text(t('host_ask_title'), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700)),
                            const SizedBox(height: 8),
                            Text(t('host_ask_who', {'id': fmtId(q.viewer)}), key: const ValueKey('host-ask-who'), style: const TextStyle(fontWeight: FontWeight.w600)),
                            const SizedBox(height: 4),
                            Text(t('host_ask_body')),
                            const SizedBox(height: 16),
                            FilledButton(key: const ValueKey('host-ask-view'), onPressed: () => h.answer(HostGrant.view), child: Text(t('host_ask_view'))),
                            if (q.canControl) ...[
                              const SizedBox(height: 8),
                              FilledButton(key: const ValueKey('host-ask-control'), onPressed: () => h.answer(HostGrant.control), child: Text(t('host_ask_control'))),
                              Padding(padding: const EdgeInsets.only(top: 4), child: Text(t('host_ask_warn'), style: const TextStyle(fontSize: 12, color: kMutedColor))),
                            ],
                            CheckboxListTile(
                              key: const ValueKey('host-ask-trust'),
                              contentPadding: EdgeInsets.zero,
                              controlAffinity: ListTileControlAffinity.leading,
                              title: Text(t('host_ask_trust')),
                              subtitle: Text(t('host_ask_trust_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
                              value: h.askTrust,
                              onChanged: (v) => h.setAskTrust(v ?? false),
                            ),
                            const SizedBox(height: 8),
                            OutlinedButton(key: const ValueKey('host-ask-deny'), onPressed: () => h.answer(HostGrant.deny), child: Text(t('host_ask_deny'))),
                          ],
                          ),
                        ),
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
}

/// A voice call is ringing (the other side asked): the microphone opens only after the person says yes, here, every time.
class VoiceAskLayer extends StatelessWidget {
  const VoiceAskLayer({super.key, required this.controller, required this.child});
  final ViewerController controller;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final a = controller.audio;
    if (a == null) return child;
    return ListenableBuilder(
      listenable: a,
      builder: (context, _) {
        final peer = a.ringing;
        return Stack(
          children: [
            child,
            if (peer != null)
              Positioned.fill(
                child: Material(
                  key: const ValueKey('voice-ask'),
                  color: const Color(0xCC000000),
                  child: Center(
                    child: Padding(
                      padding: const EdgeInsets.all(24),
                      child: Container(
                        constraints: const BoxConstraints(maxWidth: 420),
                        padding: const EdgeInsets.all(20),
                        decoration: BoxDecoration(color: kBarColor, borderRadius: BorderRadius.circular(14)),
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            Text(t('voice_ask_title'), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700)),
                            const SizedBox(height: 8),
                            Text(t('voice_ask_who', {'who': _who(peer)}), key: const ValueKey('voice-ask-who'), style: const TextStyle(fontWeight: FontWeight.w600)),
                            const SizedBox(height: 4),
                            Text(t('voice_ask_body')),
                            const SizedBox(height: 16),
                            FilledButton(key: const ValueKey('voice-ask-yes'), onPressed: () => a.answer(true), child: Text(t('voice_ask_yes'))),
                            const SizedBox(height: 8),
                            OutlinedButton(key: const ValueKey('voice-ask-no'), onPressed: () => a.answer(false), child: Text(t('voice_ask_no'))),
                          ],
                        ),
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

  String _who(int peer) {
    final s = controller.sess;
    if (s != null && s.id == peer && s.info.name.isNotEmpty) return s.info.name;
    for (final h in controller.host?.core.sessions ?? const <HostSession>[]) {
      if (h.id == peer && h.name.isNotEmpty) return h.name;
    }
    return fmtId(peer);
  }
}
