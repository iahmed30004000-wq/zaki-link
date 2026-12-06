// Hiding this PC's screen from the room (app/ui/blank-gate.js): the host's decisions, and proof that the relay carries the new
// ctrl ops unchanged (no server change needed).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const G = createRequire(import.meta.url)('../../app/ui/blank-gate.js');
const ok = (m) => console.log('ok  ' + m);
const ctl = { control: true, files: false, secure: false };
const T = 1_000_000;
const hmac = (key, msg) => crypto.createHmac('sha256', key).update(msg).digest('hex');

// ---- gate
const on = (o) => G.blankDecision({ on: true, allowed: true, perms: ctl, now: T, lastAt: 0, ...o });
assert.equal(on({}), 'ok');
assert.equal(on({ allowed: false }), 'disabled', 'switched off in Settings: nothing is hidden');
assert.equal(on({ allowed: undefined }), 'disabled', 'an unset value is not a yes');
for (const perms of [{ control: false, files: true, secure: true }, null, undefined, {}]) assert.equal(on({ perms }), 'no_control', 'view-only can never hide the screen: ' + JSON.stringify(perms));
assert.equal(on({ peerDown: true }), 'down');
assert.equal(on({ lastAt: T - 500 }), 'rate');
assert.equal(on({ lastAt: T - G.MIN_GAP_MS - 1 }), 'ok');
ok('blank gate: needs the setting, control and a live link; rate limited');
for (const o of [{ allowed: false }, { perms: null }, { peerDown: true }, { lastAt: T - 1 }]) {
  assert.equal(G.blankDecision({ on: false, allowed: true, perms: ctl, now: T, lastAt: 0, ...o }), 'ok', 'turning it OFF is never refused: ' + JSON.stringify(o));
}
ok('blank gate: turning it off is always accepted');
assert.equal(G.failReason('unsupported'), 'unsupported');
assert.equal(G.failReason(new Error('hotkey')), 'hotkey');
assert.equal(G.failReason('boom'), 'failed');
assert.equal(G.failReason(undefined), 'failed');
ok('blank gate: the Rust error becomes the reason the viewer is told');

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
const host = client(720000001), viewer = client(720000002);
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
viewer.send({ t: 'ctrl', to: host.id, op: 'blank', on: true });
const b = await host.until((m) => m.t === 'ctrl' && m.op === 'blank');
assert.equal(b.on, true); assert.equal(b.from, viewer.id);
host.send({ t: 'ctrl', to: viewer.id, op: 'blank_ok', on: true });
assert.equal((await viewer.until((m) => m.t === 'ctrl' && m.op === 'blank_ok')).on, true);
host.send({ t: 'ctrl', to: viewer.id, op: 'blank_denied', reason: 'disabled' });
assert.equal((await viewer.until((m) => m.t === 'ctrl' && m.op === 'blank_denied')).reason, 'disabled');
host.send({ t: 'ctrl', to: viewer.id, op: 'blank_state', on: false, by: 'local' });
assert.equal((await viewer.until((m) => m.t === 'ctrl' && m.op === 'blank_state')).by, 'local');
ok('relay: ctrl blank / blank_ok / blank_denied / blank_state are forwarded as they are');
host.ws.close(); viewer.ws.close(); server.close();
console.log('blank: all checks passed');
