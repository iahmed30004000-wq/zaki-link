// Measures a real session between two TEST instances (host 9222, viewer 9223): frame latency, input latency,
// send backlog, drops. Never injects real input (arbitrate is stubbed) and never touches the clipboard.
// usage: node probe.mjs <relayWsUrl> key=value ...
//   secs=60 refresh=8 (forced frames/s, 0 = natural changes only) input=5 quality=speed|balanced|quality
//   minimize=<sec> (minimize the host window at that second)  restore=<sec>
//   blobV=<sec> / blobH=<sec> (send one 1.5 MB clipboard-image-sized message from viewer / host at that second)
//   direct=1 (turn the direct mode on, on both)   label=text
import { execFileSync } from 'node:child_process';
const RELAY = process.argv[2];
const opt = Object.fromEntries(process.argv.slice(3).map((a) => a.split('=')));
const N = (k, d) => (opt[k] === undefined ? d : Number(opt[k]));
const SECS = N('secs', 60), REFRESH = N('refresh', 8), INPUT = N('input', 5), QUALITY = opt.quality || 'speed';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map(); ws.onmessage = (e) => { const m = JSON.parse(e.data); waits.get(m.id)?.(m); };
  const ev = async (x) => { const i = ++id; const r = await new Promise((res) => { waits.set(i, res); ws.send(JSON.stringify({ id: i, method: 'Runtime.evaluate', params: { expression: x, awaitPromise: true, returnByValue: true } })); });
    if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description ?? JSON.stringify(r.result.exceptionDetails)); return r.result.result.value; };
  const until = async (x, w, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await ev(x)) return; await sleep(150); } throw new Error('timeout ' + w); };
  return { ev, until };
}
const ps = (cmd) => execFileSync('powershell', ['-NoProfile', '-Command', cmd]).toString().trim();
const hostWindow = (cmd) => ps(`$c = Get-NetTCPConnection -LocalPort 9222 -State Listen | Select-Object -First 1; $a = (Get-CimInstance Win32_Process -Filter "ProcessId=$($c.OwningProcess)").ParentProcessId; $h = (Get-Process -Id $a).MainWindowHandle; Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int c);'; [W.U]::ShowWindowAsync($h, ${cmd})`);

const H = await attach(9222), V = await attach(9223);
const HRELAY = opt.hostRelay || RELAY;   // hostRelay=ws://127.0.0.1:<slowlink port> gives only the host a bad line
for (const [x, r] of [[H, HRELAY], [V, RELAY]]) await x.ev(`(()=>{ S.clipSync=false; arbitrate = () => false; ${opt.direct ? 'S.direct = true;' : ''} store.set('server','${r}'); S.server='${r}'; S.reconnectDelay=1000; connectWs(); })()`);
for (const [x, r] of [[H, HRELAY], [V, RELAY]]) await x.until(`S.wsState==='on' && S.server==='${r}'`, 'online');
const id = await H.ev('S.id'), pw = await H.ev('S.pw');
await V.ev(`startConnect('${id}')`); await V.until(`document.querySelector('#dlg-password').open`, 'pw');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await H.until(`document.querySelector('#dlg-incoming').open`, 'in'); await H.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'first frame');
await V.ev(`(()=>{ const sel=document.querySelector('#quality'); sel.value='${QUALITY}'; sel.dispatchEvent(new Event('change')); })()`);
await sleep(2000);

