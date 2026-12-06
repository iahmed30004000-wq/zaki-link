'use strict';
/* "Record this session" — the HOST's decision (pure logic, tested by server/test/recgate.js).
 *
 * The person at this PC switches recording on in Settings (it is OFF by default). Even then the host records only while
 * EVERY viewer that is connected can show the other side a permanent "this session is being recorded" banner (it says so
 * in its hello: caps.rec === true). So a viewer can never be recorded without being told:
 *   - a viewer whose hello has not arrived yet (caps unknown) stops the recording until it has said what it can do,
 *   - a viewer that does not know the banner (an old app, the phone's web page) stops it for as long as it is connected,
 *   - H.264 pictures are not recorded (only the JPEG pictures the app already sends are kept), so that mode refuses it,
 *   - nobody connected, nothing recorded.
 * The decision says why, so the owner can be told. Viewers whose link is down are not counted: nobody sees the screen then,
 * and they are told again (with the time already recorded) when they come back. */
(function (root) {
  // 'ok' | 'disabled' | 'no_viewer' | 'unknown_caps' | 'legacy_viewer' | 'h264'
  function recDecision({ enabled, viewers, h264 }) {
    if (enabled !== true) return { record: false, reason: 'disabled' };
    const live = Array.isArray(viewers) ? viewers : [];
    if (!live.length) return { record: false, reason: 'no_viewer' };
    if (live.some((v) => !v || !v.caps)) return { record: false, reason: 'unknown_caps' };
    if (live.some((v) => v.caps.rec !== true)) return { record: false, reason: 'legacy_viewer' };
    if (h264 === true) return { record: false, reason: 'h264' };
    return { record: true, reason: 'ok' };
  }

  // seconds the viewer says the recording has already been going (never negative, never absurd)
  function agoMs(since, now) {
    if (!Number.isFinite(since) || !Number.isFinite(now)) return 0;
    return Math.min(Math.max(0, now - since), 7 * 24 * 3600 * 1000);
  }

  // the setting values, kept inside what the recorder accepts (recorder.rs clamps the same way)
  const clamp = (v, lo, hi, dflt) => (Number.isFinite(Number(v)) && v !== '' && v !== null ? Math.min(hi, Math.max(lo, Math.round(Number(v)))) : dflt);
  const DEFAULTS = { fps: 2, segmentMin: 10, capMb: 2048 };
  const limits = {
    fps: (v) => clamp(v, 1, 5, DEFAULTS.fps),
    segmentMin: (v) => clamp(v, 1, 60, DEFAULTS.segmentMin),
    capMb: (v) => clamp(v, 100, 102400, DEFAULTS.capMb),
  };

  const api = { recDecision, agoMs, limits, DEFAULTS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLRec = api;
})(typeof window !== 'undefined' ? window : globalThis);
