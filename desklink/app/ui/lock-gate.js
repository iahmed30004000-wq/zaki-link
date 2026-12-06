'use strict';
/* "Lock this PC when the remote session ends" — the HOST's decision (pure logic, tested by server/test/lockgate.js).
 *
 * A viewer that ends its session on purpose may first send { t:'ctrl', op:'lock' }. The host locks Windows (the
 * ordinary LockWorkStation, nothing is signed out or closed) only when ALL of these hold:
 *   - the person at this PC switched "allow remote lock" on in this app's Settings (it is OFF by default; the viewer's
 *     own option changes nothing here),
 *   - that viewer was granted control (a view-only viewer can never lock),
 *   - the viewer's link is up,
 *   - the last lock was not a few seconds ago.
 * Anything else is ignored; the decision says why. */
(function (root) {
  const MIN_GAP_MS = 5000;

  // 'ok' | 'disabled' | 'no_control' | 'down' | 'rate'
  function lockDecision({ allowed, perms, peerDown, now, lastAt }) {
    if (allowed !== true) return 'disabled';
    if (!perms || perms.control !== true) return 'no_control';
    if (peerDown) return 'down';
    if (Number.isFinite(lastAt) && Number.isFinite(now) && now - lastAt < MIN_GAP_MS) return 'rate';
    return 'ok';
  }

  const api = { lockDecision, MIN_GAP_MS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLLock = api;
})(typeof window !== 'undefined' ? window : globalThis);