await H.ev(`(() => {
  window.__P = { sends: [], prod: 0, bufMax: 0, inputs: [], sentBytes: 0, blobDone: null };
  const dist = distributeFrame;
  distributeFrame = function (ab, secure) { __P.prod++; return dist(ab, secure); };
  const send0 = WebSocket.prototype.send;
  WebSocket.prototype.send = function (d) {
    if (typeof d !== 'string') { const u = d instanceof ArrayBuffer ? new Uint8Array(d, 0, 6) : new Uint8Array(d.buffer, d.byteOffset, 6); __P.sentBytes += d.byteLength; if (u[4] === 1 || u[4] === 5) __P.sends.push([Date.now(), d.byteLength]); }
    return send0.call(this, d);
  };
  setInterval(() => { const b = S.ws?.bufferedAmount ?? 0; if (b > __P.bufMax) __P.bufMax = b; }, 50);
  const ori = onRemoteInput;
  onRemoteInput = function (m, s) { if (m.k === 'mm') __P.inputs.push([Date.now(), Math.round(m.x * 1e6)]); return ori(m, s); };
})()`);
await V.ev(`(() => {
  window.__P = { arr: [], dec: [], inSent: [], bufMax: 0 };
  const ov = onVideo;
  onVideo = function (s, buf) { __P.arr.push([Date.now(), buf.byteLength]); return ov(s, buf); };
  const cib = window.createImageBitmap;
  window.createImageBitmap = function (...a) { const t0 = performance.now(); return cib.apply(this, a).then((r) => { __P.dec.push(performance.now() - t0); return r; }); };
  setInterval(() => { const b = S.ws?.bufferedAmount ?? 0; if (b > __P.bufMax) __P.bufMax = b; }, 50);
  const s = [...S.sessions.values()][0]; let seq = 0;
  if (${REFRESH}) setInterval(() => sendTo(s, { t: 'ctrl', op: 'refresh' }), ${REFRESH ? 1000 / REFRESH : 1000});
  setInterval(() => { seq++; __P.inSent.push([Date.now(), seq]); sendTo(s, { t: 'input', k: 'mm', x: seq / 1e6, y: 0.5 }); }, ${1000 / INPUT});
})()`);
// clipimg=<sec>: the viewer sends a 1.5 MB "copied picture" in pieces (bulk.js). The host's clipboard is never touched.
if (opt.clipimg !== undefined) await H.ev(`(() => { S.clipSync = true; clipTargets = () => []; imageToClipboard = async (b) => { window.__got = b.size; window.__gotAt = Date.now(); return true; }; })()`);
const CLIP = () => V.ev(`(() => { const s=[...S.sessions.values()][0]; const b = new Uint8Array(1500000); crypto.getRandomValues(b.subarray(0, 60000)); window.__clipAt = Date.now(); bulkSendBytes(s, b, 'clipimg'); return true; })()`);
const BLOB = (x) => x.ev(`(() => { const s=[...S.sessions.values()][0]; const b = new Uint8Array(5 + 1500000); crypto.getRandomValues(b.subarray(5, 60000)); new DataView(b.buffer).setUint32(0, s.id); b[4] = 4; S.ws.send(b); return S.ws.bufferedAmount; })()`);

