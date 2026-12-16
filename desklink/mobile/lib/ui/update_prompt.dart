// A newer version: a window asks «download and install?» by itself, with two buttons (no setting to look for). «Not now» = until the app is
// opened next time. It never comes up in the middle of a session (the person is working there) nor over the question of another person
// looking at this phone. After the download Android's own installer asks for the last tap; the new version is announced when it is in.
import 'package:material_ui/material_ui.dart';

import '../core/app_update.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';
import 'update_banner.dart';

class UpdatePromptLayer extends StatelessWidget {
  const UpdatePromptLayer({super.key, required this.controller, required this.child});
  final ViewerController controller;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final u = controller.updates;
    if (u == null) return child;
    return ListenableBuilder(
      listenable: Listenable.merge([controller, u, ?controller.host, ?controller.audio]),
      builder: (context, _) {
        final i = u.info;
        final busyWithPeople = controller.sess != null || (controller.host?.core.hasSession ?? false) || controller.host?.ask != null || controller.audio?.ringing != null;
        final offered = i != null &&
            !u.postponed &&
            !busyWithPeople &&
            u.lastInstall != 'started' &&
            (u.state == UpdateState.available || u.state == UpdateState.downloading || u.state == UpdateState.ready || (u.state == UpdateState.error && u.path == null));
        final working = u.state == UpdateState.downloading;
        return Stack(
          children: [
            child,
            if (offered)
              Positioned.fill(
                child: PopScope(
                  canPop: false, // Android's back button means «not now», it does not reach the screen behind
                  onPopInvokedWithResult: (didPop, _) {
                    if (!didPop && !working) u.postpone();
                  },
                  child: Material(
                  key: const ValueKey('upd-prompt'),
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
                              Text(t('upd_dlg_title'), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700)),
                              const SizedBox(height: 8),
                              Text(t('upd_dlg_body', {'v': i.version}), key: const ValueKey('upd-prompt-body')),
                              if (i.notes.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 6), child: Text(i.notes, style: const TextStyle(fontSize: 13, color: kMutedColor))),
                              if (working) Padding(padding: const EdgeInsets.only(top: 10), child: LinearProgressIndicator(value: u.progress)),
                              if (u.state != UpdateState.available)
                                Padding(
                                  padding: const EdgeInsets.only(top: 8),
                                  child: Text(
                                    u.state == UpdateState.ready
                                        ? (u.lastInstall == 'needs_permission' ? t('upd_allow') : (u.lastInstall == 'failed' ? t('upd_install_failed') : t('upd_ready')))
                                        : updateStatusText(u),
                                    key: const ValueKey('upd-prompt-status'),
                                    style: const TextStyle(fontSize: 13),
                                  ),
                                ),
                              const SizedBox(height: 16),
                              FilledButton(key: const ValueKey('upd-dlg-install'), onPressed: working ? null : u.updateNow, child: Text(t('upd_dlg_install'))),
                              const SizedBox(height: 8),
                              OutlinedButton(key: const ValueKey('upd-dlg-later'), onPressed: working ? null : u.postpone, child: Text(t('upd_dlg_later'))),
                            ],
                          ),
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
