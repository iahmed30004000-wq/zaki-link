'use strict';
/* Big data (a copied picture) in small acknowledged pieces, so it never sits in front of mouse and keyboard.
 *
 * Everything travels on one ordered socket: a single 1.5 MB message would delay every input event behind it by
 * seconds on a slow upload. Here at most WINDOW bytes are unacknowledged at any moment, and while the person is
 * moving the mouse the pieces slow down further.
 *
 * Wire: JSON {t:'blob', op:'begin', x, size, kind} / {op:'ack', x, got} / {op:'cancel', x}
 *       binary [u32 peer][u8 7][u32 x][u32 offset][piece <= CHUNK]
 * No DOM here: the logic is unit tested in Node (server/test/bulk.js). */
(function (root) {
  const CHUNK = 16 * 1024;
  const WINDOW = 64 * 1024;
  const ACK_EVERY = 32 * 1024;
  const IDLE_MS = 30_000;            // no progress for this long: give up
  const RETRY_MS = 50;

  const defaultTimers = { set: (f, ms) => setTimeout(f, ms), clear: (h) => clearTimeout(h) };

  // io: { sendJson(obj), sendChunk(Uint8Array [x][offset][piece]), blocked() -> bool, recentInput() -> bool, now?, timers? }
  class Sender {
    constructor(io, x, bytes, kind, onEnd = () => {}) {
      this.io = io; this.x = x; this.bytes = bytes; this.onEnd = onEnd;
      this.offset = 0; this.acked = 0; this.done = false; this.timer = null;
      this.now = io.now || (() => Date.now());
      this.timers = io.timers || defaultTimers;
      this.progressAt = this.now();
      io.sendJson({ t: 'blob', op: 'begin', x, size: bytes.length, kind });
      this.pump();
    }
    pump() {
      if (this.done) return;
      this.timers.clear(this.timer); this.timer = null;
      if (this.now() - this.progressAt > IDLE_MS) return this.cancel(true);
      let allowed = this.io.recentInput() ? 1 : Infinity;
      while (allowed > 0 && this.offset < this.bytes.length && this.offset - this.acked < WINDOW && !this.io.blocked()) {
        const piece = this.bytes.subarray(this.offset, Math.min(this.bytes.length, this.offset + CHUNK));
        const msg = new Uint8Array(8 + piece.length);
        const dv = new DataView(msg.buffer);
        dv.setUint32(0, this.x); dv.setUint32(4, this.offset); msg.set(piece, 8);
        this.io.sendChunk(msg);
        this.offset += piece.length; allowed--;
      }
      if (!this.done) this.timer = this.timers.set(() => this.pump(), RETRY_MS);
    }
    onAck(got) {
      if (this.done || !Number.isInteger(got) || got <= this.acked || got > this.offset) return;
      this.acked = got; this.progressAt = this.now();
      if (got >= this.bytes.length) return this._finish(true);
      this.pump();
    }
    cancel(tell) {
      if (this.done) return;
      if (tell) this.io.sendJson({ t: 'blob', op: 'cancel', x: this.x });
      this._finish(false);
    }
    _finish(ok) { this.done = true; this.timers.clear(this.timer); this.timer = null; this.bytes = null; this.onEnd(ok); }
  }

  // io: { sendJson(obj), accept(kind, size) -> bool, deliver(kind, Uint8Array), now? }
  class Receiver {
    constructor(io, limits) { this.io = io; this.limits = limits; this.cur = null; this.now = io.now || (() => Date.now()); }
    onMessage(m) {
      if (m.op === 'cancel') { if (this.cur && this.cur.x === m.x) this.cur = null; return; }
      if (m.op !== 'begin') return;
      const { x, size, kind } = m;
      const max = Object.hasOwn(this.limits, kind) ? this.limits[kind] : 0;
      if (!Number.isInteger(x) || !Number.isInteger(size) || size <= 0 || size > max || !this.io.accept(kind, size)) {
        this.io.sendJson({ t: 'blob', op: 'cancel', x }); return;
      }
      this.cur = { x, kind, buf: new Uint8Array(size), got: 0, acked: 0, at: this.now() };   // a new one replaces an unfinished one
    }
    // payload: [u32 x][u32 offset][piece]
    onChunk(payload) {
      const c = this.cur;
      if (!c || payload.length <= 8) return;
      const dv = new DataView(payload.buffer, payload.byteOffset, 8);
      if (dv.getUint32(0) !== c.x) return;
      const offset = dv.getUint32(4), piece = payload.subarray(8);
      if (offset !== c.got || piece.length > CHUNK || offset + piece.length > c.buf.length || this.now() - c.at > IDLE_MS) {
        this.cur = null; this.io.sendJson({ t: 'blob', op: 'cancel', x: c.x }); return;
      }
      c.buf.set(piece, offset); c.got += piece.length; c.at = this.now();
      if (c.got === c.buf.length || c.got - c.acked >= ACK_EVERY) { c.acked = c.got; this.io.sendJson({ t: 'blob', op: 'ack', x: c.x, got: c.got }); }
      if (c.got === c.buf.length) { this.cur = null; this.io.deliver(c.kind, c.buf); }
    }
    drop() { this.cur = null; }
  }

  const api = { Sender, Receiver, CHUNK, WINDOW, ACK_EVERY, IDLE_MS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLBulk = api;
})(typeof window !== 'undefined' ? window : globalThis);
