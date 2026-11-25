// What happens to a live session after a disruptive event? Host = 9222, viewer = 9223 (TEST instances only).
// usage: node scen.mjs <relayWsUrl> event=<name> [direct=1] [at=12] [secs=50]
//   events: none | vflap (viewer socket drops) | hflap (host socket drops) | hreload (host page reloads, e.g. F5)
//           | hdirectoff / vdirectoff (direct mode switched off in settings) | hhang=<ms> (host UI thread busy for that long)
// Never injects real input and never touches the clipboard.
const RELAY = process.argv[2];
const opt = Object.fromEntries(process.argv.slice(3).map((a) => a.split('=')));
const EVENT = opt.event || 'none', AT = Number(opt.at ?? 12), SECS = Number(opt.secs ?? 50);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map(); ws.onmessage = (e) => { const m = JSON.parse(e.data); waits.get(m.id)?.(m); };
  const ev = async (x, timeout = 8000) => { const i = ++id; const r = await Promise.race([new Promise((res) => { waits.set(i, res); ws.send(JSON.stringify({ id: i, method: 'Runtime.evaluate', params: { expression: x, awaitPromise: true, returnByValue: true } })); }), sleep(timeout).then(() => null)]);
    if (!r) return '(no answer)'; if (r.result.exceptionDetails) return 'ERR ' + (r.result.exceptionDetails.exception?.description ?? '').split('\n')[0]; return r.result.result.value; };
  const until = async (x, w, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if ((await ev(x)) === true) return; await sleep(150); } throw new Error('timeout ' + w); };
  return { ev, until };
}
let H = await attach(9222); const V = await attach(9223);
import { execFileSync } from 'node:child_process';
const ps = (cmd) => execFileSync('powershell', ['-NoProfile', '-Command', cmd]).toString().trim();
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; arbitrate = () => false; ${opt.direct ? "S.direct = true; store.set('direct', true);" : ''} store.set('server','${RELAY}'); S.server='${RELAY}'; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server==='${RELAY}'`, 'online');
const id = await H.ev('S.id'), pw = await H.ev('S.pw');
await H.ev(`(() => { S.unattended = true; store.set('unattended', true); store.set('clipsync', false); })()`);   // like an unattended remote PC; persisted so a restart keeps it
await V.ev(`store.set('clipsync', false)`);
await V.ev(`startConnect('${id}')`); await V.until(`document.querySelector('#dlg-password').open`, 'pw');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'first frame');
const hooks = async () => {
  await H.ev(`(() => { if (window.__h) return; window.__h = { prod: 0, in: 0 }; const d = distributeFrame; distributeFrame = function (a, b) { __h.prod++; return d(a, b); }; const o = onRemoteInput; onRemoteInput = function (m, s) { __h.in++; return o(m, s); }; })()`);
};
await hooks();
await V.ev(`(() => { window.__v = { arr: 0 }; const ov = onVideo; onVideo = function (s, b) { __v.arr++; return ov(s, b); };
  const s = [...S.sessions.values()][0]; let n = 0;
  setInterval(() => { const x = [...S.sessions.values()][0]; if (!x) return; sendTo(x, { t: 'ctrl', op: 'refresh' }); if (!window.__noInput) sendTo(x, { t: 'input', k: 'mm', x: (++n % 1000) / 1000, y: 0.5 }); }, 500); })()`);
console.log(`# event=${EVENT} at=${AT}s direct=${opt.direct ? 1 : 0} relay=${RELAY}`);
console.log('sec | viewer: frames/2s route sessions peerDown link ws | host: frames-made/2s inputs/2s route sessions peerDown link ws');
let fired = false;
for (let sec = 2; sec <= SECS; sec += 2) {
  await sleep(2000);
  if (!fired && sec >= AT) {
    fired = true;
    if (EVENT === 'vflap') await V.ev(`S.ws.close()`);
    else if (EVENT === 'hflap') await H.ev(`S.ws.close()`);
    else if (EVENT === 'hreload') H.ev(`location.reload()`, 500);
    else if (EVENT === 'hdirectoff') await H.ev(`applyExperimental(false, S.h264)`);
    else if (EVENT === 'vdirectoff') await V.ev(`applyExperimental(false, S.h264)`);
    else if (EVENT === 'hkill') {
      await V.ev(`window.__noInput = true`);
      // like an update / crash: the host app dies without saying goodbye and comes back a few seconds later with the same identity
      console.log('  ' + execFileSync('powershell', ['-NoProfile', '-File', new URL('./relaunch-host.ps1', import.meta.url).pathname.slice(1), '-Down', String(Number(opt.down ?? 6)), ...(opt.back ? ['-Exe', opt.back] : [])]).toString().trim());
      for (let i = 0; i < 20; i++) { try { H = await attach(9222); break; } catch { await sleep(500); } }
    }
    else if (EVENT === 'hhang') H.ev(`(() => { const t = Date.now(); while (Date.now() - t < ${Number(opt.ms ?? 12000)}) {} })()`, 500);
    console.log(`  -- ${EVENT} fired`);
  }
  const v = await V.ev(`(() => { const s = [...S.sessions.values()][0]; const o = [__v.arr, s?.rtc?.state || (s ? 'relay' : '-'), S.sessions.size, s?.peerDown ?? '-', S.linkDown, S.wsState].join(' '); __v.arr = 0; return o; })()`);
  const h = await H.ev(`(() => { const s = [...S.sessions.values()][0]; const k = window.__h; const o = [k ? k.prod : 'n/a', k ? k.in : 'n/a', s?.rtc?.state || (s ? 'relay' : '-'), S.sessions.size, s?.peerDown ?? '-', S.linkDown, S.wsState].join(' '); if (k) { k.prod = 0; k.in = 0; } return o; })()`, 3000);
  console.log(`${String(sec).padStart(3)} | ${v} | ${h}`);
}
console.log('relay now: ' + await (await fetch(RELAY.replace('wss:', 'https:').replace('ws:', 'http:') + '/health')).text());
await V.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
await H.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
process.exit(0);
