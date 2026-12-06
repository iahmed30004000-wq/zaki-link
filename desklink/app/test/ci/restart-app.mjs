// "Restart the app" from the phone, for real: the built zakilink.exe runs on a Windows runner with its real watcher, and the
// command the page calls for it (app_hard_restart) is invoked through the WebView2 debugging port. Then the process table says
// whether the app came back, with a new pid, started by the watcher, with a watcher still guarding it. Also a plain kill
// (End task) and a second restart, because the watcher has to follow the NEW pid.
//   node restart-app.mjs "<path to zakilink.exe>"        (exit code 0 = all passed; prints the process table when not)
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const exe = process.argv[2];
if (!exe || !fs.existsSync(exe)) { console.error('usage: node restart-app.mjs <zakilink.exe>'); process.exit(2); }
const PORT = 9333;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const dataDir = path.join(process.env.LOCALAPPDATA || os.tmpdir(), 'ZakiLink');
let failed = false;
const check = (ok, what, detail) => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`); if (!ok) { failed = true; if (detail !== undefined) console.log('     ' + JSON.stringify(detail)); } return ok; };

function procs() {
  const r = spawnSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process -Filter \"Name='zakilink.exe'\" | Select-Object ProcessId,ParentProcessId,CommandLine | ConvertTo-Json -Compress"], { encoding: 'utf8' });
  const t = (r.stdout || '').trim();
  if (!t) return [];
  const j = JSON.parse(t);
  return (Array.isArray(j) ? j : [j]).map((p) => ({ pid: p.ProcessId, parent: p.ParentProcessId, cmd: p.CommandLine || '' }));
}
const apps = () => procs().filter((p) => !p.cmd.includes('--watchdog'));
const watchers = () => procs().filter((p) => p.cmd.includes('--watchdog'));
async function until(fn, ms, step = 500) { const t0 = Date.now(); while (Date.now() - t0 < ms) { try { const v = await fn(); if (v) return v; } catch { /* not yet */ } await sleep(step); } return null; }
function diagnostics(title) {
  console.log(`---- ${title}: processes`);
  console.log(JSON.stringify(procs(), null, 1));
  for (const f of ['audit.log']) { try { console.log(`---- ${f} (tail)`); console.log(fs.readFileSync(path.join(dataDir, f), 'utf8').split('\n').slice(-25).join('\n')); } catch (e) { console.log('(no ' + f + ')'); } }
  try { console.log('---- watchdog dir'); for (const f of fs.readdirSync(path.join(dataDir, 'watchdog'))) console.log(f, JSON.stringify(fs.readFileSync(path.join(dataDir, 'watchdog', f), 'utf8').slice(0, 60))); } catch { console.log('(no watchdog dir)'); }
}

async function page() {
  const list = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
  return list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
}
async function evalIn(expr, { wait = true } = {}) {
  const t = await page();
  if (!t) throw new Error('no page');
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error('ws')); });
  const out = new Promise((res) => { ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id === 1) res(m); }; ws.onclose = () => res(null); });
  ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: expr, returnByValue: true, awaitPromise: wait } }));
  const m = wait ? await Promise.race([out, sleep(8000).then(() => null)]) : (await sleep(300), null);
  try { ws.close(); } catch { /* gone */ }
  return m?.result?.result?.value;
}

// ---- start the app the way a person (or Windows) does, with the page's debugging port open (a debug build: only those honour ZAKILINK_DEBUG_PORT)
fs.rmSync(dataDir, { recursive: true, force: true });
const child = spawn(exe, [], { detached: true, stdio: 'ignore', env: { ...process.env, ZAKILINK_DEBUG_PORT: String(PORT) } });
child.unref();
try {
  check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && typeof invoke === "function"')) === true, 60000, 1000)), 'the app is up and its page is reachable');
  const w0 = await until(() => watchers().length === 1 && watchers(), 30000);
  check(!!w0, 'one watcher was started by the app', watchers());
  const a0 = apps();
  check(a0.length === 1, 'one app process', a0);
  let guarded = a0[0]?.pid;

  // round 1: the command the phone's «restart the app» ends in
  for (const round of [1, 2]) {
    const old = guarded;
    console.log(`-- hard restart #${round}: the app (pid ${old}) is asked to end itself and be restarted by the watcher`);
    await evalIn("window.__TAURI__.core.invoke('app_hard_restart').then(() => 1)", { wait: false });
    const back = await until(() => apps().find((p) => p.pid !== old), 45000);
    check(!!back, `hard restart #${round}: a NEW app process is running (old pid ${old} gone)`, apps());
    if (!back) { diagnostics(`restart #${round} failed`); break; }
    check(!apps().some((p) => p.pid === old), `hard restart #${round}: the old process is gone`);
    check(back.cmd.includes('--autostart'), `hard restart #${round}: started by the watcher (quiet start)`, back.cmd);
    check(watchers().length === 1, `hard restart #${round}: exactly one watcher`, watchers());
    guarded = back.pid;
    check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && document.readyState === "complete"')) === true, 60000, 1000)), `hard restart #${round}: the new app's page answers`);
    await sleep(8000);   // the page asks for a watcher again / beats: the guard must still be on
    check(watchers().length === 1 && apps().length === 1, `hard restart #${round}: still one app and one watcher after 8 s`, procs());
  }

  // End task: the plain kill
  {
    const old = guarded;
    console.log(`-- End task on pid ${old}`);
    spawnSync('taskkill', ['/PID', String(old), '/F'], { stdio: 'ignore' });
    const back = await until(() => apps().find((p) => p.pid !== old), 45000);
    check(!!back, 'End task: the watcher starts the app again', apps());
    if (back) guarded = back.pid; else diagnostics('End task failed');
  }

  // After an update: the app asks the watcher to stay out of the way (the installer is about to close it), the installer closes it,
  // the installer starts the NEW app. Then «restart the app» from the phone must work for the new app: the old pause marker (made
  // for the old process, 15 minutes long) must not make the watcher believe that this exit is an update too.
  {
    const old = guarded;
    console.log(`-- an update: pause for pid ${old}, the installer closes it, the installer starts the new app`);
    await evalIn("window.__TAURI__.core.invoke('watchdog_pause', { minutes: 15 }).then(() => 1)");
    spawnSync('taskkill', ['/PID', String(old), '/F'], { stdio: 'ignore' });
    check(!!(await until(() => watchers().length === 0 && apps().length === 0, 30000)), 'update: the watcher stood down (nobody brought the old app back)', procs());
    await sleep(3000);
    spawn(exe, ['--autostart'], { detached: true, stdio: 'ignore', env: { ...process.env, ZAKILINK_DEBUG_PORT: String(PORT) } }).unref();   // what the installer does
    check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && typeof invoke === "function"')) === true, 60000, 1000)), 'update: the new app is up');
    check(!!(await until(() => watchers().length === 1, 30000)), 'update: the new app has a watcher', procs());
    guarded = apps()[0]?.pid;
    const fresh = guarded;
    console.log(`-- hard restart of the NEW app (pid ${fresh}) right after the update`);
    await evalIn("window.__TAURI__.core.invoke('app_hard_restart').then(() => 1)", { wait: false });
    const back = await until(() => apps().find((p) => p.pid !== fresh), 45000);
    check(!!back, 'after an update: «restart the app» brings the app back', procs());
    if (!back) diagnostics('restart after the update failed');
  }
} catch (e) {
  check(false, 'the test itself failed: ' + e);
  diagnostics('error');
} finally {
  try { await evalIn("window.__TAURI__.core.invoke('watchdog_set', { on: false }).then(() => 1)"); } catch { /* gone */ }
  await sleep(2500);
  spawnSync('taskkill', ['/IM', 'zakilink.exe', '/F', '/T'], { stdio: 'ignore' });
}
console.log(failed ? 'RESTART CHECKS FAILED' : 'restart checks passed');
process.exit(failed ? 1 : 0);
