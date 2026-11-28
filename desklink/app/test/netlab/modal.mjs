// Does the HOST'S native side keep working while its own window is inside Windows' button / title-bar
// tracking loop? That loop is what an injected click on the host's own title bar starts. No real input:
// the press and the release are posted to the TEST window only, the pointer is never moved.
//   node modal.mjs <relay>        (after launch.ps1 -Count 2)
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const RELAY = process.argv[2];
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
if (await V.ev('S.sessions.size') !== 1 || await V.ev('S.server') !== RELAY) {
  for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; store.set('server', ${JSON.stringify(RELAY)}); S.server=${JSON.stringify(RELAY)}; S.reconnectDelay=1000; connectWs(); })()`);
  for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server===${JSON.stringify(RELAY)}`, 'online');
  const hid = await H.ev('S.id'), pw = await H.ev('S.pw');
  await V.ev(`startConnect('${hid}')`);
  await V.until(`document.querySelector('#dlg-password').open`, 'pw');
  await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
  await H.until(`document.querySelector('#dlg-incoming').open`, 'incoming');
  await H.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
}
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'frame', 30000);
const S1 = 'const s=[...S.sessions.values()][0];';
async function alive(label) {
  const before = await V.ev(`(()=>{ ${S1} return s.received; })()`);
  await V.ev(`(()=>{ ${S1} sendTo(s,{t:'ctrl',op:'refresh'}); })()`);
  await sleep(1500);
  const picture = (await V.ev(`(()=>{ ${S1} return s.received; })()`)) > before;
  // the same command the host runs for every mouse event of the viewer (releasing nothing is harmless)
  const input = (await H.ev(`invoke('release_all_input').then(() => 'ok')`, 2500)) === 'ok';
  console.log(`${label.padEnd(26)} picture=${picture} inputCommand=${input ? 'ok' : 'STUCK'}`);
  return picture && input;
}
let w = JSON.parse(win('info', 9222));
if (w.iconic) { win('show', w.hwnd, 'restore'); await sleep(800); w = JSON.parse(win('info', 9222)); }
const base = await alive('before');
let during = true;
for (const [name, hit, pt] of [['minimize button held', 8, w.min], ['title bar held', 2, w.caption]]) {
  if (!pt) { console.log(name + ': point not found'); during = false; continue; }
  win('post', w.hwnd, `${hit},${pt[0]},${pt[1]},down`);
  await sleep(400);
  during = (await alive(name)) && during;
  win('post', w.hwnd, `${hit},${pt[0]},${pt[1]},up`);
  await sleep(1200);
  await alive('  after the release');
  const n = JSON.parse(win('info', 9222));
  if (n.iconic) { win('show', w.hwnd, 'restore'); await sleep(800); }
}
console.log(base && during ? 'MODAL PASSED' : 'MODAL FAILED');
process.exit(base && during ? 0 : 1);
