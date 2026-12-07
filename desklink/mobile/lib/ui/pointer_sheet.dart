// "Pointer size" sheet of the quick menu: one slider, saved in Settings at once (the pointer on the screen behind the sheet
// changes while the finger moves), and a small preview.
import 'package:material_ui/material_ui.dart';

import '../config/defaults.dart';
import '../core/settings.dart';
import '../l10n/ar.dart';
import 'theme.dart';

Future<void> showPointerSheet(BuildContext context, AppSettings settings) =>
    showModalBottomSheet<void>(
      context: context,
      backgroundColor: kBarColor,
      showDragHandle: true,
      // no dim layer: the person watches the real pointer change behind the sheet
      barrierColor: Colors.transparent,
      builder: (_) => PointerSheet(settings: settings),
    );

class PointerSheet extends StatelessWidget {
  const PointerSheet({super.key, required this.settings});
  final AppSettings settings;

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: settings,
      builder: (context, _) {
        final s = settings.pointerSize;
        return SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        t('pointer_title'),
                        style: const TextStyle(
                          fontSize: 17,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                    ),
                    Text(
                      '${(s * 100).round()}%',
                      key: const ValueKey('pointer-size-text'),
                      style: const TextStyle(color: kMutedColor),
                    ),
                  ],
                ),
                Slider(
                  key: const ValueKey('pointer-size'),
                  value: s.clamp(kMinPointerSize, kMaxPointerSize),
                  min: kMinPointerSize,
                  max: kMaxPointerSize,
                  divisions: ((kMaxPointerSize - kMinPointerSize) / kPointerSizeStep).round(),
                  onChanged: (v) => settings.update(
                    (x) => x.pointerSize = (v / kPointerSizeStep).round() * kPointerSizeStep,
                  ),
                ),
                Text(
                  t('pointer_hint'),
                  style: const TextStyle(fontSize: 12, color: kMutedColor),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}
