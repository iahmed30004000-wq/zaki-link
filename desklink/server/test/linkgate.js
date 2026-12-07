// The host's connection to the relay (app/ui/link-gate.js): how long one attempt may take, how the retries slow down, what a
// refusal from the relay means, and the reason shown to the person. Pure logic; the app's use of it is checked in app/test/e2e-app.mjs (ONLY=conn).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const G = createRequire(import.meta.url)('../../app/ui/link-gate.js');
const ok = (m) => console.log('ok  ' + m);

// one attempt may not hang for ever: a socket that never opens (blocked port, black-hole) or never answers `register` is given up
assert.ok(G.CONNECT_TIMEOUT_MS >= 5000 && G.CONNECT_TIMEOUT_MS <= 30000, 'a sensible time-out: ' + G.CONNECT_TIMEOUT_MS);
ok('connect time-out is finite and sensible');

// retries slow down step by step, to a ceiling (lower while sessions are being kept alive), never faster than the start
let d = G.FIRST_DELAY_MS, prev = 0;
for (let i = 0; i < 20; i++) { assert.ok(d >= prev, 'never faster'); prev = d; d = G.backoff(d, false); }
assert.equal(d, 15000, 'idle: ceiling 15 s');
assert.equal(G.backoff(10000, true), 3000, 'with live sessions: ceiling 3 s');
assert.ok(G.backoff(1000, false) > 1000 && G.backoff(1000, false) < 3000, 'the first steps grow gently');
ok('progressive retry with a ceiling');

// what to do with a refusal of `register`
assert.equal(G.registerError('id_taken', 0), 'regenerate', 'another device holds this number: take a new one');
assert.equal(G.registerError('id_taken', 9), 'show', 'but not for ever');
assert.equal(G.registerError('bad_register', 0), 'regenerate', 'the stored number / key is not valid: one fresh identity');
assert.equal(G.registerError('bad_register', 1), 'show', 'refused again: stop changing identity, tell the person');
assert.equal(G.registerError('rate_limited', 0), 'rate');
for (const c of ['bad_message', 'not_registered', undefined, null, 42]) assert.equal(G.registerError(c, 0), 'ignore', 'unknown: ' + c);
ok('register errors: regenerate once, then show; the rest ignored');

// the reason shown (keys of i18n.js, every one of them must exist there)
assert.equal(G.reasonKey({ stage: 'timeout' }), 'why_timeout');
assert.equal(G.reasonKey({ stage: 'register', code: 'bad_register' }), 'why_bad_register');
assert.equal(G.reasonKey({ stage: 'register', code: 'id_taken' }), 'why_id_taken');
assert.equal(G.reasonKey({ stage: 'register', code: 'rate_limited' }), 'why_rate');
assert.equal(G.reasonKey({ stage: 'register', code: 'weird' }), 'why_server_error');
assert.equal(G.reasonKey({ stage: 'closed', opened: false }), 'why_unreachable');
assert.equal(G.reasonKey({ stage: 'closed', opened: true }), 'why_dropped');
assert.equal(G.reasonKey({}), 'why_unreachable');
const keys = new Set(['timeout', 'bad_register', 'id_taken', 'rate', 'server_error', 'unreachable', 'dropped'].map((k) => 'why_' + k));
const src = (await import('node:fs')).readFileSync(new URL('../../app/ui/i18n.js', import.meta.url), 'utf8');
for (const k of keys) assert.ok(new RegExp('\\b' + k + ':').test(src), 'i18n has ' + k);
assert.ok(/\bconn_try:/.test(src), 'i18n has conn_try');
ok('reasons map to existing Arabic texts');

console.log('linkgate: all passed');
