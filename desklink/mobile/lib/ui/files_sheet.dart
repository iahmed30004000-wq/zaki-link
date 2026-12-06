// "Files" of the quick menu: send a file, and every transfer of this session with its progress. Incoming offers also appear as
// a banner over the screen (OfferBanner) so they are seen even with the menu closed; nothing is saved before "accept".
import 'package:material_ui/material_ui.dart';

import '../core/file_transfer.dart';
import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';

String fmtBytes(int n) {
  if (n < 1024) return '$n B';
  if (n < 1024 * 1024) return '${(n / 1024).toStringAsFixed(0)} KB';
  if (n < 1024 * 1024 * 1024) return '${(n / 1048576).toStringAsFixed(1)} MB';
  return '${(n / 1073741824).toStringAsFixed(2)} GB';
}

Future<void> showFilesSheet(BuildContext context, ViewerController c) =>
    showModalBottomSheet<void>(
      context: context,
      backgroundColor: kBarColor,
      isScrollControlled: true,
      showDragHandle: true,
      constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.8),
      builder: (_) => FilesSheet(controller: c),
    );

class FilesSheet extends StatelessWidget {
  const FilesSheet({super.key, required this.controller});
  final ViewerController controller;

  @override
  Widget build(BuildContext context) {
    final f = controller.files;
    return ListenableBuilder(
      listenable: Listenable.merge([controller, f]),
      builder: (context, _) => SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(t('files_title'), style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w700)),
              const SizedBox(height: 10),
              FilledButton.icon(
                key: const ValueKey('files-send'),
                onPressed: controller.filesAvailable ? f.sendPicked : null,
                icon: const Icon(Icons.upload_file),
                label: Text(t('files_send')),
              ),
              Padding(
                padding: const EdgeInsets.only(top: 6, bottom: 8),
                child: Text(t('files_send_hint'), style: const TextStyle(fontSize: 12, color: kMutedColor)),
              ),
              Flexible(
                child: f.items.isEmpty
                    ? Padding(
                        padding: const EdgeInsets.symmetric(vertical: 20),
                        child: Center(child: Text(t('files_empty'), style: const TextStyle(color: kMutedColor))),
                      )
                    : ListView(
                        shrinkWrap: true,
                        children: [for (final x in f.items.reversed) TransferTile(item: x, files: f)],
                      ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

String _stateText(FileTransfer x) => t(switch (x.state) {
  TransferState.offered => 'ft_offered',
  TransferState.waiting => 'ft_waiting',
  TransferState.active => 'ft_active',
  TransferState.done => 'ft_done',
  TransferState.saved => 'ft_saved',
  TransferState.failed => 'ft_failed',
  TransferState.canceled => 'ft_canceled',
  TransferState.declined => 'ft_declined',
});

class TransferTile extends StatelessWidget {
  const TransferTile({super.key, required this.item, required this.files});
  final FileTransfer item;
  final FileTransfers files;

  @override
  Widget build(BuildContext context) {
    final x = item;
    return Card(
      key: ValueKey('ft-${x.tid}'),
      color: kPanelColor,
      margin: const EdgeInsets.symmetric(vertical: 4),
      child: Padding(
        padding: const EdgeInsets.all(10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(x.out ? Icons.north_east : Icons.south_west, size: 16, color: kMutedColor),
                const SizedBox(width: 6),
                Expanded(child: Text(x.name, maxLines: 2, overflow: TextOverflow.ellipsis)),
                Text(fmtBytes(x.size), style: const TextStyle(fontSize: 12, color: kMutedColor), textDirection: TextDirection.ltr),
              ],
            ),
            if (x.risky && x.state == TransferState.offered)
              Padding(
                padding: const EdgeInsets.only(top: 6),
                child: Text(t('files_risky'), style: const TextStyle(fontSize: 12, color: Color(0xFFFFB454))),
              ),
            if (x.state == TransferState.active) ...[
              const SizedBox(height: 6),
              LinearProgressIndicator(value: x.fraction),
            ],
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      x.state == TransferState.saved ? '${_stateText(x)}: ${x.savedName ?? x.name}' : _stateText(x),
                      style: const TextStyle(fontSize: 12, color: kMutedColor),
                    ),
                  ),
                  if (x.state == TransferState.offered) ...[
                    TextButton(key: ValueKey('ft-decline-${x.tid}'), onPressed: () => files.decline(x.tid), child: Text(t('files_decline'))),
                    FilledButton(key: ValueKey('ft-accept-${x.tid}'), onPressed: () => files.accept(x.tid), child: Text(t('files_accept'))),
                  ] else if (x.open)
                    TextButton(key: ValueKey('ft-cancel-${x.tid}'), onPressed: () => files.cancel(x.tid), child: Text(t('files_cancel'))),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The first unanswered incoming offer, over the screen (the menu may be closed).
class OfferBanner extends StatelessWidget {
  const OfferBanner({super.key, required this.files});
  final FileTransfers files;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: files,
    builder: (context, _) {
      final offers = files.offers;
      if (offers.isEmpty) return const SizedBox.shrink();
      final x = offers.first;
      return Positioned(
        bottom: 12,
        left: 12,
        right: 12,
        child: Material(
          key: const ValueKey('offer-banner'),
          color: kBarColor,
          elevation: 6,
          borderRadius: BorderRadius.circular(12),
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(t('file_offer_in', {'name': x.name}), maxLines: 2, overflow: TextOverflow.ellipsis),
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Row(
                    children: [
                      Text(fmtBytes(x.size), style: const TextStyle(fontSize: 12, color: kMutedColor), textDirection: TextDirection.ltr),
                      if (offers.length > 1)
                        Text(
                          '  ·  ${t('ft_banner_more', {'n': '${offers.length - 1}'})}',
                          style: const TextStyle(fontSize: 12, color: kMutedColor),
                        ),
                    ],
                  ),
                ),
                if (x.risky)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(t('files_risky'), style: const TextStyle(fontSize: 12, color: Color(0xFFFFB454))),
                  ),
                Row(
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    TextButton(key: const ValueKey('banner-decline'), onPressed: () => files.decline(x.tid), child: Text(t('files_decline'))),
                    FilledButton(key: const ValueKey('banner-accept'), onPressed: () => files.accept(x.tid), child: Text(t('files_accept'))),
                  ],
                ),
              ],
            ),
          ),
        ),
      );
    },
  );
}
