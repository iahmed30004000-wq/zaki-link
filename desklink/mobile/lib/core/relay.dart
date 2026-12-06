// The WebSocket to the relay: connect, register, keep alive, reconnect with growing pauses. It knows nothing of
// sessions; ViewerController decides what the messages mean.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import '../config/defaults.dart';

enum WsState { wait, on, off }

typedef Connector = Future<WebSocket> Function(String url);

class RelayLink {
  RelayLink({
    required this.url,
    required this.register,
    required this.onText,
    required this.onBinary,
    required this.onState,
    required this.onClosed,
    this.inSession = _no,
    Connector? connector,
  }) : _connector = connector ?? WebSocket.connect;

  /// the relay address, read at every (re)connect so a changed setting applies to the next one
  final String Function() url;

  /// the first message after the socket opens: {t:'register', id, key}
  final Map<String, Object?> Function() register;
  final void Function(Map<String, dynamic>) onText;
  final void Function(Uint8List) onBinary;
  final void Function(WsState) onState;

  /// the socket closed (a half-done handshake dies with it; an accepted session is kept by the relay)
  final void Function() onClosed;

  /// are we in a session? (reconnect pauses are shorter then)
  final bool Function() inSession;
  static bool _no() => false;
  final Connector _connector;

  WebSocket? _ws;
  WsState state = WsState.wait;
  Timer? _reconnect, _ping;
  int _delayMs = kLink.reconnectFirstMs;
  DateTime _lastPong = DateTime.now();
  bool _closed = false;
  final _rnd = Random();

  bool get isOpen => _ws != null && _ws!.readyState == WebSocket.open;

  void _set(WsState s) {
    state = s;
    onState(s);
  }

  Future<void> connect() async {
    if (_closed) return;
    _reconnect?.cancel();
    final old = _ws;
    _ws = null;
    if (old != null) {
      try {
        await old.close();
      } catch (_) {}
    }
    _set(WsState.wait);
    WebSocket ws;
    try {
      ws = await _connector(url());
    } catch (_) {
      if (_closed) return;
      _set(WsState.off);
      _scheduleReconnect();
      return;
    }
    if (_closed) {
      unawaited(ws.close());
      return;
    }
    _ws = ws;
    send(register());
    ws.listen(
      (data) {
        if (!identical(_ws, ws)) return;
        if (data is String) {
          try {
            final m = jsonDecode(data);
            if (m is Map<String, dynamic>) onText(m);
          } catch (_) {/* a malformed message is ignored */}
        } else if (data is List<int>) {
          onBinary(data is Uint8List ? data : Uint8List.fromList(data));
        }
      },
      onDone: () => _dropped(ws),
      onError: (_) => _dropped(ws),
      cancelOnError: true,
    );
  }

  void _dropped(WebSocket ws) {
    if (!identical(_ws, ws)) return; // an old socket we closed ourselves
    _ws = null;
    _ping?.cancel();
    _set(WsState.off);
    onClosed();
    _scheduleReconnect();
  }

  void _scheduleReconnect() {
    if (_closed) return;
    _reconnect?.cancel();
    _reconnect = Timer(Duration(milliseconds: _delayMs + _rnd.nextInt(300)), connect);
    final cap = inSession() ? kLink.reconnectMaxInSessionMs : kLink.reconnectMaxIdleMs;
    _delayMs = min((_delayMs * kLink.reconnectGrowth).round(), cap);
  }

  /// the app came back to the front: do not wait for the next timer
  void reconnectNow() {
    if (_closed || _ws != null) return;
    _reconnect?.cancel();
    _delayMs = kLink.reconnectFirstMs;
    connect();
  }

  /// the relay answered `registered`
  void registered() {
    _delayMs = kLink.reconnectFirstMs;
    _set(WsState.on);
    _ping?.cancel();
    _lastPong = DateTime.now();
    _ping = Timer.periodic(Duration(seconds: kLink.pingEverySec), (_) {
      if (DateTime.now().difference(_lastPong).inSeconds > kLink.deadAfterSec) {
        _ws?.close(); // half-open: the done-callback reconnects
        return;
      }
      send({'t': 'ping'});
    });
  }

  void pong() => _lastPong = DateTime.now();

  /// after the phone slept the socket may be dead without anybody telling us: ping and give it a few seconds
  void probe() {
    if (!isOpen) return;
    final sentAt = DateTime.now();
    send({'t': 'ping'});
    Timer(const Duration(seconds: 4), () {
      if (isOpen && _lastPong.isBefore(sentAt)) _ws?.close();
    });
  }

  void send(Map<String, Object?> m) {
    if (isOpen) _ws!.add(jsonEncode(m));
  }

  /// A binary frame (file pieces). Dropped when the socket is not open: the caller never sends pieces without checking first.
  void sendBinary(Uint8List frame) {
    if (isOpen) _ws!.add(frame);
  }

  /// close the socket and do not come back (new relay address, app closing)
  Future<void> close() async {
    _closed = true;
    _reconnect?.cancel();
    _ping?.cancel();
    final ws = _ws;
    _ws = null;
    try {
      await ws?.close();
    } catch (_) {}
  }
}
