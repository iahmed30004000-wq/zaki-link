// Three real app instances: B is shared with A AND controls C at the same time. usage: node multi.mjs <relayWsUrl>
// No real input is ever injected: onRemoteInput is replaced by a counter. Clipboard sync is off.
import fs from 'node:fs';
const RELAY = process.argv[2];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map(); const errors = [];
  ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description); waits.get(m.id)?.(m); };
  const call = (method, params = {}) => new Promise((res) => { const i = ++id; waits.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
  await call('Runtime.enable');
  const ev = async (expr) => {
    const r = await call('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails.exception?.description ?? r.result.exceptionDetails));
    return r.result.result.value;
  };
  const until = async (expr, what, ms = 20000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await ev(expr)) return; await sleep(150); } throw new Error('timeout waiting for: ' + what); };
  return { ev, until, call, errors };
}
const ok = (s) => console.log('ok  ' + s);
const must = (c, s) => { if (!c) throw new Error('FAILED: ' + s); };
const A = await attach(9222), B = await attach(9223), C = await attach(9224);
for (const x of [A, B, C]) await x.ev(`(()=>{ S.clipSync=false; window.__input=0; onRemoteInput = () => { window.__input++; };
  store.set('server', ${JSON.stringify(RELAY)}); S.server=${JSON.stringify(RELAY)}; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [A, B, C]) await x.until(`S.wsState==='on' && S.server===${JSON.stringify(RELAY)}`, 'online');
const [idA, idB, idC] = [await A.ev('S.id'), await B.ev('S.id'), await C.ev('S.id')];

async function connect(from, to) {
  const id = await to.ev('S.id'), pw = await to.ev('S.pw');
  await from.ev(`startConnect('${id}')`);
  await from.until(`document.querySelector('#dlg-password').open`, 'password dialog');
  await from.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
  await to.until(`document.querySelector('#dlg-incoming').open`, 'incoming dialog');
  await to.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
  await from.until(`S.sessions.get(${id}) && !S.sessions.get(${id}).waiting`, 'first frame', 30000);
}
const roles = (x) => x.ev(`[...S.sessions.values()].map(s => s.role + ':' + s.id).sort().join(',')`);

// 1. B controls C
await connect(B, C);
ok('B controls C');
// 2. the case that used to answer «busy»: A connects to B while B controls C
await connect(A, B);
must((await roles(B)) === [`host:${idA}`, `viewer:${idC}`].sort().join(','), 'B holds both roles: ' + await roles(B));
must(await B.ev(`S.active === ${idC} && S.view === 'session' && S.role === 'viewer'`), 'B was not yanked away from the device it was working on');
must(await B.ev(`[...document.querySelectorAll('#sessbar .stab')].length === 3`), 'tabs: home, shared, C');
ok('A connects to B while B controls C (used to be refused as busy); B stays on its tab');
// both streams alive at once
await sleep(2500);
for (const [x, id, n] of [[A, idB, 'A sees B'], [B, idC, 'B sees C']]) {
  await x.ev(`window.__f0 = S.sessions.get(${id}).bytes + S.sessions.get(${id}).frames; sendTo(S.sessions.get(${id}), {t:'ctrl',op:'refresh'})`);
  await x.until(`S.sessions.get(${id}).bytes + S.sessions.get(${id}).frames > 0`, n + ' keeps receiving', 8000);
}
ok('both pictures stream at the same time');

// 3. SECURITY: only the device connected TO B may drive B, never the one B is viewing
await C.ev(`send({ t: 'input', to: ${idB}, k: 'mm', x: 0.5, y: 0.5 }); send({ t: 'input', to: ${idB}, k: 'kd', code: 'KeyA' })`);
await C.ev(`send({ t: 'ctrl', to: ${idB}, op: 'cfg', monitor: 0, fps: 60, quality: 95, scale: 1 })`);
await sleep(800);
must((await B.ev('__input')) === 0 && !(await B.ev(`!!S.sessions.get(${idC}).cfg`)), 'a device B is only VIEWING managed to drive B');
await A.ev(`send({ t: 'input', to: ${idB}, k: 'mm', x: 0.5, y: 0.5 })`);
await B.until('__input === 1', 'input from the connected device arrives');
ok('input/ctrl from the viewed device are ignored; from the connected device they work');

// 4. chat rooms stay separate, each message has a copy button
await A.ev(`send({ t: 'chat', to: ${idB}, text: 'from-A' })`);
await C.ev(`send({ t: 'chat', to: ${idB}, text: 'from-C', who: 'C' })`);
await B.until(`S.room.chat.some(c => c.text === 'from-A') && S.sessions.get(${idC}).chat.some(c => c.text === 'from-C')`, 'chat routed');
must(await B.ev(`!S.room.chat.some(c => c.text === 'from-C') && !S.sessions.get(${idC}).chat.some(c => c.text === 'from-A')`), 'chats leaked between sessions');
must(await B.ev(`document.querySelectorAll('#chat-log li .msg-copy').length === document.querySelectorAll('#chat-log li').length && document.querySelectorAll('#chat-log li').length > 0`), 'copy button on every message');
ok('chats stay separate; every message has a copy button');

// 5. the same pair the other way round is refused and does not cut the live session
await C.ev(`startConnect('${idB}')`);
must(await C.ev(`!S.pending`), 'C started a reverse connection');
await C.ev(`send({ t: 'connect', to: ${idB} })`);   // even bypassing the app check, the relay must refuse
await sleep(900);
must(await B.ev(`S.sessions.get(${idC})?.role === 'viewer'`) && await C.ev(`S.sessions.get(${idB})?.role === 'host'`), 'the live session B->C was cut');
ok('reverse connection between the same pair refused (app and relay), live session intact');

// 6. B's «disconnect» on the shared tab ends only the sharing
await B.ev(`S.active = 'host'; showView('session')`);
must(await B.ev(`S.role === 'host' && !document.querySelector('#host-view').hidden && document.querySelectorAll('#host-peers li').length === 1`), 'shared tab shows A only');
fs.writeFileSync('multi-B.png', Buffer.from((await B.call('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));
await B.ev(`document.querySelector('#btn-end').click()`);
await A.until('S.sessions.size === 0', 'A disconnected');
must((await roles(B)) === `viewer:${idC}`, 'B lost its view of C: ' + await roles(B));
await B.until(`S.active === ${idC}`, 'B falls back to the C tab');
ok('ending the sharing keeps B connected to C');

// 7. the other order (used to be refused locally): B is shared first, then connects out
await B.ev(`document.querySelector('#btn-end').click()`); await B.until('S.sessions.size === 0', 'B idle'); await C.until('S.sessions.size === 0', 'C idle');
await sleep(500);
await connect(A, B);
await connect(B, C);
must((await roles(B)) === [`host:${idA}`, `viewer:${idC}`].sort().join(','), 'both roles, other order');
ok('B shared first, then connects to C');
await B.ev(`endSession(${idC}, null)`);
await sleep(800);
must((await roles(B)) === `host:${idA}` && await B.ev(`S.role === 'host'`) && await A.ev(`S.sessions.size === 1`), 'closing the viewer tab stopped the sharing');
await A.ev(`window.__b0 = 0; S.sessions.get(${idB}).bytes = 0; sendTo(S.sessions.get(${idB}), {t:'ctrl',op:'refresh'})`);
await A.until(`S.sessions.get(${idB}).bytes > 0 || S.sessions.get(${idB}).frames > 0`, 'A still receives after B closed its viewer tab', 8000);
ok('closing the viewer tab keeps the sharing alive');

// 8. send a picture A -> B, copy it on both sides
const saved = await B.ev(`invoke('clip_poll', { last: 0 }).then(r => r.text ?? null)`);   // the person's clipboard text, restored below
await A.ev(`(async () => { const cv = new OffscreenCanvas(20, 10); const g = cv.getContext('2d'); g.fillStyle = '#c00'; g.fillRect(0,0,20,10); const b = await cv.convertToBlob({type:'image/png'}); S.active = ${idB}; showView('session'); offerFiles([new File([b], 'zl-test-picture.png', {type:'image/png'})]); })()`);
const btn = (x, label) => x.ev(`[...document.querySelectorAll('#transfers button')].filter(b => b.textContent === ${JSON.stringify(label)}).length`);
await A.until(`[...document.querySelectorAll('#transfers button')].some(b => b.textContent === 'نسخ الصورة')`, 'sender has «copy image»');
await B.until(`[...document.querySelectorAll('#transfers button.primary')].length > 0`, 'B got the offer');
await B.ev(`document.querySelector('#transfers button.primary').click()`);
await B.until(`[...document.querySelectorAll('#transfers button')].some(b => b.textContent === 'نسخ الصورة')`, 'receiver has «copy image»');
for (const [x, who] of [[B, 'receiver'], [A, 'sender']]) {
  await x.ev(`invoke('clip_set', { text: 'zl-marker' })`);
  await x.ev(`[...document.querySelectorAll('#transfers button')].find(b => b.textContent === 'نسخ الصورة').click()`);
  await sleep(900);
  const got = await x.ev(`invoke('clip_get_image').then(async (bmp) => { const i = await createImageBitmap(new Blob([bmp])); return i.width + 'x' + i.height; })`);
  must(got === '20x10', `${who}: clipboard image is ${got}`);
}
if (saved !== null) await B.ev(`invoke('clip_set', { text: ${JSON.stringify(saved)} })`);
ok('picture transfer: «copy image» works on the sender and the receiver');

for (const x of [A, B, C]) { await x.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`); must(!x.errors.length, 'page errors: ' + x.errors.join(' | ')); }
ok('no page errors');

// 9. update button + automatic install only when idle (fake updater, nothing is installed)
await A.ev(`document.querySelector('#home .btn-check-upd').click()`);
await A.until(`document.querySelector('#home .upd-status').textContent === 'أنت على أحدث إصدار'`, 'real feed says up to date');
ok('check button answers «up to date» against the real feed');
await C.ev(`(() => { window.__installed = 0; window.__TAURI__.updater.check = async () => ({ version: '99.0.0', downloadAndInstall: async () => { window.__installed++; } }); })()`);
await connect(A, C);
await C.ev(`document.querySelector('.btn-check-upd').click()`);
await sleep(12000);
must((await C.ev('__installed')) === 0, 'installed during a session');
must(await C.ev(`document.querySelector('#btn-update').disabled`), 'update button enabled during a session');
ok('no install while a session is open');
await C.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
await sleep(6000);
must((await C.ev('__installed')) === 0, 'installed right after the session (a full quiet minute is required)');
await C.ev(`S.lastBusyAt = Date.now() - 61000`);   // skip the quiet minute
await C.until('__installed === 1', 'auto install after the quiet minute', 15000);
ok('automatic install runs once the app is idle');
console.log('\nMULTI-SESSION E2E PASSED');
process.exit(0);
