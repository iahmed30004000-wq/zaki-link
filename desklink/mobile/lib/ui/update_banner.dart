// The app's own update offer on the first screen, and the status line under «check now» in Settings.
import 'package:material_ui/material_ui.dart';

import '../core/app_update.dart';
import '../l10n/ar.dart';
import 'theme.dart';

/// One line saying where the update check stands (Settings).
String updateStatusText(UpdateService u) => switch (u.state) {
  UpdateState.idle => '',
  UpdateState.checking => t('upd_checking'),
  UpdateState.none => t('upd_latest'),
  UpdateState.available || UpdateState.ready => t('upd_available', {'v': u.info?.version ?? ''}),
  UpdateState.downloading => t('upd_downloading', {'p': (u.progress * 100).round()}),
  UpdateState.error => t(u.error ?? 'upd_err_net'),
};

class UpdateBanner extends StatelessWidget {
  const UpdateBanner({super.key, required this.updates});
  final UpdateService updates;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: updates,
      builder: (context, _) {
        final u = updates;
        final show = u.info != null && (u.state == UpdateState.available || u.state == UpdateState.downloading || u.state == UpdateState.ready || (u.state == UpdateState.error && u.path == null && u.info != null));
        if (!show) return const SizedBox.shrink();
        final working = u.state == UpdateState.downloading;
        return Padding(
          padding: const EdgeInsets.only(bottom: 14),
          child: Container(
            key: const ValueKey('upd-banner'),
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(color: kPanelColor, borderRadius: BorderRadius.circular(12), border: Border.all(color: const Color(0xFF1F9D55))),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(t('upd_available', {'v': u.info!.version}), style: const TextStyle(fontWeight: FontWeight.w700)),
                if (u.info!.notes.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 4), child: Text(u.info!.notes, style: const TextStyle(fontSize: 13, color: kMutedColor))),
                if (working) Padding(padding: const EdgeInsets.only(top: 8), child: LinearProgressIndicator(value: u.progress)),
                if (u.state != UpdateState.available) Padding(padding: const EdgeInsets.only(top: 6), child: Text(u.state == UpdateState.ready ? t('upd_ready') : updateStatusText(u), key: const ValueKey('upd-status'), style: const TextStyle(fontSize: 13))),
                const SizedBox(height: 8),
                Row(
                  children: [
                    FilledButton(key: const ValueKey('upd-install'), onPressed: working ? null : () => _go(context), child: Text(t('upd_install'))),
                    const SizedBox(width: 10),
                    TextButton(key: const ValueKey('upd-later'), onPressed: working ? null : u.dismiss, child: Text(t('upd_later'))),
                  ],
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  Future<void> _go(BuildContext context) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    await updates.updateNow();
    if (updates.state == UpdateState.ready && updates.lastInstall == 'needs_permission') {
      messenger?.showSnackBar(SnackBar(content: Text(t('upd_allow')), duration: const Duration(seconds: 10)));
    }
  }
}
