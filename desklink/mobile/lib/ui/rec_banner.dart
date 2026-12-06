import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../l10n/ar.dart';

/// "This session is being recorded on the other device": always visible while the PC says it records, with the time recorded
/// so far. There is no close button on purpose: only the PC's "off" message (or the end of the session) removes it.
class RecBanner extends StatefulWidget {
  const RecBanner({super.key, required this.since, DateTime Function()? now})
    : now = now ?? DateTime.now;
  final DateTime since;
  final DateTime Function() now;

  @override
  State<RecBanner> createState() => _RecBannerState();
}

class _RecBannerState extends State<RecBanner> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  static String clock(Duration d) {
    final s = d.inSeconds < 0 ? 0 : d.inSeconds;
    String p(int n) => n.toString().padLeft(2, '0');
    return '${s ~/ 3600}:${p(s ~/ 60 % 60)}:${p(s % 60)}';
  }

  @override
  Widget build(BuildContext context) {
    return Container(
      key: const ValueKey('rec-banner'),
      width: double.infinity,
      color: const Color(0xFF4A0E0E),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          const Icon(Icons.fiber_manual_record, size: 14, color: Color(0xFFFF4D4D)),
          const SizedBox(width: 8),
          Flexible(
            child: Text(
              t('rec_banner', {'time': clock(widget.now().difference(widget.since))}),
              key: const ValueKey('rec-banner-text'),
              textAlign: TextAlign.center,
              style: const TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w700,
                color: Color(0xFFFFFFFF),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
