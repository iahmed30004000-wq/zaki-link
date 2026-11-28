// A viewer clicks on the HOST'S OWN Zaki Link window (minimize, title-bar drag, a button inside it) and the
// session must stay alive. REAL input is injected: the pointer moves for a few seconds. Clicks are only sent
// when the top window under the point belongs to the test host, and only after the PC has been idle.
//   node selfclick.mjs <relay> [idle=20]
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const RELAY = process.argv[2];
const IDLE = Number((process.argv.find((a) => a.startsWith('idle=')) ?? 'idle=20').slice(5));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const PS = fileURLToPath(new URL('./win.ps1', import.meta.url));
const win = (...a) => execFileSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', PS, ...a.map(String)], { encoding: 'utf8' }).trim();
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map();
  ws.onmessage = (e) => { const m = JSON.parse(e.data); waits.get(m.id)?.(m); };
  const call = (method, params = {}) => new Promise((res) => { const i = ++id; waits.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
  const ev = async (expr, ms = 15000) => { const r = await Promise.race([call('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true }), sleep(ms).then(() => null)]);
    if (!r) return 'TIMEOUT'; if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; };
  const until = async (expr, what, ms = 20000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await ev(expr) === true) return; await sleep(150); } throw new Error('timeout waiting for: ' + what); };
  return { ev, until };
}
const H = await attach(9222), V = await attach(9223);
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; store.set('server', ${JSON.stringify(RELAY)}); S.server=${JSON.stringify(RELAY)}; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server===${JSON.stringify(RELAY)}`, 'online');
await H.ev(`window.__ev = []; const o = onRemoteInput; onRemoteInput = (m, s) => { if (m.k !== 'mm') window.__ev.push(m.k); return o(m, s); };`);
const hid = await H.ev('S.id'), pw = await H.ev('S.pw');
await V.ev(`startConnect('${hid}')`);
await V.until(`document.querySelector('#dlg-password').open`, 'pw');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await H.until(`document.querySelector('#dlg-incoming').open`, 'incoming');
await H.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'frame', 30000);

const vwin = JSON.parse(win('info', 9223)); win('show', vwin.hwnd, 'min');
const mon = await H.ev(`invoke('list_monitors').then((l) => l.find((m) => m.primary) || l[0])`);
const S1 = 'const s=[...S.sessions.values()][0];';
const send = (o) => V.ev(`(()=>{ ${S1} s.sendIn(${JSON.stringify(o)}); })()`);
const norm = ([x, y]) => ({ x: (x - mon.x) / (mon.width - 1), y: (y - mon.y) / (mon.height - 1) });
// does a freshly requested picture still reach the viewer, and does the host's native side still answer?
async function alive() {
  const before = await V.ev(`(()=>{ ${S1} return s.received; })()`);
  await V.ev(`(()=>{ ${S1} sendTo(s,{t:'ctrl',op:'refresh'}); })()`);
  await sleep(1500);
  const after = await V.ev(`(()=>{ ${S1} return s.received; })()`);
  const native = await H.ev(`invoke('capture_status').then(() => 'ok')`, 2000);
  return { picture: after > before, native };
}
const waited = Date.now();
while (Number(win('idle')) < IDLE) { if (Date.now() - waited > 240000) { console.log('the PC never became idle: nothing clicked'); process.exit(2); } await sleep(2000); }
const home = win('cursor').split(' ');
let failed = false;
const ONLY = (process.argv.find((a) => a.startsWith('only=')) ?? 'only=').slice(5);   // part of a scene's name
async function scene(name, pick, expect, { drag = 0, twice = false } = {}) {
  if (!name.includes(ONLY)) return;
  let w = JSON.parse(win('info', 9222));
  if (w.iconic || w.zoomed) { win('show', w.hwnd, 'restore'); await sleep(800); }
  win('show', w.hwnd, 'top'); await sleep(800);
  w = JSON.parse(win('info', 9222));
  for (let n = 0; n < 3 && !pick(w); n++) { await sleep(1000); w = JSON.parse(win('info', 9222)); }   // still animating
  const p = pick(w);
  if (!p) { console.log(`${name}: no target point found`); failed = true; return; }
  if (Number(win('at', p[0], p[1])) !== w.pid) { console.log(`${name}: another window covers the point, not clicking`); failed = true; return; }
  await H.ev('__ev.length = 0');
  const t0 = Date.now();
  await send({ k: 'mm', ...norm(p) }); await sleep(120);
  await send({ k: 'md', b: 0 }); await sleep(150);
  for (let i = 1; drag && i <= 5; i++) { await send({ k: 'mm', ...norm([p[0] + (drag * i) / 5, p[1]]) }); await sleep(80); }
  await send({ k: 'mu', b: 0 });
  if (twice) { await sleep(90); await send({ k: 'md', b: 0 }); await sleep(90); await send({ k: 'mu', b: 0 }); }
  await sleep(1200);
  const a = await alive();
  const now = JSON.parse(win('info', 9222));
  const got = await H.ev('__ev.join()', 2000);
  const ok = a.picture && a.native === 'ok';
  const state = { minimized: now.iconic, maximized: now.zoomed, moved: now.iconic || now.zoomed ? 0 : now.rect[0] - w.rect[0] };
  const asked = expect(state);
  if (!asked) failed = true;
  console.log(`${name.padEnd(22)} ${ok ? 'alive ' : 'FROZEN'} ${asked ? 'done    ' : 'NOT DONE'} picture=${a.picture} native=${a.native} hostGot=[${got}] ${JSON.stringify(state)} (${Date.now() - t0}ms)`);
  if (!ok) {
    failed = true;
    win('up'); await sleep(1500);
    console.log(`${''.padEnd(22)} after releasing the button from outside: ${JSON.stringify(await alive())}`);
  }
}
try {
  const still = (s) => !s.minimized && !s.maximized && s.moved === 0;
  await scene('inside the window', (w) => [Math.round((w.rect[0] + w.rect[2]) / 2), w.rect[3] - 30], still);
  await scene('title bar click', (w) => w.caption, still);
  await scene('title bar drag', (w) => w.caption, (s) => Math.abs(s.moved - 120) <= 3, { drag: 120 });
  await scene('title bar double click', (w) => w.caption, (s) => s.maximized, { twice: true });
  await scene('maximize button', (w) => w.max, (s) => s.maximized);
  await scene('minimize button', (w) => w.min, (s) => s.minimized);
  await scene('close button', (w) => w.close, (s) => s.minimized);
} finally {
  win('up'); win('cursor', home[0], home[1]);
  await V.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`, 3000);
}
console.log(failed ? 'SELF-CLICK FAILED' : 'SELF-CLICK PASSED');
process.exit(failed ? 1 : 0);
