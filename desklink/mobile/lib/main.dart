import 'package:flutter/widgets.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'app.dart';
import 'core/app_update.dart';
import 'core/identity_store.dart';
import 'core/settings.dart';
import 'core/viewer.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await configureSystemUi();
  final prefs = await SharedPreferences.getInstance();
  final settings = AppSettings(prefs);
  final controller = ViewerController(settings: settings, identities: IdentityStore(SecureSecretStore()), prefs: prefs, updates: UpdateService(settings: settings));
  runApp(ZakiApp(controller: controller));
  await controller.start();
  await controller.updates?.check(); // the automatic look for a newer version (only if the switch is on, at most every 12 hours)
}
