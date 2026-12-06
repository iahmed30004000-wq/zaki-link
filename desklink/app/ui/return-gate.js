'use strict';
/* Remote restart and "come back": the HOST's decisions (pure logic, tested by server/test/returngate.js).
 *
 * 1. Restart gate. A viewer with control may send { t:'ctrl', op:'restart', force } (restart Windows) or
 *    { t:'ctrl', op:'restart_app' } (kill and restart this app). It is carried out only when the person at this PC left that
 *    option on in Settings (ON by default: the owner of the PC decides, and can switch it off), the viewer has control, its
 *    link is up, and the last such request was not a few seconds ago. There is no countdown and no cancel button on this PC.
 *
 * 2. Return grant. When a session is accepted, the host gives the viewer a random one-time RETURN TOKEN. The token is bound to
 *    that viewer's number, remembered by the host for a limited time after the viewer was last seen (it is kept fresh while the
 *    session lives), and used up by the first connection that proves it. After a restart, a crash or a kill of the app the
 *    viewer connects again and answers the host's challenge with HMAC(token) instead of the password; the host accepts it once,
 *    with the same control / files permissions the session had. It never carries the secure-desktop grant (that is decided
 *    separately), and it is useless to any other viewer number. The wire is unchanged: the usual challenge / auth messages. */
(function (root) {
  const MIN_GAP_MS = 10_000;
  const DEFAULT_WINDOW_MIN = 15;
  const MAX_WINDOW_MIN = 120;

  // 'ok' | 'disabled' | 'no_control' | 'down' | 'rate'
  function restartDecision({ allowed, perms, peerDown, now, lastAt }) {
    if (allowed !== true) return 'disabled';
    if (!perms || perms.control !== true) return 'no_control';
    if (peerDown) return 'down';
    if (Number.isFinite(lastAt) && Number.isFinite(now) && now - lastAt < MIN_GAP_MS) return 'rate';
    return 'ok';
  }

  const clampWindowMin = (m) => (Number.isFinite(m) ? Math.min(MAX_WINDOW_MIN, Math.max(1, Math.round(m))) : DEFAULT_WINDOW_MIN);

  // the key the viewer and the host both use for the challenge (never the password)
  const macKey = (token) => 'RT:' + token;

  // rec: { viewer, token, control, files, until }   (secure is never part of it)
  function newRecord({ viewer, perms, token, now, windowMin }) {
    return { viewer, token, control: !!(perms && perms.control), files: !!(perms && perms.files), until: now + clampWindowMin(windowMin) * 60_000 };
  }
  function touchRecord(rec, now, windowMin) {
    return rec ? { ...rec, until: now + clampWindowMin(windowMin) * 60_000 } : rec;
  }
  const validToken = (t) => typeof t === 'string' && /^[0-9a-f]{64}$/.test(t);

  function sameMac(a, b) {
    if (typeof a !== 'string' || typeof b !== 'string') return false;
    let diff = a.length ^ b.length;
    for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ (b.charCodeAt(i) || 0);
    return diff === 0;
  }

  // 'none' (no usable record: try the password) | 'expired' | 'other' (a record for a DIFFERENT viewer) | 'bad' | 'ok'
  // hmac(key, message) -> hex string (or a promise of it)
  async function verifyReturn({ rec, from, mac, nonce, now, hmac }) {
    if (!rec || !validToken(rec.token)) return 'none';
    if (rec.viewer !== from) return 'other';
    if (!(rec.until > now)) return 'expired';
    const expect = await hmac(macKey(rec.token), nonce);
    return sameMac(expect, mac) ? 'ok' : 'bad';
  }

  // what the returning viewer gets: its old control / files, never the secure grant
  const returnPerms = (rec) => ({ control: !!rec.control, files: !!rec.files, secure: false });

  const api = { restartDecision, newRecord, touchRecord, verifyReturn, returnPerms, macKey, validToken, clampWindowMin, MIN_GAP_MS, DEFAULT_WINDOW_MIN, MAX_WINDOW_MIN };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLReturn = api;
})(typeof window !== 'undefined' ? window : globalThis);
