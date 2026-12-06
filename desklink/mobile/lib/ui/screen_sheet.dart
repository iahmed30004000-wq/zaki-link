// "Screen" sheet of the quick menu: which monitor of the other PC, fit-to-screen or original size, picture quality
// (including the automatic drop on a slow line) and the phone's orientation.
import 'package:material_ui/material_ui.dart';

import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';

Future<void> showScreenSheet(BuildContext context, ViewerController c) =>
    showModalBottomSheet<void>(
      context: context,
      backgroundColor: kBarColor,
      isScrollControlled: true,
      showDragHandle: true,
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(context).height * 0.85,
      ),
      builder: (_) => ScreenSheet(controller: c),
    );

class ScreenSheet extends StatelessWidget {
  const ScreenSheet({super.key, required this.controller});
  final ViewerController controller;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    return ListenableBuilder(
      listenable: Listenable.merge([c, c.settings]),
      builder: (context, _) {
        final s = c.sess;
        final screens = s?.info.screens ?? const [];
        final st = c.settings;
        return SafeArea(
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  t('scr_title'),
                  style: const TextStyle(
                    fontSize: 17,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                if (screens.isNotEmpty) ...[
                  _Label(t('scr_monitors')),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      for (var i = 0; i < screens.length; i++)
                        ChoiceChip(
                          key: ValueKey('scr-${screens[i].index}'),
                          selected: c.monitor == screens[i].index,
                          onSelected: (_) => c.switchMonitor(screens[i].index),
                          label: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Text(
                                '${t('scr_monitor', {'n': '${i + 1}'})}${screens[i].primary ? ' · ${t('scr_primary')}' : ''}',
                              ),
                              const SizedBox(width: 8),
                              Text(
                                '${screens[i].width}×${screens[i].height}',
                                textDirection: TextDirection.ltr,
                              ),
                            ],
                          ),
                        ),
                    ],
                  ),
                ],
                _Label(t('scr_size')),
                SegmentedButton<bool>(
                  key: const ValueKey('scr-size'),
                  segments: [
                    ButtonSegment(
                      value: false,
                      label: Text(t('scr_fit')),
                      icon: const Icon(Icons.fit_screen),
                    ),
                    ButtonSegment(
                      value: true,
                      label: Text(t('scr_original')),
                      icon: const Icon(Icons.zoom_in_map),
                    ),
                  ],
                  selected: {c.zoomedIn},
                  onSelectionChanged: (v) {
                    if (v.first != c.zoomedIn) c.toggleOriginalSize();
                  },
                ),
                _Label(t('scr_quality')),
                SegmentedButton<String>(
                  key: const ValueKey('scr-quality'),
                  segments: [
                    ButtonSegment(value: 'speed', label: Text(t('q_speed'))),
                    ButtonSegment(
                      value: 'balanced',
                      label: Text(t('q_balanced')),
                    ),
                    ButtonSegment(value: 'custom', label: Text(t('q_custom'))),
                  ],
                  selected: {st.quality},
                  onSelectionChanged: (v) => c.setQuality(v.first),
                ),
                SwitchListTile(
                  key: const ValueKey('scr-auto'),
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  title: Text(t('s_auto_quality')),
                  subtitle: Text(
                    t('s_auto_quality_hint'),
                    style: const TextStyle(fontSize: 11.5),
                  ),
                  value: st.autoQuality,
                  onChanged: (v) => st.update((x) => x.autoQuality = v),
                ),
                if (s?.aqOn == true)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 4),
                    child: Text(
                      t('scr_aq_active'),
                      key: const ValueKey('scr-aq-active'),
                      style: const TextStyle(
                        color: Color(0xFFFFD58A),
                        fontSize: 12.5,
                      ),
                    ),
                  ),
                _Label(t('scr_rotate')),
                SegmentedButton<String>(
                  key: const ValueKey('scr-rotate'),
                  segments: [
                    ButtonSegment(
                      value: 'auto',
                      label: Text(t('rot_auto')),
                      icon: const Icon(Icons.screen_rotation),
                    ),
                    ButtonSegment(
                      value: 'landscape',
                      label: Text(t('rot_landscape')),
                      icon: const Icon(Icons.stay_current_landscape),
                    ),
                    ButtonSegment(
                      value: 'portrait',
                      label: Text(t('rot_portrait')),
                      icon: const Icon(Icons.stay_current_portrait),
                    ),
                  ],
                  selected: {st.orientation},
                  onSelectionChanged: (v) =>
                      st.update((x) => x.orientation = v.first),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

class _Label extends StatelessWidget {
  const _Label(this.text);
  final String text;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 14, bottom: 6),
    child: Text(
      text,
      style: const TextStyle(
        color: kBrandLight,
        fontWeight: FontWeight.w600,
        fontSize: 13,
      ),
    ),
  );
}