const pct = (a, p) => (a.length ? a.slice().sort((x, y) => x - y)[Math.min(a.length - 1, Math.floor(a.length * p))] : 0);
const pending = new Map();   // len -> [send times]
const inPending = new Map(); // seq -> send time
let lastArr = Date.now(), worstGap = 0, lostFrames = 0, lostInputs = 0;
const all = { fl: [], il: [] };
console.log(`# ${opt.label || ''} relay=${RELAY} quality=${QUALITY} refresh=${REFRESH}/s input=${INPUT}/s direct=${opt.direct ? 1 : 0}`);
console.log('sec | host prod/sent fps | KB/s up | viewer fps | frame lat p50/p95/max ms | input lat p50/p95/max ms | hostBuf maxKB | viewerBuf maxKB | decode p95 ms | gap max s | route | ws');
let prevSent = 0;
for (let sec = 5; sec <= SECS; sec += 5) {
  const t0 = Date.now();
  if (N('minimize', -1) >= sec - 5 && N('minimize', -1) < sec) { hostWindow(6); console.log(`  -- host window minimized at ~${sec - 5}s`); }
  if (N('restore', -1) >= sec - 5 && N('restore', -1) < sec) { hostWindow(9); console.log(`  -- host window restored at ~${sec - 5}s`); }
  if (N('blobV', -1) >= sec - 5 && N('blobV', -1) < sec) console.log(`  -- viewer sent a 1.5 MB message, its socket buffer: ${Math.round(await BLOB(V) / 1024)} KB`);
  if (N('clipimg', -1) >= sec - 5 && N('clipimg', -1) < sec) { await CLIP(); console.log('  -- viewer started a 1.5 MB chunked picture'); }
  if (N('blobH', -1) >= sec - 5 && N('blobH', -1) < sec) console.log(`  -- host sent a 1.5 MB message, its socket buffer: ${Math.round(await BLOB(H) / 1024)} KB`);
  await sleep(Math.max(0, 5000 - (Date.now() - t0)));
  const h = await H.ev(`(() => { const p = __P; const o = { sends: p.sends, prod: p.prod, bufMax: p.bufMax, inputs: p.inputs, sentBytes: p.sentBytes, ws: S.wsState, link: S.linkDown, route: [...S.sessions.values()][0]?.rtc?.state || 'relay', n: S.sessions.size }; p.sends = []; p.prod = 0; p.bufMax = 0; p.inputs = []; return o; })()`);
  const v = await V.ev(`(() => { const p = __P; const o = { arr: p.arr, dec: p.dec, inSent: p.inSent, bufMax: p.bufMax, ws: S.wsState, link: S.linkDown, n: S.sessions.size }; p.arr = []; p.dec = []; p.inSent = []; p.bufMax = 0; return o; })()`);
  for (const [t, len] of h.sends) { if (!pending.has(len)) pending.set(len, []); pending.get(len).push(t); }
  const fl = [];
  for (const [t, len] of v.arr) {
    const q = pending.get(len); const gap = (t - lastArr) / 1000; if (gap > worstGap) worstGap = gap; lastArr = t;
    if (q && q.length) { fl.push(t - q.shift()); if (!q.length) pending.delete(len); }
  }
  const now = Date.now();
  for (const [len, q] of pending) { while (q.length && now - q[0] > 15000) { q.shift(); lostFrames++; } if (!q.length) pending.delete(len); }
  for (const [t, seq] of v.inSent) inPending.set(seq, t);
  const il = [];
  for (const [t, seq] of h.inputs) { const s0 = inPending.get(seq); if (s0 !== undefined) { il.push(t - s0); inPending.delete(seq); } }
  for (const [seq, t] of inPending) if (now - t > 15000) { inPending.delete(seq); lostInputs++; }
  all.fl.push(...fl); all.il.push(...il);
  const gapNow = Math.max(worstGap, (now - lastArr) / 1000);
  console.log(`${String(sec).padStart(3)} | ${(h.prod / 5).toFixed(1)}/${(h.sends.length / 5).toFixed(1)} | ${Math.round((h.sentBytes - prevSent) / 5 / 1024)} | ${(v.arr.length / 5).toFixed(1)} | ${pct(fl, .5)}/${pct(fl, .95)}/${fl.length ? Math.max(...fl) : '-'} | ${pct(il, .5)}/${pct(il, .95)}/${il.length ? Math.max(...il) : '-'} | ${Math.round(h.bufMax / 1024)} | ${Math.round(v.bufMax / 1024)} | ${Math.round(pct(v.dec, .95))} | ${gapNow.toFixed(1)} | ${h.route} | ${h.ws}${h.link ? '(down)' : ''}/${v.ws}${v.link ? '(down)' : ''} n=${h.n}/${v.n}`);
  prevSent = h.sentBytes; worstGap = 0;
}
console.log(`TOTAL frames matched=${all.fl.length} lat p50=${pct(all.fl, .5)} p95=${pct(all.fl, .95)} max=${all.fl.length ? Math.max(...all.fl) : '-'} ms | inputs=${all.il.length} lat p50=${pct(all.il, .5)} p95=${pct(all.il, .95)} max=${all.il.length ? Math.max(...all.il) : '-'} ms | frames never arrived=${lostFrames} inputs never arrived=${lostInputs + inPending.size}`);
if (opt.clipimg !== undefined) { const g = await H.ev('[window.__got ?? 0, window.__gotAt ?? 0]'); const st = await V.ev('window.__clipAt ?? 0'); console.log(`chunked picture: host got ${g[0]} bytes after ${g[1] ? ((g[1] - st) / 1000).toFixed(1) : '-'} s`); }
await V.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
process.exit(0);
