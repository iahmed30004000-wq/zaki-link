// Remote restart + "come back" (app/ui/return-gate.js): the host's decisions, and proof that the relay carries the new ctrl ops
// and the token-based challenge answer unchanged (no server change needed).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const G = createRequire(import.meta.url)('../../app/ui/return-gate.js');
const ok = (m) => console.log('ok  ' + m);
const ctl = { control: true, files: false, secure: false };
const T = 1_000_000;
const hmac = (key, msg) => crypto.createHmac('sha256', key).update(msg).digest('hex');
const TOKEN = 'a'.repeat(64);

// ---- restart gate
assert.equal(G.restartDecision({ allowed: false, perms: ctl, now: T, lastAt: 0 }), 'disabled', 'switched off in Settings: nothing happens');
assert.equal(G.restartDecision({ allowed: undefined, perms: ctl, now: T, lastAt: 0 }), 'disabled', 'an unset value is not a yes');
assert.equal(G.restartDecision({ allowed: true, perms: ctl, now: T, lastAt: 0 }), 'ok');
for (const perms of [{ control: false, files: true, secure: true }, null, undefined, {}]) {
  assert.equal(G.restartDecision({ allowed: true, perms, now: T, lastAt: 0 }), 'no_control', 'a view-only viewer can never restart: ' + JSON.stringify(perms));
}
assert.equal(G.restartDecision({ allowed: true, perms: ctl, now: T, lastAt: 0, peerDown: true }), 'down');
assert.equal(G.restartDecision({ allowed: true, perms: ctl, now: T, lastAt: T - 2000 }), 'rate');
assert.equal(G.restartDecision({ allowed: true, perms: ctl, now: T, lastAt: T - G.MIN_GAP_MS - 1 }), 'ok');
ok('restart gate: needs the setting, control, a live link; rate limited');

// ---- return grant
const rec = G.newRecord({ viewer: 111, perms: { control: true, files: true, secure: true }, token: TOKEN, now: T, windowMin: 10 });
assert.deepEqual(G.returnPerms(rec), { control: true, files: true, secure: false }, 'the secure grant is never part of a return');
assert.equal(rec.until, T + 10 * 60_000);
assert.equal(G.clampWindowMin(0), 1); assert.equal(G.clampWindowMin(9999), G.MAX_WINDOW_MIN); assert.equal(G.clampWindowMin('x'), G.DEFAULT_WINDOW_MIN);
assert.equal(G.touchRecord(rec, T + 5 * 60_000, 10).until, T + 15 * 60_000, 'kept fresh while the session lives');
const mac = hmac(G.macKey(TOKEN), 'nonce-1');
const v = (o) => G.verifyReturn({ rec, from: 111, mac, nonce: 'nonce-1', now: T + 1000, hmac, ...o });
assert.equal(await v({}), 'ok');
assert.equal(await v({ from: 222 }), 'other', 'another viewer number cannot use it');
assert.equal(await v({ now: rec.until + 1 }), 'expired');
assert.equal(await v({ mac: hmac(G.macKey(TOKEN), 'other-nonce') }), 'bad', 'an answer to another challenge is refused (no replay)');
assert.equal(await v({ mac: hmac('ABCD1234', 'nonce-1') }), 'bad', 'the password is not the token');
assert.equal(await v({ rec: null }), 'none');
assert.equal(await v({ rec: { ...rec, token: 'short' } }), 'none', 'a malformed record is not used');
assert.equal(await v({ mac: 42 }), 'bad');
// the phone (mobile/lib/core/return_token.dart) answers with exactly this: the same vector is asserted by mobile/test/return_token_test.dart
assert.equal(hmac(G.macKey('a'.repeat(64)), 'nonce-1'), 'f85c8132f847eab0d811611a6a54a08d8583285e629d4acc9efe8329e08e5422', 'phone and PC agree on the key');
ok('return grant: bound to one viewer, expires, no replay, never grants the secure desktop');

// ---- through the real relay: the new ctrl ops and the token answer pass unchanged
process.env.PORT = '0';
process.env.GRACE_MS = '1500';
process.env.PENDING_MS = '1500';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-'));
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const url = `ws://127.0.0.1:${server.address().port}`;
function client(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); });
  const open = new Promise((r) => ws.once('open', r));
  const send = (o) => ws.send(JSON.stringify(o));
  const until = async (fn, ms = 2000) => { const end = Date.now() + ms; for (;;) { const m = inbox.find(fn); if (m) return m; if (Date.now() > end) throw new Error('timeout'); await new Promise((r) => setTimeout(r, 10)); } };
  return { id, key: crypto.randomBytes(16).toString('hex'), ws, open, send, until, inbox };
}
const host = client(710000001), viewer = client(710000002);
await Promise.all([host.open, viewer.open]);
for (const c of [host, viewer]) c.send({ t: 'register', id: c.id, key: c.key });
await host.until((m) => m.t === 'registered'); await viewer.until((m) => m.t === 'registered');
async function connect(macFor) {
  viewer.send({ t: 'connect', to: host.id });
  await host.until((m) => m.t === 'incoming' && !m.seen && (m.seen = true));
  const nonce = crypto.randomBytes(8).toString('hex');
  host.send({ t: 'challenge', to: viewer.id, nonce });
  const ch = await viewer.until((m) => m.t === 'challenge' && m.nonce === nonce);
  viewer.send({ t: 'auth', to: host.id, mac: macFor(ch.nonce) });
  const a = await host.until((m) => m.t === 'auth' && m.mac === macFor(nonce));
  host.send({ t: 'accept', to: viewer.id, perms: { control: true, files: true } });
  await viewer.until((m) => m.t === 'accept' && !m.seen && (m.seen = true));
  return a;
}
await connect((n) => hmac('ABCD1234', n));
host.send({ t: 'ctrl', to: viewer.id, op: 'return', token: TOKEN, minutes: 15 });
const ret = await viewer.until((m) => m.t === 'ctrl' && m.op === 'return');
assert.equal(ret.token, TOKEN); assert.equal(ret.from, host.id);
viewer.send({ t: 'ctrl', to: host.id, op: 'restart', force: true });
const rs = await host.until((m) => m.t === 'ctrl' && m.op === 'restart');
assert.equal(rs.force, true); assert.equal(rs.from, viewer.id);
host.send({ t: 'ctrl', to: viewer.id, op: 'restart_ok', what: 'pc' });
await viewer.until((m) => m.t === 'ctrl' && m.op === 'restart_ok');
viewer.send({ t: 'ctrl', to: host.id, op: 'restart_app' });
await host.until((m) => m.t === 'ctrl' && m.op === 'restart_app');
ok('relay: ctrl return / restart / restart_ok / restart_app are forwarded as they are');

// the host app restarts: its session is dropped by the relay (a fresh instance); the viewer comes back with the token
host.send({ t: 'bye', to: viewer.id, reason: 'restarted' });
await viewer.until((m) => m.t === 'bye');
const a2 = await connect((n) => hmac(G.macKey(TOKEN), n));
assert.match(a2.mac, /^[0-9a-f]{64}$/);
ok('relay: a second connection answering with the token MAC takes the normal challenge / auth / accept path');
host.ws.close(); viewer.ws.close(); server.close();
console.log('return: all checks passed');
