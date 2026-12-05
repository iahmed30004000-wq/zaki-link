'use strict';
/* Automatic quality drop for ONE viewer (host side, JPEG pictures with flow control).
 *
 * When the line cannot carry the picture the flow control (flow.js) shrinks its window to 1-2 pictures and the
 * viewer sees a slideshow at the quality it chose. Smaller pictures (the "speed" preset) are then the only way
 * to get more of them through, so for a while this viewer is served with those settings, and it is told so.
 *
 *   sent()       a picture went out to this viewer
 *   wanted()     a picture was skipped because the window was full (there IS something new to show)
 *   tick(w)      every few hundred ms with the flow window; returns 'on' / 'off' on a change, else null
 *   reset(coolMs) the person picked a quality themselves: stand down, do not come back for `coolMs`
 *
 * "Slow" means all of: the window is at most 2 pictures, fewer than MIN_FPS pictures per second leave, and
 * pictures keep being skipped for want of room, and all of it for CONFIRM_MS in a row. A still screen
 * (nothing new to send, nothing skipped) never counts, and neither does a busy screen on a fast line.
 * It stays on for HOLD_MS (the next time twice as long, up to MAX_HOLD_MS), then the chosen quality is tried
 * again: if the line is still slow it will switch back within CONFIRM_MS. Pure logic, tested by server/test/adapt.js. */
(function (root) {
  const CONFIRM_MS = 5000;
  const MIN_FPS = 6;
  const MAX_WINDOW = 3;           // smoothed flow window
  const W_SMOOTH = 0.2;           // weight of each 300 ms sample
  const FPS_SPAN_MS = 2000;       // pictures per second are counted over this span
  const WANT_SPAN_MS = 1500;      // "pictures are being skipped" = one was skipped this recently
  const HOLD_MS = 60_000;
  const MAX_HOLD_MS = 600_000;
  const MAX_SAMPLES = 256;

  class QualityAdapt {
    constructor({ now = () => Date.now() } = {}) {
      this.now = now;
      this.active = false;
      this.eligible = true;          // false when the viewer already asked for the smallest settings
      this.sentAt = [];              // times of recent pictures
      this.wantedAt = 0;
      this.slowSince = 0;
      this.wAvg = NaN;               // the flow window, smoothed
      this.until = 0;                // while active: when to try the chosen quality again
      this.coolUntil = 0;
      this.hold = HOLD_MS;
      this.lastOffAt = -Infinity;
    }

    sent() {
      this.sentAt.push(this.now());
      if (this.sentAt.length > MAX_SAMPLES) this.sentAt.shift();
    }

    wanted() { this.wantedAt = this.now(); }

    fps(t = this.now()) {
      while (this.sentAt.length && t - this.sentAt[0] > FPS_SPAN_MS) this.sentAt.shift();
      return this.sentAt.length / (FPS_SPAN_MS / 1000);
    }

    _off(t) {
      this.active = false; this.slowSince = 0; this.lastOffAt = t; this.sentAt.length = 0; this.wAvg = NaN;
      return 'off';
    }

    tick(w) {
      const t = this.now();
      this.wAvg = Number.isNaN(this.wAvg) ? w : this.wAvg + (w - this.wAvg) * W_SMOOTH;
      if (this.active) {
        if (!this.eligible || t >= this.until) return this._off(t);
        return null;
      }
      if (!this.eligible || t < this.coolUntil) { this.slowSince = 0; return null; }
      const slow = this.wAvg <= MAX_WINDOW && this.fps(t) < MIN_FPS && t - this.wantedAt <= WANT_SPAN_MS;
      if (!slow) { this.slowSince = 0; return null; }
      if (!this.slowSince) this.slowSince = t;
      if (t - this.slowSince < CONFIRM_MS) return null;
      if (t - this.lastOffAt > MAX_HOLD_MS) this.hold = HOLD_MS; else this.hold = Math.min(MAX_HOLD_MS, this.hold * 2);
      this.active = true; this.until = t + this.hold; this.slowSince = 0;
      return 'on';
    }

    // returns true if it was on (the viewer must be told it is off)
    reset(coolMs = 120_000) {
      const t = this.now(), was = this.active;
      if (was) this._off(t);
      this.slowSince = 0; this.coolUntil = t + coolMs;
      return was;
    }
  }

  // what a viewer that asked for `cfg` is served while the drop is on: the "speed" settings, never above what it asked for
  function lowered(cfg, speed) {
    return {
      ...cfg,
      fps: Math.min(cfg.fps, speed.fps), quality: Math.min(cfg.quality, speed.quality), scale: Math.min(cfg.scale, speed.scale),
    };
  }
  // the chosen settings are bigger than "speed" in some way, so lowering them changes something
  function canLower(cfg, speed) {
    return !!cfg && (cfg.fps > speed.fps || cfg.quality > speed.quality || cfg.scale > speed.scale);
  }

  const api = { QualityAdapt, lowered, canLower, CONFIRM_MS, MIN_FPS, HOLD_MS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLAdapt = api;
})(typeof window !== 'undefined' ? window : globalThis);
