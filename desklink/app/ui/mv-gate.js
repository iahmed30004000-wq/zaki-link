'use strict';
/* "More than one mouse": the host's decisions for several viewers on one PC (pure logic, tested by server/test/mvgate.js; app.js uses them).
 *
 * - OFF by default. OFF means exactly what it was before this feature (up to 8 viewers, the old idle-based arbitration): nothing here changes what is sent or injected.
 * - ON: up to `max` viewers (2..8). Everybody's pointer is shown to everybody, but Windows has ONE real cursor, so the real mouse and
 *   keyboard belong to one person at a time (the "holder"). The holder changes only by an explicit act:
 *     mode 'ask'  -> a viewer who presses «خُذ التحكم» gets it at once;
 *     mode 'host' -> the request goes to the host, who gives it.
 *   The host may also take it back for itself, or make one person watch-only. */
(function (root) {
  const DEFAULTS = { enabled: false, max: 4, pointers: true, mode: 'ask', labels: true, touch: false };
  const MAX_LO = 2, MAX_HI = 8;

  const limits = {
    max(v) { const n = Math.round(Number(v)); return Number.isFinite(n) ? Math.min(MAX_HI, Math.max(MAX_LO, n)) : DEFAULTS.max; },
  };
  const normMode = (m) => (m === 'host' ? 'host' : 'ask');

  const LEGACY_MAX = 8;   // what the host has always served at once: OFF changes nothing
  const maxViewers = ({ enabled, max } = {}) => (enabled === true ? limits.max(max) : LEGACY_MAX);
  const canAdmit = ({ enabled, max, current } = {}) => (Number(current) || 0) < maxViewers({ enabled, max });

  // 'legacy' (OFF: the old arbitration decides) | 'ok' (this viewer drives) | 'drop' (pointer only)
  function inputDecision({ enabled, holder, id, control } = {}) {
    if (enabled !== true) return 'legacy';
    return control !== false && holder != null && holder === id ? 'ok' : 'drop';
  }

  // a lone viewer needs nobody's permission: it holds the control until a second person joins
  const autoHolder = ({ enabled, holder, count, id, control } = {}) =>
    (enabled === true && holder == null && count === 1 && control !== false ? id : null);

  function takeDecision({ enabled, mode, control, holder, id } = {}) {
    if (enabled !== true) return { act: 'deny', reason: 'off' };
    if (control === false) return { act: 'deny', reason: 'view_only' };
    if (holder != null && holder === id) return { act: 'same' };
    return normMode(mode) === 'host' ? { act: 'ask' } : { act: 'grant' };
  }

  // «touch mode» (OFF by default, only with several viewers on): Windows has one real mouse, so a viewer who does not hold it acts as a FINGER
  // instead (Windows takes several touch contacts at once). Returns what its pointer event does as a finger: 'down' | 'move' | 'up', or null (nothing).
  // Only the left button; the wheel and the keyboard stay with the holder. The holder keeps the real mouse.
  function touchDecision({ enabled, touch, mode, holder, id, control, k, b } = {}) {
    // in mode «host» the person hands the mouse over himself: nobody becomes a finger on their own
    if (enabled !== true || touch !== true || normMode(mode) === 'host' || control === false || (holder != null && holder === id)) return null;
    if (k === 'mm') return 'move';
    if ((k === 'md' || k === 'mu') && (b === 0 || b === undefined || b === null)) return k === 'md' ? 'down' : 'up';
    return null;
  }

  // «host first» (OFF by default): while the person at this PC has moved the real mouse within the last `holdMs`, what viewers send for the pointer waits.
  // The release of a button and the keyboard are never held back (a button must not stay stuck). 'drop' | 'ok'.
  const HOLD = { min: 300, max: 10000, def: 1500 };
  const holdMs = (v) => { const n = Math.round(Number(v)); return Number.isFinite(n) ? Math.min(HOLD.max, Math.max(HOLD.min, n)) : HOLD.def; };
  function hostFirstDecision({ enabled, idleMs, hold, k } = {}) {
    if (enabled !== true || !(k === 'mm' || k === 'md' || k === 'wh')) return 'ok';
    return Number(idleMs) < holdMs(hold) ? 'drop' : 'ok';
  }

  // The viewer whose pointer is being held back is told so (`ctrl owner_busy`, one short notice, nothing else): at most once per `every` ms, so a long
  // stretch of the owner moving is a reminder now and then, not a flood. true = send it now.
  const OWNER_NOTE_EVERY = 10000;
  function ownerBusyNotice({ dropped, last, now, every } = {}) {
    if (dropped !== true) return false;
    const e = Number(every) > 0 ? Number(every) : OWNER_NOTE_EVERY;
    return !(Number(last) > 0) || Number(now) - Number(last) >= e;
  }

  const mayRelease = ({ holder, id } = {}) => holder != null && holder === id;

  // optional fields added to roster / cursors messages: none at all while OFF
  const extras = ({ enabled, labels } = {}) => (enabled === true && labels === false ? { lbl: false } : {});

  const api = { DEFAULTS, limits, normMode, maxViewers, canAdmit, inputDecision, autoHolder, takeDecision, mayRelease, extras, touchDecision, hostFirstDecision, ownerBusyNotice, OWNER_NOTE_EVERY, holdMs, HOLD };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else root.ZLMv = api;
})(typeof self !== 'undefined' ? self : this);
