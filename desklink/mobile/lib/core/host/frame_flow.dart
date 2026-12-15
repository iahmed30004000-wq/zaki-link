// Picture flow control for one viewer (the phone as a HOST). A port of app/ui/flow.js: the viewer acknowledges every picture, the host
// allows only a few unacknowledged ones "in the air" and adapts how many from the time they wait in queues on the way. Frames are
// matched by their total length (nothing is added to the picture, so every viewer works with it).
import 'dart:math';

class FrameFlow {
  FrameFlow({int Function()? now, this.fps = 15}) : _now = now ?? (() => DateTime.now().millisecondsSinceEpoch);

  static const double _qLow = 80; // ms of queueing: below this, allow one more picture
  static const double _qHigh = 250; // above this, halve
  static const int _baseBucketMs = 10000;
  static const int _maxFlight = 64;
  static const int _maxWindow = 30;

  final int Function() _now;
  int fps;
  final List<({int len, int t})> _flight = [];
  double w = 2; // pictures allowed in the air
  List<double> _buckets = [double.infinity, double.infinity];
  int _bucketAt = 0;
  double base = double.infinity; // the line's own round trip, queueing excluded
  int _hold = 0; // no growth / no second halving before this time
  int lost = 0;
  int lastAckAt = 0;

  int get inFlight => _flight.length;

  int get wMax {
    if (!base.isFinite) return 2;
    if (base > 1000) return 1;
    return min(_maxWindow, max(3, 2 + (1.5 * fps * base / 1000).ceil()));
  }

  bool canSend() {
    final t = _now();
    final dead = base.isFinite ? max(3000, 5 * base) : 5000;
    while (_flight.isNotEmpty && t - _flight.first.t > dead) {
      _flight.removeAt(0);
      lost++;
      w = 1;
      _hold = t + 1000;
    }
    return _flight.length < w.floor();
  }

  void onSent(int len) {
    _flight.add((len: len, t: _now()));
    if (_flight.length > _maxFlight) _flight.removeAt(0);
  }

  void onAck(int len) {
    final t = _now();
    final i = _flight.indexWhere((f) => f.len == len);
    if (i < 0) return;
    final f = _flight[i];
    _flight.removeRange(0, i + 1); // earlier ones never arrived (dropped on the way)
    final rtt = (t - f.t).toDouble();
    lastAckAt = t;
    if (t - _bucketAt > _baseBucketMs) {
      _buckets = [_buckets[1], double.infinity];
      _bucketAt = t;
    }
    _buckets[1] = min(_buckets[1], rtt);
    base = min(_buckets[0], _buckets[1]);
    final queued = rtt - base;
    if (queued > _qHigh) {
      _shrink(t);
    } else if (queued < _qLow && t >= _hold) {
      w = min(wMax.toDouble(), w + 1);
    }
    if (w > wMax) w = wMax.toDouble();
  }

  void flush() => _flight.clear();

  void _shrink(int t) {
    if (t < _hold) return;
    w = max(1.0, w * 0.5);
    _hold = t + max(1500, (4 * (base.isFinite ? base : 300)).round());
  }
}
