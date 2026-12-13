// The system notification (Android) for tests: nothing leaves memory, and the person's answer to the system question is a switch.
import 'package:zaki_link_mobile/core/notify.dart';

class FakeNotify implements NotifyIO {
  bool allowed = true; // what the person answers when Android asks
  int asked = 0;
  int cancels = 0;
  final shown = <({String who, String text, int count})>[];

  @override
  Future<bool> ensurePermission() async {
    asked++;
    return allowed;
  }

  @override
  Future<void> show({required String who, required String text, required int count}) async {
    shown.add((who: who, text: text, count: count));
  }

  @override
  Future<void> cancel() async {
    cancels++;
  }
}
