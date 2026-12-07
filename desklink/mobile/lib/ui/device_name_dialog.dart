// The small dialog that gives a device the person's OWN name (kept on the phone, never replaced by the name the PC
// reports). Used by the pencil on the device list and by «save the device» in the session menu.
import 'package:material_ui/material_ui.dart';

import '../config/defaults.dart';
import '../core/device_book.dart';
import '../l10n/ar.dart';

/// Asks for the name of [id] and stores it; with [markFavourite] the device is also kept (saved). Returns true when stored.
Future<bool> showDeviceNameDialog(
  BuildContext context,
  DeviceBook book,
  String id, {
  bool markFavourite = false,
}) async {
  final e = book.find(id);
  if (e == null) return false;
  final field = TextEditingController(text: e.title);
  final ok = await showDialog<bool>(
    context: context,
    builder: (ctx) => AlertDialog(
      title: Text(t(markFavourite ? 'm_save_device' : 'dev_rename')),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          TextField(
            key: const ValueKey('dev-name-field'),
            controller: field,
            autofocus: true,
            maxLength: kDeviceNameMax,
            decoration: InputDecoration(hintText: t('dev_name_hint')),
          ),
          Text(t('dev_name_help'), style: const TextStyle(fontSize: 12)),
        ],
      ),
      actions: [
        TextButton(
          key: const ValueKey('dev-name-cancel'),
          onPressed: () => Navigator.pop(ctx, false),
          child: Text(t('no')),
        ),
        FilledButton(
          key: const ValueKey('dev-name-save'),
          onPressed: () => Navigator.pop(ctx, true),
          child: Text(t('dev_name_save')),
        ),
      ],
    ),
  );
  final text = field.text;
  field.dispose();
  if (ok != true) return false;
  // the field starts from what the list shows; leaving that untouched must not turn the PC's own name into "my" name
  final name = text.trim() == e.name && e.alias.isEmpty ? '' : text;
  if (markFavourite) {
    book.save(id, alias: name);
  } else {
    book.setAlias(id, name);
  }
  return true;
}
