// 8-3a against the REAL relay: the pure pre-login host core (app/prelogin, Rust) is driven by this test as its "network": every text message
// the relay sends to the host id goes to the core, every message the core wants to send goes to the relay. A viewer written like the phone
// (challenge -> HMAC -> auth) connects to it. Needs the core's binary: set PRELOGIN_CORE, or it is looked up in app/prelogin/target.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import WebSocket from 'ws';

const here = path.dirname(fileURLToPath(import.meta.url));
const exe = process.platform === 'win32' ? '.exe' : '';
const candidates = [process.env.PRELOGIN_CORE, ...['debug', 'release'].map((p) => path.join(here, '../../app/prelogin/target', p, 'prelogin-core' + exe)),
  ...(process.env.CARGO_TARGET_DIR ? ['debug', 'release'].map((p) => path.join(process.env.CARGO_TARGET_DIR, p, 'prelogin-core' + exe)) : [])].filter(Boolean);
const bin = candidates.find((p) => fs.existsSync(p));
if (!bin) {
  if (process.env.CI) { console.error('FAIL prelogin: the core binary was not built (cargo build --manifest-path app/prelogin/Cargo.toml)'); process.exit(1); }
  console.log('skip prelogin: no core binary (cargo build --manifest-path desklink/app/prelogin/Cargo.toml)');
  process.exit(0);
}

process.env.PORT = '0';
process.env.GRACE_MS = '1500';
process.env.PENDING_MS = '3000';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-pl-'));
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const url = `ws://127.0.0.1:${server.address().port}`;

const HOST_ID = 123456789;
const PASSWORD = 'ABCD2345';
const hostKey = crypto.randomBytes(16).toString('hex');

/* ---- the "network" of the core: relay <-> stdin/stdout lines ---- */
const core = spawn(bin, [], { stdio: ['pipe', 'pipe', 'inherit'] });
const events = [];
let relay;
let outBuf = '';
core.stdout.on('data', (d) => {
  outBuf += d;
  let i;
  while ((i = outBuf.indexOf('\n')) >= 0) {
    const line = outBuf.slice(0, i); outBuf = outBuf.slice(i + 1);
    if (!line.trim()) continue;
    const o = JSON.parse(line);
    for (const m of o.send || []) relay.send(JSON.stringify(m));
    for (const e of o.events || []) events.push(e);
  }
});
const call = (o) => core.stdin.write(JSON.stringify(o) + '\n');
call({ op: 'start', config: { id: HOST_ID, key: hostKey, password: PASSWORD, name: 'LOGIN-SCREEN', max_sessions: 1 } });

relay = new WebSocket(url);
await new Promise((r) => relay.once('open', r));
relay.on('message', (d, bin) => {
  if (bin) return; // pictures are not this step
  call({ op: 'msg', now: Date.now(), nonce: crypto.randomBytes(16).toString('hex'), msg: JSON.parse(d.toString()) });
});
const until = async (f, ms = 3000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const v = f(); if (v) return v; await new Promise((r) => setTimeout(r, 20)); } throw new Error('timeout'); };
call({ op: 'register', fresh: false });
await until(() => events.find((e) => e.ev === 'registered'));

/* ---- a viewer like the phone ---- */
function viewer(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); });
  const key = crypto.randomBytes(16).toString('hex');
  return {
    open: async () => { await new Promise((r) => ws.once('open', r)); ws.send(JSON.stringify({ t: 'register', id, key })); await until(() => inbox.find((m) => m.t === 'registered')); },
    send: (o) => ws.send(JSON.stringify(o)),
    next: async (t, ms = 3000) => { const m = await until(() => { const i = inbox.findIndex((x) => x.t === t); return i >= 0 ? inbox.splice(i, 1)[0] : null; }, ms); return m; },
    close: () => ws.close(),
  };
}
const mac = (pw, nonce) => crypto.createHmac('sha256', pw.replace(/\s+/g, '').toUpperCase()).update(nonce).digest('hex');
async function handshake(v, pw) {
  v.send({ t: 'connect', to: HOST_ID });
  const ch = await v.next('challenge');
  assert.match(ch.nonce, /^[0-9a-f]{32}$/);
  assert.equal(ch.from, HOST_ID);
  v.send({ t: 'auth', to: HOST_ID, mac: mac(pw, ch.nonce) });
}

const results = {};
const check = (name, ok) => { results[name] = ok ? 'pass' : 'FAIL'; if (!ok) process.exitCode = 1; };

try {
  const a = viewer(200000001); await a.open();
  await handshake(a, PASSWORD);
  const acc = await a.next('accept');
  check('prelogin: the right password is accepted through the real relay', acc.from === HOST_ID);
  check('prelogin: accept carries control and no files', acc.perms?.control === true && acc.perms?.files === false);
  check('prelogin: the host announces its name', acc.name === 'LOGIN-SCREEN');

  // the relay now carries session traffic to the host: the core sees `bye`
  a.send({ t: 'bye', to: HOST_ID, reason: 'closed' });
  await until(() => events.find((e) => e.ev === 'ended' && e.from === 200000001));
  check('prelogin: bye from the viewer ends the session in the core', true);

  const b = viewer(200000002); await b.open();
  await handshake(b, 'WRONG123');
  const rj = await b.next('reject');
  check('prelogin: a wrong password is rejected with bad_password', rj.reason === 'bad_password' && rj.from === HOST_ID);

  // five wrong ones in total lock the door (the real viewer would retype)
  for (let i = 0; i < 4; i++) { await handshake(b, 'WRONG123'); await b.next('reject'); }
  b.send({ t: 'connect', to: HOST_ID });
  const lk = await b.next('reject');
  check('prelogin: five wrong passwords lock the door', lk.reason === 'locked');

  const c = viewer(200000003); await c.open();
  c.send({ t: 'connect', to: HOST_ID });
  const lk2 = await c.next('reject');
  check('prelogin: the lock is for everybody', lk2.reason === 'locked');
  a.close(); b.close(); c.close();
} catch (e) {
  console.error('prelogin test error:', e);
  process.exitCode = 1;
} finally {
  core.kill();
  relay.close();
  console.log(JSON.stringify(results, null, 1));
  setTimeout(() => process.exit(process.exitCode || 0), 100);
}
