import 'package:flutter/widgets.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'app.dart';
import 'core/audio/audio_hub.dart';
import 'core/audio/audio_platform.dart';
import 'core/app_update.dart';
import 'core/host/host_controller.dart';
import 'core/host/host_platform.dart';
import 'core/identity_store.dart';
import 'core/settings.dart';
import 'core/viewer.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await configureSystemUi();
  final prefs = await SharedPreferences.getInstance();
  final settings = AppSettings(prefs);
  final identities = IdentityStore(SecureSecretStore());
  // the phone as a host: OFF at every start; nothing is asked of Android until the person switches it on
  final host = HostController(device: ChannelHostPlatform(), identities: identities);
  // sound: a voice call and the device sound; nothing opens without the other side's and the person's yes, the sharing switch is OFF at every start
  final audio = AudioHub(device: ChannelAudioDevice());
  final controller = ViewerController(settings: settings, identities: identities, prefs: prefs, updates: UpdateService(settings: settings), host: host, audio: audio);
  runApp(ZakiApp(controller: controller));
  try {
    await host.load();
  } catch (_) {
    // the secure store could not be read: viewing still works; sharing stays off until it can
  }
  try {
    await audio.init();
  } catch (_) {
    // no sound on this phone: both stay declined
  }
  await controller.start();
  await controller.updates?.check(fresh: true); // the automatic look for a newer version when the app is opened (only if the switch is on)
  controller.updates?.startAutoCheck(); // ... and every hour after
}
