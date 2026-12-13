// 8-3b against the REAL relay: the real net process (app/prelogin `zakilink-net --stdio`, the same code the service launches as LocalService)
// connects, registers, answers a phone-like viewer, reports to its "service" (stdout) in the closed language, reconnects when cut, and
// refuses what it must refuse. Needs the binary: set PRELOGIN_NET, or it is looked up in app/prelogin/target (or CARGO_TARGET_DIR).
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
const candidates = [process.env.PRELOGIN_NET, ...['debug', 'release'].map((p) => path.join(here, '../../app/prelogin/target', p, 'zakilink-net' + exe)),
  ...(process.env.CARGO_TARGET_DIR ? ['debug', 'release'].map((p) => path.join(process.env.CARGO_TARGET_DIR, p, 'zakilink-net' + exe)) : [])].filter(Boolean);
const bin = candidates.find((p) => fs.existsSync(p));
if (!bin) {
  if (process.env.CI) { console.error('FAIL prelogin-net: the net binary was not built (cargo build --manifest-path app/prelogin/Cargo.toml)'); process.exit(1); }
  console.log('skip prelogin-net: no zakilink-net binary (cargo build --manifest-path desklink/app/prelogin/Cargo.toml)');
  process.exit(0);
}

process.env.PORT = '0';
process.env.GRACE_MS = '1500';
process.env.PENDING_MS = '3000';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-pn-'));
const { server, wss } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const port = server.address().port;
const url = `ws://127.0.0.1:${port}`;

const until = async (f, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const v = f(); if (v) return v; await new Promise((r) => setTimeout(r, 20)); } throw new Error('timeout'); };
const results = {};
const check = (name, ok) => { results[name] = ok ? 'pass' : 'FAIL'; if (!ok) process.exitCode = 1; };

function net(start, { raw } = {}) {
  const p = spawn(bin, ['--stdio'], { stdio: ['pipe', 'pipe', 'pipe'] });
  const out = [];
  let buf = '';
  p.stdout.on('data', (d) => { buf += d; let i; while ((i = buf.indexOf('\n')) >= 0) { const l = buf.slice(0, i); buf = buf.slice(i + 1); if (l.trim()) out.push(JSON.parse(l)); } });
  let err = ''; p.stderr.on('data', (d) => { err += d; });
  p.stdin.write((raw ?? JSON.stringify(start)) + '\n');
  return { p, out, err: () => err, find: (f) => out.find(f), stop: () => { try { p.stdin.write('{"op":"stop"}\n'); } catch {} }, exited: new Promise((r) => p.once('exit', (c) => r(c))) };
}
function viewer(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); });
  return {
    open: async () => { await new Promise((r) => ws.once('open', r)); ws.send(JSON.stringify({ t: 'register', id, key: crypto.randomBytes(16).toString('hex') })); await until(() => inbox.find((m) => m.t === 'registered')); },
    send: (o) => ws.send(JSON.stringify(o)),
    next: (t) => until(() => { const i = inbox.findIndex((x) => x.t === t); return i >= 0 ? inbox.splice(i, 1)[0] : null; }),
    close: () => ws.close(),
  };
}
const mac = (pw, nonce) => crypto.createHmac('sha256', pw.replace(/\s+/g, '').toUpperCase()).update(nonce).digest('hex');
const cfg = (over = {}) => ({ op: 'start', relay: url, id: 123456789, key: crypto.randomBytes(16).toString('hex'), password: 'ABCD2345', name: 'LOGIN-SCREEN', max_sessions: 1, ...over });

try {
  /* 1. connects and goes online, tells the service */
  const c1 = cfg();
  const n1 = net(c1);
  await until(() => n1.find((m) => m.op === 'status' && m.state === 'online'));
  check('net: connects to the relay and reports online to the service', true);
  check('net: it said connecting first', n1.out.findIndex((m) => m.state === 'connecting') < n1.out.findIndex((m) => m.state === 'online'));

  /* 2. a phone-like viewer gets in, and the service is told who */
  const v = viewer(200000001); await v.open();
  v.send({ t: 'connect', to: c1.id });
  const ch = await v.next('challenge');
  v.send({ t: 'auth', to: c1.id, mac: mac('abcd 2345', ch.nonce) });
  const acc = await v.next('accept');
  check('net: the viewer is accepted through the real relay, control only', acc.perms.control === true && acc.perms.files === false && acc.name === 'LOGIN-SCREEN');
  await until(() => n1.find((m) => m.op === 'accepted' && m.from === 200000001));
  check('net: the service is told who was accepted', true);
  v.send({ t: 'bye', to: c1.id, reason: 'closed' });
  await until(() => n1.find((m) => m.op === 'ended' && m.from === 200000001));
  check('net: and who left', true);

  /* 3. wrong password */
  v.send({ t: 'connect', to: c1.id });
  const ch2 = await v.next('challenge');
  v.send({ t: 'auth', to: c1.id, mac: mac('WRONG123', ch2.nonce) });
  const rj = await v.next('reject');
  check('net: a wrong password is rejected', rj.reason === 'bad_password');
  check('net: the service never sees the password or key in any line', !JSON.stringify(n1.out).includes('ABCD2345') && !JSON.stringify(n1.out).includes(c1.key) && !n1.err().includes('ABCD2345') && !n1.err().includes(c1.key));

  /* 4. the link is cut: it comes back by itself */
  const before = n1.out.filter((m) => m.state === 'online').length;
  for (const c of wss.clients) if (c !== undefined && c.id === c1.id) c.terminate();
  await until(() => n1.out.filter((m) => m.state === 'online').length > before, 15000);
  check('net: when the link is cut it reconnects and is online again', true);

  /* 5. stop ends the process */
  n1.stop();
  check('net: stop from the service ends it', (await Promise.race([n1.exited, new Promise((r) => setTimeout(() => r('hang'), 5000))])) === 0);
  v.close();

  /* 6. the id belongs to another key: refused, and it does not hammer the relay */
  const sq = viewer(123456790); await sq.open();   // takes id 123456790 with its own key
  const n2 = net(cfg({ id: 123456790 }));
  const rf = await until(() => n2.find((m) => m.op === 'status' && m.state === 'refused'));
  check('net: an id owned by another key is refused (id_taken) and reported', rf.code === 'id_taken');
  check('net: and it stops trying', (await Promise.race([n2.exited, new Promise((r) => setTimeout(() => r('hang'), 5000))])) !== 'hang');
  sq.close();

  /* 7. what it must refuse to start with */
  for (const [name, over] of [['an http address', { relay: 'http://127.0.0.1:1' }], ['ws:// to a non-loopback host', { relay: 'ws://relay.example.test' }], ['a short password', { password: 'ABC' }], ['files in the config', { perms: { control: true, files: true, secure: false } }]]) {
    const n = net(cfg(over));
    const code = await Promise.race([n.exited, new Promise((r) => setTimeout(() => r('hang'), 5000))]);
    check(`net: refuses to start with ${name}`, code !== 'hang' && code !== 0 && !n.find((m) => m.state === 'online'));
  }
  const nj = net(null, { raw: 'this is not json' });
  check('net: refuses a first line that is not the closed start message', (await Promise.race([nj.exited, new Promise((r) => setTimeout(() => r('hang'), 5000))])) !== 'hang');
} catch (e) {
  console.error('prelogin-net test error:', e);
  process.exitCode = 1;
} finally {
  console.log(JSON.stringify(results, null, 1));
  setTimeout(() => process.exit(process.exitCode || 0), 100);
}
