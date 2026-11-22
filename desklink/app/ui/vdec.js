'use strict';
/* H.264 viewer decoder (video kind 5). Plain script (no modules) so it can also be driven from the
 * browser test harness in app/test/. It owns exactly one VideoDecoder and never leaks a VideoFrame:
 * every frame handed to `output` is closed in a `finally`.
 *
 * Wire format of one message (the same buffer the relay forwards):
 *   [u32 peerId][u8 kind=5][u8 flags bit0=IDR][u32 seq BE][Annex-B access unit]
 *
 * Loss handling (the relay / data channel may drop whole frames, never half of one):
 *   - seq <= last                      -> dropped (late or duplicate, e.g. after a route change)
 *   - gap in seq, or before 1st key    -> non-key frames are discarded until the next IDR
 *   - decoder backed up (queue > 3)    -> non-key frames discarded until the next IDR
 *   - decoder error                    -> decoder closed and recreated, wait for an IDR
 * Whenever it needs a key frame it calls onNeedKey(), at most once per second.
 * Memory: a configured VideoDecoder holds buffers, so one that has seen no H.264 frame for IDLE_CLOSE_MS
 * (the host went back to JPEG) is closed; the next key frame reopens it. */
(function () {
  const HEADER = 10;
  const PROBE = 'avc1.640028';
  const MAX_QUEUE = 3;
  const NEED_KEY_GAP_MS = 1000;
  const IDLE_CLOSE_MS = 10000;
  const IDLE_CHECK_MS = 2500;
  // the MFT encoder writes no colour description into the SPS: say it ourselves (what the host's NV12 is)
  const COLOR = { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false };

  const hex2 = (n) => n.toString(16).padStart(2, '0');

  class H264Viewer {
    /** @param {CanvasRenderingContext2D} ctx
     *  @param {{onNeedKey?:()=>void, onSize?:(w:number,h:number)=>void, onFrame?:()=>void, now?:()=>number, api?:object}} cb */
    constructor(ctx, cb = {}) {
      this.ctx = ctx;
      this.onNeedKey = cb.onNeedKey || (() => {});
      this.onSize = cb.onSize || (() => {});
      this.onFrame = cb.onFrame || (() => {});
      this.now = cb.now || (() => performance.now());
      this.api = cb.api || { VideoDecoder: globalThis.VideoDecoder, EncodedVideoChunk: globalThis.EncodedVideoChunk };
      this.dec = null;
      this.sps = null;          // bytes of the SPS the decoder is configured for
      this.codec = '';
      this.last = -1;           // last accepted seq (-1 = none yet)
      this.haveKey = false;     // a key frame was fed since the last discontinuity
      this.closed = false;
      this.lastAsk = -Infinity;
      this.lastPush = 0;
      this.idleTimer = null;
      // counters, used by the test harness and the stats line
      this.stats = { pushed: 0, decoded: 0, closed: 0, errors: 0, dropped: 0, keys: 0, reconfigs: 0, idleClosed: 0 };
    }

    /** Can this WebView decode H.264 at all? (does not create a decoder) */
    static async supported() {
      try {
        const VD = globalThis.VideoDecoder;
        if (typeof VD === 'undefined' || typeof globalThis.EncodedVideoChunk === 'undefined') return false;
        const r = await VD.isConfigSupported({ codec: PROBE, optimizeForLatency: true });
        return !!(r && r.supported);
      } catch { return false; }
    }

    /** Parse the message header. Returns null for anything that is not a plausible kind-5 frame. */
    static parse(buf) {
      if (!buf || buf.byteLength <= HEADER) return null;
      const u8 = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
      if (u8[4] !== 5) return null;
      const dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength);
      return { key: (u8[5] & 1) === 1, seq: dv.getUint32(6), data: u8.subarray(HEADER) };
    }

    /** Find the SPS NAL in an Annex-B buffer; returns its bytes (without start code) or null. */
    static findSps(data) {
      const n = data.length;
      for (let i = 0; i + 4 < n; i++) {
        if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 0x1f) === 7) {
          let end = n;
          for (let j = i + 4; j + 2 < n; j++) {
            if (data[j] === 0 && data[j + 1] === 0 && (data[j + 2] === 1 || (data[j + 2] === 0 && j + 3 < n && data[j + 3] === 1))) { end = j; break; }
          }
          return data.subarray(i + 3, end);
        }
        if (i > 2048) break;   // the SPS is always at the very start of a key frame
      }
      return null;
    }

    /** 'avc1.PPCCLL' from SPS bytes (nal header, profile_idc, constraint flags, level_idc). */
    static codecString(sps) {
      return sps && sps.length >= 4 ? 'avc1.' + hex2(sps[1]) + hex2(sps[2]) + hex2(sps[3]) : PROBE;
    }

    _ask() {
      const t = this.now();
      if (t - this.lastAsk < NEED_KEY_GAP_MS) return;
      this.lastAsk = t;
      try { this.onNeedKey(); } catch { /* the app's problem */ }
    }

    _discontinuity() {
      this.haveKey = false;
      this._ask();
    }

    _open(sps, codec) {
      this._shut();
      const VD = this.api.VideoDecoder;
      const dec = new VD({
        output: (frame) => this._output(frame),
        error: () => this._failed(dec),
      });
      this.dec = dec;
      try {
        dec.configure({ codec, optimizeForLatency: true, colorSpace: COLOR });   // no `description`: Annex-B in-band SPS/PPS
      } catch {
        this._failed(dec);
        return false;
      }
      this.sps = sps.slice();
      this.codec = codec;
      this.stats.reconfigs++;
      if (this.idleTimer === null) this.idleTimer = globalThis.setInterval(() => this._idleTick(), IDLE_CHECK_MS);
      return true;
    }

    /** Close a decoder nobody has fed for a while (the host is sending JPEG again). */
    _idleTick() {
      if (this.closed || !this.dec || this.now() - this.lastPush < IDLE_CLOSE_MS) return;
      this.stats.idleClosed++;
      this._shut();
      this.sps = null;
      this.haveKey = false;
      this.last = -1;
    }

    _shut() {
      if (this.idleTimer !== null) { globalThis.clearInterval(this.idleTimer); this.idleTimer = null; }
      const d = this.dec;
      this.dec = null;
      if (d) { try { d.close(); } catch { /* already closed */ } }
    }

    _failed(dec) {
      if (dec !== this.dec) return;   // an old decoder's late error
      this.stats.errors++;
      this._shut();
      this.sps = null;
      this._discontinuity();
    }

    _output(frame) {
      this.stats.decoded++;
      try {
        if (this.closed) return;
        const w = frame.displayWidth, h = frame.displayHeight, cv = this.ctx.canvas;
        if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; try { this.onSize(w, h); } catch { /* ignore */ } }
        this.ctx.drawImage(frame, 0, 0);
        try { this.onFrame(); } catch { /* ignore */ }
      } finally {
        try { frame.close(); } catch { /* already closed */ }
        this.stats.closed++;
      }
    }

    /** Feed one relay/data-channel message. Never throws. */
    push(buf) {
      if (this.closed) return;
      const m = H264Viewer.parse(buf);
      if (!m) return;
      this.stats.pushed++;
      this.lastPush = this.now();
      // late / duplicate frames (serial-number comparison so a u32 wrap is harmless)
      if (this.last >= 0) {
        const delta = (m.seq - this.last) >>> 0;
        if (delta === 0 || delta > 0x80000000) { this.stats.dropped++; return; }
        if (delta > 1) this.haveKey = false;          // frames went missing: wait for an IDR
      }
      this.last = m.seq;
      if (!m.key) {
        if (!this.haveKey || !this.dec) { this.stats.dropped++; this._ask(); return; }
        if (this.dec.decodeQueueSize > MAX_QUEUE) { this.stats.dropped++; this._discontinuity(); return; }
      } else {
        const sps = H264Viewer.findSps(m.data);
        if (!sps) { this.stats.dropped++; this._ask(); return; }        // a key frame without SPS cannot start a stream
        const same = this.sps && this.sps.length === sps.length && this.sps.every((b, i) => b === sps[i]);
        if (!this.dec || !same) {
          if (!this._open(sps, H264Viewer.codecString(sps))) return;
        }
        this.haveKey = true;
        this.stats.keys++;
      }
      try {
        this.dec.decode(new this.api.EncodedVideoChunk({ type: m.key ? 'key' : 'delta', timestamp: m.seq, data: m.data }));
      } catch {
        this._failed(this.dec);
      }
    }

    /** Resolve once every queued frame has been output (used by the test harness). */
    async flush() {
      try { if (this.dec) await this.dec.flush(); } catch { /* decoder failed meanwhile */ }
    }

    /** Close the decoder; later output callbacks only close their frames. */
    close() {
      this.closed = true;
      this._shut();
    }
  }

  globalThis.ZLVideoDecoder = H264Viewer;
})();
