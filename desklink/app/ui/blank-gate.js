'use strict';
/* Hiding this PC's screen from the room while a viewer works — the HOST's decision (pure logic, tested by server/test/blankgate.js).
 *
 * A viewer with control may send { t:'ctrl', op:'blank', on:true|false }. Turning the black-out ON is carried out only when
 * the person at this PC left "allow hiding the screen" on in Settings (ON by default; the owner can switch it off), the viewer
 * has control, its link is up, and the last request was not a moment ago. Turning it OFF is always accepted from a viewer that
 * asked for it (nothing here may keep a screen black against the viewer who is working on it).
 * The black-out is lifted at once when the viewer who asked for it goes away (ends the session, loses its link), when the owner
 * switches the option off, or when the person in front of the PC presses Ctrl+Alt+Shift+B. */
(function (root) {
  const MIN_GAP_MS = 1500;

  // 'ok' | 'disabled' | 'no_control' | 'down' | 'rate'
  function blankDecision({ on, allowed, perms, peerDown, now, lastAt }) {
    if (on === false) return 'ok';
    if (allowed !== true) return 'disabled';
    if (!perms || perms.control !== true) return 'no_control';
    if (peerDown) return 'down';
    if (Number.isFinite(lastAt) && Number.isFinite(now) && now - lastAt < MIN_GAP_MS) return 'rate';
    return 'ok';
  }

  // the Rust side's error text -> the reason the viewer is told
  function failReason(err) {
    const e = String(err || '');
    if (e.includes('unsupported')) return 'unsupported';
    if (e.includes('hotkey')) return 'hotkey';
    return 'failed';
  }

  const api = { blankDecision, failReason, MIN_GAP_MS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLBlank = api;
})(typeof window !== 'undefined' ? window : globalThis);
