// "Restart the app" from the phone, for real: the built zakilink.exe runs on a Windows runner with its real watcher, and the
// command the page calls for it (app_hard_restart) is invoked through the WebView2 debugging port. Then the process table says
// whether the app came back, with a new pid, started by the watcher, with a watcher still guarding it. Also a plain kill
// (End task) and a second restart, because the watcher has to follow the NEW pid.
//   node restart-app.mjs "<path to zakilink.exe>"        (exit code 0 = all passed; prints the process table when not)
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PORT, sleep, dataDir, procs, apps, watchers, until, diagnostics, evalIn, check, state } from './lib.mjs';

const exe = process.argv[2];
if (!exe || !fs.existsSync(exe)) { console.error('usage: node restart-app.mjs <zakilink.exe>'); process.exit(2); }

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
    else guarded = back.pid;
  }

  // Two copies of the app at once (Windows started one with the user's sign-in, the person opened another one by hand). The one
  // that is NOT the watcher's guest is asked to restart itself: it must come back too, so it needs a watcher of its own.
  {
    const A = guarded;
    console.log(`-- a second copy of the app next to pid ${A}`);
    const second = spawn(exe, [], { detached: true, stdio: 'ignore', env: { ...process.env, ZAKILINK_DEBUG_PORT: '9334', WEBVIEW2_USER_DATA_FOLDER: path.join(os.tmpdir(), 'zl-second-wv2') } });
    second.unref();
    const B = second.pid;
    check(!!(await until(async () => (await evalIn('typeof S !== "undefined" && typeof invoke === "function"', { port: 9334 })) === true, 60000, 1000)), 'the second copy is up');
    await evalIn("window.__TAURI__.core.invoke('watchdog_set', { on: true }).then(() => 1)", { port: 9334 });   // what its page does at start and every 30 s
    await sleep(3000);
    const known = new Set(apps().map((p) => p.pid));
    check(known.has(B) && known.size === 2, 'two copies of the app are running', procs());
    console.log(`-- hard restart of the second copy (pid ${B}); known pids ${[...known]}`);
    await evalIn("window.__TAURI__.core.invoke('app_hard_restart').then(() => 1)", { wait: false, port: 9334 });
    const back = await until(() => apps().find((p) => !known.has(p.pid)), 45000);
    check(!!back, 'a copy of the app that the watcher was not guarding is brought back too', procs());
    diagnostics(back ? 'second copy restart (for the record)' : 'second copy was not restarted');
  }
} catch (e) {
  check(false, 'the test itself failed: ' + e);
  diagnostics('error');
} finally {
  try { await evalIn("window.__TAURI__.core.invoke('watchdog_set', { on: false }).then(() => 1)"); } catch { /* gone */ }
  await sleep(2500);
  spawnSync('taskkill', ['/IM', 'zakilink.exe', '/F', '/T'], { stdio: 'ignore' });
}
console.log(state.failed ? 'RESTART CHECKS FAILED' : 'restart checks passed');
process.exit(state.failed ? 1 : 0);
