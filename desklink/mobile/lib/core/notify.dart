// A system notification (Android) for a chat message that arrives while the app is away. OFF by default; Android is asked for the
// permission only when the person switches it on in Settings (never at startup). The text is hidden on the lock screen.
import 'package:flutter/services.dart';

abstract class NotifyIO {
  /// Asks Android's "allow notifications" question when the system needs one (Android 13+). True = notifications may be shown.
  Future<bool> ensurePermission();

  /// One notification for the chat (a new message replaces the last; [count] = unread messages).
  Future<void> show({required String who, required String text, required int count});

  /// Takes it away (the app came back to the front, the chat was opened, the session ended).
  Future<void> cancel();
}

/// Through NotifyBridge.kt. Any failure (no plugin in a test, a phone that refuses) means "no notification", never a crash.
class ChannelNotifyIO implements NotifyIO {
  const ChannelNotifyIO();
  static const _channel = MethodChannel('io.zakiai.zakilink/notify');

  @override
  Future<bool> ensurePermission() async {
    try {
      return await _channel.invokeMethod<bool>('request') ?? false;
    } catch (_) {
      return false;
    }
  }

  @override
  Future<void> show({required String who, required String text, required int count}) async {
    try {
      await _channel.invokeMethod<void>('show', {'who': who, 'text': text, 'count': count});
    } catch (_) {}
  }

  @override
  Future<void> cancel() async {
    try {
      await _channel.invokeMethod<void>('cancel');
    } catch (_) {}
  }
}
