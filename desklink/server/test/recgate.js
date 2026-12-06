// Recording the session (app/ui/rec-gate.js): the host's decision, and proof that the relay carries `hello.caps.rec` and `ctrl rec` unchanged
// (no server change needed).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const G = createRequire(import.meta.url)('../../app/ui/rec-gate.js');
const ok = (m) => console.log('ok  ' + m);
const hmac = (key, msg) => crypto.createHmac('sha256', key).update(msg).digest('hex');

// ---- gate: a recording needs the owner's switch AND every viewer's banner
const banner = { caps: { rec: true } };
const d = (o) => G.recDecision({ enabled: true, viewers: [banner], h264: false, ...o });
assert.deepEqual(d({}), { record: true, reason: 'ok' });
assert.equal(d({ enabled: false }).reason, 'disabled', 'OFF in Settings: nothing is recorded');
for (const enabled of [undefined, null, 'true', 1]) assert.equal(d({ enabled }).record, false, 'only a real true switches it on: ' + enabled);
assert.equal(d({ viewers: [] }).reason, 'no_viewer');
assert.equal(d({ viewers: undefined }).reason, 'no_viewer');
ok('rec gate: off by default semantics, nobody connected -> nothing');
assert.equal(d({ viewers: [banner, { caps: null }] }).reason, 'unknown_caps', 'a viewer whose hello has not come yet blocks it');
assert.equal(d({ viewers: [banner, null] }).reason, 'unknown_caps');
assert.equal(d({ viewers: [{ caps: { rec: false } }] }).reason, 'legacy_viewer', 'a viewer that does not show the banner blocks it');
assert.equal(d({ viewers: [{ caps: {} }] }).reason, 'legacy_viewer', 'an old app without the flag');
assert.equal(d({ viewers: [{ caps: { rec: 'yes' } }] }).reason, 'legacy_viewer', 'only a real true counts');
assert.equal(d({ viewers: [banner, banner, { caps: { v: 2 } }] }).record, false, 'ONE viewer without the banner is enough to stop it');
assert.equal(d({ viewers: [banner, banner, banner] }).record, true);
ok('rec gate: every connected viewer must have announced the banner');
assert.equal(d({ h264: true }).reason, 'h264', 'H.264 pictures are not recorded: that mode refuses it');
assert.equal(d({ h264: undefined }).record, true);
ok('rec gate: H.264 refused');
assert.equal(G.agoMs(1000, 4000), 3000);
assert.equal(G.agoMs(5000, 4000), 0, 'never negative');
assert.equal(G.agoMs(NaN, 4000), 0);
assert.equal(G.agoMs(0, 1e15), 7 * 24 * 3600 * 1000, 'never absurd');
ok('rec gate: elapsed time sent to a viewer');
assert.deepEqual(G.DEFAULTS, { fps: 2, segmentMin: 10, capMb: 2048 });
assert.deepEqual([G.limits.fps(0), G.limits.fps(99), G.limits.fps('3'), G.limits.fps(''), G.limits.fps(undefined), G.limits.fps(2.6)], [1, 5, 3, 2, 2, 3]);
assert.deepEqual([G.limits.segmentMin(0), G.limits.segmentMin(1000), G.limits.segmentMin(15), G.limits.segmentMin('x')], [1, 60, 15, 10]);
assert.deepEqual([G.limits.capMb(5), G.limits.capMb(1e9), G.limits.capMb(500), G.limits.capMb(null)], [100, 102400, 500, 2048]);
ok('rec gate: the Settings values stay in range; defaults are 2 fps, 10 minutes, 2 GB');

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
const host = client(730000001), viewer = client(730000002);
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
await connect((n) => hmac('ABCD1234', n));
// the viewer announces the banner in its hello; the relay does not whitelist caps keys
viewer.send({ t: 'hello', to: host.id, name: 'Phone', caps: { fa: true, aq: true, rec: true } });
const h = await host.until((m) => m.t === 'hello');
assert.equal(h.caps.rec, true); assert.equal(h.from, viewer.id);
assert.equal(G.recDecision({ enabled: true, viewers: [{ caps: h.caps }], h264: false }).record, true, 'what the relay delivered is enough for the host to record');
// the host's banner message
host.send({ t: 'ctrl', to: viewer.id, op: 'rec', on: true, since: 1234567890, ago: 65000 });
const r = await viewer.until((m) => m.t === 'ctrl' && m.op === 'rec' && m.on === true);
assert.equal(r.since, 1234567890); assert.equal(r.ago, 65000); assert.equal(r.from, host.id);
host.send({ t: 'ctrl', to: viewer.id, op: 'rec', on: false });
assert.equal((await viewer.until((m) => m.t === 'ctrl' && m.op === 'rec' && m.on === false)).from, host.id);
ok('relay: hello.caps.rec and ctrl rec on/off are forwarded as they are');
host.ws.close(); viewer.ws.close(); server.close();
console.log('rec: all checks passed');
