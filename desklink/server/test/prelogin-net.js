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
  return { p, out, err: () => err, find: (f) => out.find(f), say: (o) => p.stdin.write(JSON.stringify(o) + '\n'), stop: () => { try { p.stdin.write('{"op":"stop"}\n'); } catch {} }, exited: new Promise((r) => p.once('exit', (c) => r(c))) };
}
function viewer(id, key = crypto.randomBytes(16).toString('hex')) {
  const ws = new WebSocket(url);
  const inbox = [];
  const bins = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); else bins.push(Buffer.from(d)); });
  return {
    bins,
    open: async () => { await new Promise((r) => ws.once('open', r)); ws.send(JSON.stringify({ t: 'register', id, key })); await until(() => inbox.find((m) => m.t === 'registered')); },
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

  /* 2b. 8-3d: the bridge. input and "send a picture" go to the service; a picture from the service reaches the viewer */
  const jpg = Buffer.concat([Buffer.from([0xff, 0xd8, 0xff, 0xe0]), crypto.randomBytes(2000), Buffer.from([0xff, 0xd9])]);
  v.send({ t: 'input', to: c1.id, k: 'kd', code: 'KeyA' });
  v.send({ t: 'input', to: c1.id, k: 'mm', x: 0.5, y: 3 });
  v.send({ t: 'ctrl', to: c1.id, op: 'refresh' });
  const kd = await until(() => n1.find((m) => m.op === 'input' && m.ev.k === 'kd'));
  check('bridge: a key from the viewer reaches the service in the closed language, with who sent it', kd.from === 200000001 && kd.ev.code === 'KeyA');
  const mm = await until(() => n1.find((m) => m.op === 'input' && m.ev.k === 'mm'));
  check('bridge: a pointer move is clamped like the page does', mm.ev.x === 0.5 && mm.ev.y === 1);
  await until(() => n1.find((m) => m.op === 'refresh' && m.from === 200000001));
  check('bridge: a refresh request reaches the service', true);
  for (const bad of [{ t: 'ctrl', op: 'sas' }, { t: 'ctrl', op: 'lock' }, { t: 'ctrl', op: 'restart' }, { t: 'input', k: 'kd', code: 'NoSuchKey' }, { t: 'file', op: 'offer' }, { t: 'clip', text: 'x' }]) v.send({ ...bad, to: c1.id });
  await new Promise((r) => setTimeout(r, 400));
  check('bridge: Ctrl+Alt+Del, lock, restart, files, clipboard and junk keys are not forwarded', !n1.out.some((m) => ['sas', 'lock', 'restart', 'file', 'clip'].includes(m.op)) && n1.out.filter((m) => m.op === 'input').length === 2);
  const b64 = jpg.toString('base64');
  n1.say({ op: 'frame', jpeg: b64 });
  const pic = await until(() => v.bins.find((b) => b[4] === 1));
  check('bridge: a picture from the service reaches the accepted viewer as a relay JPEG frame addressed from the PC', pic.readUInt32BE(0) === c1.id && pic.subarray(5).equals(jpg));
  n1.say({ op: 'frame', jpeg: Buffer.from('not a jpeg at all').toString('base64') });
  n1.say({ op: 'frame', jpeg: '!!!' });
  await new Promise((r) => setTimeout(r, 300));
  check('bridge: something that is not a JPEG is never sent to a viewer', v.bins.length === 1 && n1.p.exitCode === null);
  v.send({ t: 'bye', to: c1.id, reason: 'closed' });
  await until(() => n1.find((m) => m.op === 'ended' && m.from === 200000001));
  check('net: and who left', true);
  const nbins = v.bins.length;
  n1.say({ op: 'frame', jpeg: b64 });
  await new Promise((r) => setTimeout(r, 300));
  check('bridge: with nobody accepted a picture goes nowhere', v.bins.length === nbins);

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

  /* 6b. 8-3d: the app of the person who signed in takes the id over (same id + key): the net process steps aside and does NOT fight for it */
  const c3 = cfg({ id: 123456791 });
  const n3 = net(c3);
  await until(() => n3.find((m) => m.op === 'status' && m.state === 'online'));
  const app = viewer(c3.id, c3.key); await app.open();   // the relay closes the older socket with "replaced"
  const off = await until(() => n3.find((m) => m.op === 'status' && m.state === 'offline' && m.code === 'replaced'));
  check('replaced: the service is told the id was taken over by the same PC', off.code === 'replaced');
  check('replaced: and the net process leaves instead of fighting for the id', (await Promise.race([n3.exited, new Promise((r) => setTimeout(() => r('hang'), 5000))])) === 0);
  await new Promise((r) => setTimeout(r, 2500));
  check('replaced: the app keeps its connection (nothing took the id back)', [...wss.clients].some((c) => c.id === c3.id) && [...wss.clients].filter((c) => c.id === c3.id).length === 1);
  app.close();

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
