// «First run guide» for sharing this phone when the app came from an APK (not from a store): what Android's two protections say and
// how the person gets past each of them HONESTLY, in order — by pressing Android's own buttons himself. Nothing here skips or tricks a
// protection: every step is a screen of Android that the person reads and answers.
// The pictures are drawings of the screens (the real ones differ a little between phones), built from plain widgets: no image files.
import 'package:material_ui/material_ui.dart';

import '../core/host/host_controller.dart';
import '../l10n/ar.dart';
import 'theme.dart';

class HostGuidePage extends StatelessWidget {
  const HostGuidePage({super.key, required this.host});
  final HostController host;

  @override
  Widget build(BuildContext context) {
    final d = host.device;
    return Scaffold(
      appBar: AppBar(backgroundColor: kBarColor, title: Text(t('guide_title'))),
      body: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 560),
          child: ListView(
            key: const ValueKey('host-guide'),
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 32),
            children: [
              Text(t('guide_intro')),
              const SizedBox(height: 12),
              _Step(
                n: 1,
                title: t('guide_s1_title'),
                body: t('guide_s1_body'),
                mock: _Mock(title: t('guide_sys_blocked'), lines: 2, buttons: [t('guide_sys_more'), t('guide_sys_ok')], mark: 0),
                mock2: _Mock(title: t('guide_sys_blocked'), lines: 2, buttons: [t('guide_sys_install_anyway'), t('guide_sys_ok')], mark: 0),
              ),
              _Step(
                n: 2,
                title: t('guide_s2_title'),
                body: t('guide_s2_body'),
                mock: _Mock(title: t('guide_sys_denied'), lines: 2, buttons: [t('guide_sys_ok')], mark: -1),
                action: (label: t('host_control_open'), key: 'guide-open-accessibility-1', run: d.openAccessibilitySettings),
              ),
              _Step(
                n: 3,
                title: t('guide_s3_title'),
                body: t('guide_s3_body'),
                mock: _Mock(title: t('guide_sys_menu'), lines: 0, buttons: [t('guide_sys_restricted')], mark: 0),
                action: (label: t('guide_open_appinfo'), key: 'guide-open-appinfo', run: d.openAppInfo),
              ),
              _Step(
                n: 4,
                title: t('guide_s4_title'),
                body: t('guide_s4_body'),
                mock: _Mock(title: t('guide_sys_service'), lines: 1, buttons: [t('guide_sys_use'), t('guide_sys_allow')], mark: 1),
                action: (label: t('host_control_open'), key: 'guide-open-accessibility-2', run: d.openAccessibilitySettings),
              ),
              const SizedBox(height: 8),
              Text(t('guide_honest'), key: const ValueKey('guide-honest'), style: const TextStyle(fontSize: 13, color: kMutedColor)),
              const SizedBox(height: 6),
              Text(t('guide_drawing'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
            ],
          ),
        ),
      ),
    );
  }
}

typedef _Action = ({String label, String key, Future<void> Function() run});

class _Step extends StatelessWidget {
  const _Step({required this.n, required this.title, required this.body, required this.mock, this.mock2, this.action});
  final int n;
  final String title, body;
  final _Mock mock;
  final _Mock? mock2;
  final _Action? action;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 14),
      child: Container(
        padding: const EdgeInsets.all(14),
        decoration: BoxDecoration(color: kBarColor, borderRadius: BorderRadius.circular(14)),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(children: [
              CircleAvatar(radius: 13, child: Text('$n', style: const TextStyle(fontWeight: FontWeight.w700))),
              const SizedBox(width: 10),
              Expanded(child: Text(title, style: const TextStyle(fontSize: 16, fontWeight: FontWeight.w700))),
            ]),
            const SizedBox(height: 8),
            Text(body),
            const SizedBox(height: 10),
            mock,
            if (mock2 != null) ...[const SizedBox(height: 8), mock2!],
            if (action != null) ...[
              const SizedBox(height: 10),
              FilledButton(key: ValueKey(action!.key), onPressed: () => action!.run(), child: Text(action!.label)),
            ],
          ],
        ),
      ),
    );
  }
}

/// A drawing of an Android dialog: its title, a few grey lines for the text, and its buttons; [mark] is the button to press (the
/// outlined one), -1 = none.
class _Mock extends StatelessWidget {
  const _Mock({required this.title, required this.lines, required this.buttons, required this.mark});
  final String title;
  final int lines;
  final List<String> buttons;
  final int mark;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(color: const Color(0xFF2B2F36), borderRadius: BorderRadius.circular(18), border: Border.all(color: const Color(0xFF454B55))),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(title, style: const TextStyle(fontWeight: FontWeight.w700)),
          for (var i = 0; i < lines; i++)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: FractionallySizedBox(
                alignment: AlignmentDirectional.centerStart,
                widthFactor: i.isEven ? 1 : 0.6,
                child: Container(height: 7, decoration: BoxDecoration(color: const Color(0xFF454B55), borderRadius: BorderRadius.circular(4))),
              ),
            ),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 6,
            children: [
              for (var i = 0; i < buttons.length; i++)
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
                  decoration: BoxDecoration(
                    borderRadius: BorderRadius.circular(20),
                    border: Border.all(color: i == mark ? const Color(0xFFE5B83C) : const Color(0xFF454B55), width: i == mark ? 2 : 1),
                  ),
                  child: Text(buttons[i], style: TextStyle(fontWeight: i == mark ? FontWeight.w700 : FontWeight.w400)),
                ),
            ],
          ),
        ],
      ),
    );
  }
}
