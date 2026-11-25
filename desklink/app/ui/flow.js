'use strict';
/* Picture flow control for one viewer (host side).
 *
 * The viewer acknowledges every picture as it arrives. The host allows only a few unacknowledged pictures
 * "in the air" and adapts how many from the time they wait in queues on the way. Without this a slow upload
 * fills the socket buffer and everything the viewer sees is seconds old, which feels like a frozen remote.
 *
 *   canSend()   may another picture go out now? (also forgets pictures that were never acknowledged)
 *   onSent(len) a picture of `len` bytes left
 *   onAck(len)  the viewer got a picture of `len` bytes: everything sent before it is settled too
 *   flush()     forget what is in the air (the viewer asked for a fresh picture)
 *
 * Frames are matched by length only (nothing is added to the picture itself, so older viewers are unaffected).
 * Tuned with app/test/netlab/flowsim.mjs; the numbers are pinned by server/test/flow.js. */
(function (root) {
  const Q_LOW = 80;            // ms of queueing: below this, allow one more picture
  const Q_HIGH = 250;          // above this, halve
  const BASE_BUCKET_MS = 10_000;
  const MAX_FLIGHT = 64;
  const MAX_WINDOW = 30;

  class FrameFlow {
    constructor({ now = () => Date.now(), fps = 15 } = {}) {
      this.now = now;
      this.flight = [];                       // { len, t } oldest first
      this.w = 2;                             // pictures allowed in the air
      this.buckets = [Infinity, Infinity];    // smallest round trip of the last two 10 s spans
      this.bucketAt = 0;
      this.base = Infinity;                   // the line's own round trip, queueing excluded
      this.hold = 0;                          // no growth / no second halving before this time
      this.lost = 0;
      this.lastAckAt = 0;
      this.fps = fps;
    }

    setFps(fps) { if (fps > 0) this.fps = fps; }

    // enough pictures in the air to keep `fps` going over this round trip, never many on a very slow line
    get wMax() {
      if (!isFinite(this.base)) return 2;
      if (this.base > 1000) return 1;
      return Math.min(MAX_WINDOW, Math.max(3, 2 + Math.ceil(1.5 * this.fps * this.base / 1000)));
    }

    canSend() {
      const t = this.now();
      const dead = isFinite(this.base) ? Math.max(3000, 5 * this.base) : 5000;
      while (this.flight.length && t - this.flight[0].t > dead) { this.flight.shift(); this.lost++; this.w = 1; this.hold = t + 1000; }
      return this.flight.length < Math.floor(this.w);
    }

    onSent(len) {
      this.flight.push({ len, t: this.now() });
      if (this.flight.length > MAX_FLIGHT) this.flight.shift();
    }

    onAck(len) {
      const t = this.now();
      const i = this.flight.findIndex((f) => f.len === len);
      if (i < 0) return;
      const f = this.flight[i];
      this.flight.splice(0, i + 1);           // earlier ones never arrived (dropped on the way)
      const rtt = t - f.t;
      this.lastAckAt = t;
      if (t - this.bucketAt > BASE_BUCKET_MS) { this.buckets = [this.buckets[1], Infinity]; this.bucketAt = t; }
      this.buckets[1] = Math.min(this.buckets[1], rtt);
      this.base = Math.min(this.buckets[0], this.buckets[1]);
      const queued = rtt - this.base;
      if (queued > Q_HIGH) this._shrink(t);
      else if (queued < Q_LOW && t >= this.hold) this.w = Math.min(this.wMax, this.w + 1);
      if (this.w > this.wMax) this.w = this.wMax;
    }

    flush() { this.flight.length = 0; }

    _shrink(t) {
      if (t < this.hold) return;
      this.w = Math.max(1, this.w * 0.5);
      this.hold = t + Math.max(1500, 4 * (isFinite(this.base) ? this.base : 300));
    }
  }

  const api = { FrameFlow };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLFlow = api;
})(typeof window !== 'undefined' ? window : globalThis);
