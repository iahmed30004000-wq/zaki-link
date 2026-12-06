// "Lock this PC when the remote session ends": the pure decision the HOST makes (app/ui/lock-gate.js) when a viewer sends
// { t:'ctrl', op:'lock' }, and proof that the relay carries that message unchanged (no server change needed).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const G = createRequire(import.meta.url)('../../app/ui/lock-gate.js');
const ok = (m) => console.log('ok  ' + m);
const ctl = { control: true, files: false, secure: false };
const T = 1_000_000;

// ---- the host's decision
assert.equal(G.lockDecision({ allowed: false, perms: ctl, now: T, lastAt: 0 }), 'disabled', 'OFF by default on the host: nothing is locked');
assert.equal(G.lockDecision({ allowed: undefined, perms: ctl, now: T, lastAt: 0 }), 'disabled', 'an unset switch is off');
assert.equal(G.lockDecision({ allowed: 'yes', perms: ctl, now: T, lastAt: 0 }), 'disabled', 'only a real true counts');
assert.equal(G.lockDecision({ allowed: true, perms: ctl, now: T, lastAt: 0 }), 'ok');
for (const perms of [{ control: false, files: true, secure: false }, { control: false, secure: true }, null, undefined, {}]) {
  assert.equal(G.lockDecision({ allowed: true, perms, now: T, lastAt: 0 }), 'no_control', 'a view-only viewer can never lock: ' + JSON.stringify(perms));
}
assert.equal(G.lockDecision({ allowed: true, perms: ctl, now: T, lastAt: T - 1000 }), 'rate', 'not twice in a few seconds');
assert.equal(G.lockDecision({ allowed: true, perms: ctl, now: T, lastAt: T - G.MIN_GAP_MS - 1 }), 'ok');
assert.equal(G.lockDecision({ allowed: true, perms: ctl, now: T, lastAt: 0, peerDown: true }), 'down', 'a viewer that dropped cannot lock');
ok('lock gate: off by default, only with control, rate limited');

// ---- through the real relay: viewer -> { t:'ctrl', op:'lock' } -> host (the relay is unchanged)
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
const host = client(700000001), viewer = client(700000002);
await Promise.all([host.open, viewer.open]);
for (const c of [host, viewer]) c.send({ t: 'register', id: c.id, key: c.key });
await host.until((m) => m.t === 'registered'); await viewer.until((m) => m.t === 'registered');
viewer.send({ t: 'connect', to: host.id });
await host.until((m) => m.t === 'incoming');
host.send({ t: 'challenge', to: viewer.id, nonce: 'n1' });
await viewer.until((m) => m.t === 'challenge');
viewer.send({ t: 'auth', to: host.id, mac: 'x' });
await host.until((m) => m.t === 'auth');
host.send({ t: 'accept', to: viewer.id, perms: { control: true } });
await viewer.until((m) => m.t === 'accept');
viewer.send({ t: 'ctrl', to: host.id, op: 'lock' });
const got = await host.until((m) => m.t === 'ctrl' && m.op === 'lock');
assert.equal(got.from, viewer.id);
viewer.send({ t: 'bye', to: host.id, reason: 'closed' });
await host.until((m) => m.t === 'bye');
assert.ok(host.inbox.findIndex((m) => m.op === 'lock') < host.inbox.findIndex((m) => m.t === 'bye'), 'the lock request arrives BEFORE the bye');
ok('relay: ctrl lock is forwarded as is, ahead of the bye');
host.ws.close(); viewer.ws.close(); server.close();
console.log('lock: all checks passed');
