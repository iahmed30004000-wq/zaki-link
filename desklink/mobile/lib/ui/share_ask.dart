// «Share -> Zaki Link»: files another app handed to this one. Any app can do that, so nothing is offered to the connected device until the
// owner of THIS phone says yes, with the names and sizes in front of him. The other device must still accept each file.
import 'package:material_ui/material_ui.dart';

import '../core/file_transfer.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'files_sheet.dart';
import 'theme.dart';

class ShareAskLayer extends StatelessWidget {
  const ShareAskLayer({super.key, required this.controller, required this.child});
  final ViewerController controller;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final list = controller.shareAsk;
        return Stack(
          children: [
            child,
            if (list != null && list.isNotEmpty)
              Positioned.fill(
                child: Material(
                  key: const ValueKey('share-ask'),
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
                              Text(t('share_ask_title'), style: const TextStyle(fontSize: 18, fontWeight: FontWeight.w700)),
                              const SizedBox(height: 8),
                              Text(t('share_ask_body')),
                              const SizedBox(height: 10),
                              for (var i = 0; i < list.length && i < 6; i++)
                                Padding(
                                  key: ValueKey('share-ask-file-$i'),
                                  padding: const EdgeInsets.symmetric(vertical: 2),
                                  child: Row(
                                    children: [
                                      Expanded(child: Text(sanitizeFileName(list[i].name), maxLines: 1, overflow: TextOverflow.ellipsis)),
                                      Text(fmtBytes(list[i].size), style: const TextStyle(fontSize: 12, color: kMutedColor), textDirection: TextDirection.ltr),
                                    ],
                                  ),
                                ),
                              if (list.length > 6) Text(t('share_ask_more', {'n': '${list.length - 6}'}), style: const TextStyle(color: kMutedColor)),
                              const SizedBox(height: 16),
                              FilledButton(key: const ValueKey('share-ask-send'), onPressed: controller.confirmShare, child: Text(t('share_ask_send'))),
                              const SizedBox(height: 8),
                              OutlinedButton(key: const ValueKey('share-ask-cancel'), onPressed: controller.cancelShare, child: Text(t('share_ask_cancel'))),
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
