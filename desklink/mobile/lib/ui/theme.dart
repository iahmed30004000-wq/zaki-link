import 'package:material_ui/material_ui.dart';

/// The brand colours of the logo (same as the phone page's CSS).
const Color kBrand = Color(0xFF0E4C66);
const Color kBrandLight = Color(0xFF17A5BF);
const Color kBarColor = Color(0xFF0A2A38);
const Color kStageColor = Color(0xFF000000);
const Color kPanelColor = Color(0xFF12303F);
const Color kLineColor = Color(0xFF25485A);
const Color kMutedColor = Color(0xFF9BB2BD);

ThemeData buildTheme({String? fontFamily}) {
  final scheme = ColorScheme.fromSeed(seedColor: kBrand, brightness: Brightness.dark).copyWith(
    primary: kBrandLight,
    onPrimary: const Color(0xFF04202B),
    surface: const Color(0xFF0B1D27),
    error: const Color(0xFFE5675A),
  );
  return ThemeData(
    useMaterial3: true,
    colorScheme: scheme,
    scaffoldBackgroundColor: scheme.surface,
    fontFamily: fontFamily,
    dividerColor: kLineColor,
  );
}
