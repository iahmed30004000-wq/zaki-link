'use strict';
/* The host's connection to the relay: the decisions (pure logic, tested by server/test/linkgate.js; app.js uses them).
 *
 * - One attempt may not hang: a socket that never opens (a blocked port, a black hole) or that never answers `register` is given
 *   up after CONNECT_TIMEOUT_MS, and the next attempt starts. Before this the screen said "connecting" for ever.
 * - Retries slow down step by step (1 s, 1.6 s, 2.6 s ... up to a ceiling), so a down relay is not hammered.
 * - A refusal of `register` is not silent any more: `id_taken` and `bad_register` get one fresh identity (the stored number / key
 *   is not usable), a second refusal stops changing identity and says so.
 * - What is shown to the person: the i18n key of the reason (why_*). */
(function (root) {
  const CONNECT_TIMEOUT_MS = 12_000;
  const FIRST_DELAY_MS = 1000;
  const IDLE_CEILING_MS = 15_000;
  const LIVE_CEILING_MS = 3000;   // sessions are waiting to be picked up again: retry sooner

  const backoff = (prev, hasSessions) => Math.min(prev * 1.6, hasSessions ? LIVE_CEILING_MS : IDLE_CEILING_MS);

  // what to do with `{ t:'error', code }` while registering: 'regenerate' | 'rate' | 'show' | 'ignore'
  function registerError(code, regens) {
    const n = Number.isFinite(regens) ? regens : 0;
    if (code === 'id_taken') return n < 5 ? 'regenerate' : 'show';
    if (code === 'bad_register') return n < 1 ? 'regenerate' : 'show';
    if (code === 'rate_limited') return 'rate';
    return 'ignore';
  }

  // stage: 'timeout' | 'register' (+ code) | 'closed' (+ opened: did the socket ever open)
  function reasonKey({ stage, code, opened } = {}) {
    if (stage === 'timeout') return 'why_timeout';
    if (stage === 'register') {
      if (code === 'bad_register') return 'why_bad_register';
      if (code === 'id_taken') return 'why_id_taken';
      if (code === 'rate_limited') return 'why_rate';
      return 'why_server_error';
    }
    if (stage === 'closed' && opened) return 'why_dropped';
    return 'why_unreachable';
  }

  const api = { CONNECT_TIMEOUT_MS, FIRST_DELAY_MS, backoff, registerError, reasonKey };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLLink = api;
})(typeof window !== 'undefined' ? window : globalThis);
