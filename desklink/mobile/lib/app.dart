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
