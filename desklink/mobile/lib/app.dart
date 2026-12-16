// The app shell: Arabic / right-to-left, the lifecycle (background = low frame rate, nothing left pressed), the snack bar
// notices, keeping the screen on during a session, and the choice between the connect page and the session page.
import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'core/platform_io.dart';
import 'core/viewer.dart';
import 'l10n/ar.dart';
import 'ui/connect_page.dart';
import 'ui/host_page.dart';
import 'ui/notice_layer.dart';
import 'ui/session_page.dart';
import 'ui/share_ask.dart';
import 'ui/update_prompt.dart';
import 'ui/theme.dart';

class ZakiApp extends StatefulWidget {
  const ZakiApp({
    super.key,
    required this.controller,
    this.fontFamily,
    this.keepAwake = _wakelock,
    this.applyOrientation = applySystemOrientation,
  });
  final ViewerController controller;
  final String? fontFamily; // tests load a font that has Arabic letters
  final Future<void> Function(bool on) keepAwake;
  final OrientationApplier
  applyOrientation; // 'auto' | 'landscape' | 'portrait'

  static Future<void> _wakelock(bool on) =>
      on ? WakelockPlus.enable() : WakelockPlus.disable();

  @override
  State<ZakiApp> createState() => _ZakiAppState();
}

class _ZakiAppState extends State<ZakiApp> with WidgetsBindingObserver {
  bool _awake = false;
  String _orientation = 'auto';

  ViewerController get c => widget.controller;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    c.addListener(_onController);
    c.settings.addListener(_onController);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    c.removeListener(_onController);
    c.settings.removeListener(_onController);
    super.dispose();
  }

  void _onController() {
    final want = c.sess != null && c.settings.keepAwake;
    if (want != _awake) {
      _awake = want;
      unawaited(widget.keepAwake(want).catchError((_) {}));
    }
    // the orientation setting only counts while a session is open; the first screen turns freely
    final orient = c.sess != null ? c.settings.orientation : 'auto';
    if (orient != _orientation) {
      _orientation = orient;
      unawaited(widget.applyOrientation(orient).catchError((_) {}));
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // `inactive` is only a dialog / the app switcher opening: the picture is still wanted. `hidden`/`paused` = gone.
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden) {
      c.setBackground(true);
    } else if (state == AppLifecycleState.resumed) {
      c.setBackground(false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: t('app_name'),
      debugShowCheckedModeBanner: false,
      locale: const Locale('ar'),
      supportedLocales: const [Locale('ar')],
      localizationsDelegates: GlobalMaterialLocalizations.delegates,
      theme: buildTheme(fontFamily: widget.fontFamily),
      builder: (context, child) => Directionality(
        textDirection: TextDirection.rtl,
        child: HostAskLayer(
          host: c.host,
          files: c.hostFiles,
          child: ShareAskLayer(
            controller: c,
            child: UpdatePromptLayer(
              controller: c,
              child: VoiceAskLayer(controller: c, child: NoticeLayer(controller: c, child: child ?? const SizedBox())),
            ),
          ),
        ),
      ),
      home: ListenableBuilder(
        listenable: c,
        builder: (context, _) => c.sess == null
            ? ConnectPage(controller: c)
            : SessionPage(controller: c),
      ),
    );
  }
}

/// Allow every orientation; the status / navigation bars stay (the top bar of a session sits under the status bar).
Future<void> configureSystemUi() async {
  await SystemChrome.setPreferredOrientations(DeviceOrientation.values);
}
