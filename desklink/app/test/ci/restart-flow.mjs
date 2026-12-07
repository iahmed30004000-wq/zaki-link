// «Restart the app» from the phone, the whole way, with the REAL app: zakilink.exe (its page, its Rust commands, its DPAPI,
// its watcher) against the REAL relay, with a stand-in phone speaking the relay protocol. The phone asks for the restart,
// the app ends and comes back, and the phone walks back in with the one-time token it was given.
//   node restart-flow.mjs "<path to zakilink.exe>" "<path to desklink/server/server.js>"
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PORT, sleep, dataDir, procs, apps, watchers, until, diagnostics, evalIn, check, state } from './lib.mjs';

const [exe, serverJs] = process.argv.slice(2);
if (!exe || !serverJs || !fs.existsSync(exe) || !fs.existsSync(serverJs)) { console.error('usage: node restart-flow.mjs <zakilink.exe> <server.js>'); process.exit(2); }
const RELAY = 18474, HOST_ID = 111111111, PHONE_ID = 444444444, PW = 'TESTPW12';

const relay = spawn(process.execPath, [serverJs], { env: { ...process.env, PORT: String(RELAY), HOST: '127.0.0.1', DATA_DIR: fs.mkdtempSync(path.join(os.tmpdir(), 'zl-relay-')) }, stdio: 'ignore' });
const mac = (k, nonce) => crypto.createHmac('sha256', k).update(nonce).digest('hex');

// a stand-in for the Android app: just the relay protocol
async function phone() {
  const ws = new WebSocket(`ws://127.0.0.1:${RELAY}`);
  const inbox = [];
  ws.onmessage = (e) => { if (typeof e.data === 'string') inbox.push(JSON.parse(e.data)); };
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = () => j(new Error('relay down')); });
  const send = (o) => ws.send(JSON.stringify(o));
  const take = async (pred, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const i = inbox.findIndex(pred); if (i >= 0) return inbox.splice(i, 1)[0]; await sleep(30); } return null; };
  send({ t: 'register', id: PHONE_ID, key: 'p'.repeat(32) });
  await take((m) => m.t === 'registered');
  const connect = async (secret) => {   // secret = the password, or 'RT:<token>' for a returning phone
    send({ t: 'connect', to: HOST_ID });
    const first = await take((m) => m.t === 'challenge' || m.t === 'offline' || m.t === 'error' || m.t === 'reject', 6000);
    if (!first) return { error: 'no answer' };
    if (first.t !== 'challenge') return { error: first.t };
    send({ t: 'auth', to: HOST_ID, mac: mac(secret, first.nonce) });
    return (await take((m) => m.t === 'accept' || m.t === 'reject' || m.t === 'bye', 8000)) ?? { error: 'no accept' };
  };
  return { ws, send, take, connect, inbox };
}

fs.rmSync(dataDir, { recursive: true, force: true });
let p;
try {
  spawn(exe, [], { detached: true, stdio: 'ignore', env: { ...process.env, ZAKILINK_DEBUG_PORT: String(PORT) } }).unref();
  check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && typeof invoke === "function"')) === true, 60000, 1000)), 'the real app is up');
  // point it at the local relay, give it an identity and the password, unattended (so nobody has to click Accept), then let it start again
  await evalIn(`(() => { const set = (k, v) => localStorage.setItem('dl.' + k, JSON.stringify(v)); set('id', ${HOST_ID}); set('key', ${JSON.stringify('h'.repeat(32))}); set('pw', ${JSON.stringify(PW)}); set('server', 'ws://127.0.0.1:${RELAY}'); set('unattended', true); set('rotate', false); set('autostart_decided', true); location.reload(); return 1; })()`);
  check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && S.online === true')) === true, 40000, 1000)), 'the app is online at the local relay');
  check(!!(await until(() => watchers().length === 1, 30000)), 'its watcher is running', procs());
  const before = apps()[0]?.pid;

  p = await phone();
  const acc = await p.connect(PW);
  check(acc.t === 'accept' && acc.perms?.control === true, 'the phone is accepted with control', acc);
  const ret = await p.take((m) => m.t === 'ctrl' && m.op === 'return');
  check(!!ret && /^[0-9a-f]{64}$/.test(ret.token), 'the app hands the phone a one-time token', ret);

  p.send({ t: 'ctrl', to: HOST_ID, op: 'restart_app' });
  const ok = await p.take((m) => m.t === 'ctrl' && (m.op === 'restart_ok' || m.op === 'restart_denied' || m.op === 'restart_failed'), 8000);
  check(ok?.op === 'restart_ok' && ok.what === 'app', 'the app confirms the restart', ok);
  const tok = (await p.take((m) => m.t === 'ctrl' && m.op === 'return', 1500)) ?? ret;   // the token refreshed for this restart (sent before restart_ok)
  const back = await until(() => apps().find((a) => a.pid !== before), 60000);
  check(!!back, 'a NEW app process is running after the restart (old pid ' + before + ')', procs());
  if (!back) diagnostics('app did not come back');

  // the phone walks back in with the token, retrying like the real one does while the app is still starting
  let again = { error: 'not tried' };
  const t0 = Date.now();
  while (Date.now() - t0 < 90000) {
    again = await p.connect('RT:' + tok.token).catch((e) => ({ error: String(e) }));
    if (again.t === 'accept') break;
    await sleep(2000);
  }
  check(again.t === 'accept' && again.perms?.control === true, 'the phone is back in with the token, with control', again);
  check(watchers().length === 1, 'one watcher is guarding the new app', procs());
  if (again.t !== 'accept') diagnostics('the phone could not come back');
} catch (e) {
  check(false, 'the test itself failed: ' + e);
  diagnostics('error');
} finally {
  try { p?.ws.close(); } catch { /* gone */ }
  try { await evalIn("window.__TAURI__.core.invoke('watchdog_set', { on: false }).then(() => 1)"); } catch { /* gone */ }
  await sleep(2000);
  spawnSync('taskkill', ['/IM', 'zakilink.exe', '/F', '/T'], { stdio: 'ignore' });
  try { relay.kill(); } catch { /* gone */ }
}
console.log(state.failed ? 'RESTART FLOW FAILED' : 'restart flow passed');
process.exit(state.failed ? 1 : 0);
