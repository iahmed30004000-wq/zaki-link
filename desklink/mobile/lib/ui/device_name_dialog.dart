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
  // the dialog owns its controller: disposing it here, right after the route is popped, would still be used by the closing animation
  final text = await showDialog<String>(
    context: context,
    builder: (ctx) => _NameDialog(
      title: t(markFavourite ? 'm_save_device' : 'dev_rename'),
      initial: e.title,
    ),
  );
  if (text == null) return false;
  // the field starts from what the list shows; leaving that untouched must not turn the PC's own name into "my" name
  final name = text.trim() == e.name && e.alias.isEmpty ? '' : text;
  if (markFavourite) {
    book.save(id, alias: name);
  } else {
    book.setAlias(id, name);
  }
  return true;
}

class _NameDialog extends StatefulWidget {
  const _NameDialog({required this.title, required this.initial});
  final String title;
  final String initial;

  @override
  State<_NameDialog> createState() => _NameDialogState();
}

class _NameDialogState extends State<_NameDialog> {
  late final TextEditingController _field = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _field.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.title),
    content: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        TextField(
          key: const ValueKey('dev-name-field'),
          controller: _field,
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
        onPressed: () => Navigator.pop(context),
        child: Text(t('no')),
      ),
      FilledButton(
        key: const ValueKey('dev-name-save'),
        onPressed: () => Navigator.pop(context, _field.text),
        child: Text(t('dev_name_save')),
      ),
    ],
  );
}
