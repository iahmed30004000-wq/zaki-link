// Locked-screen notice, capture self-restart and the diagnostics report. Host = 9222, viewer = 9223 (TEST instances).
// The real screen is never locked: the "locked" state is set by hand. No input is injected, the clipboard is untouched.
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
  const ev = async (x) => { const r = await call('Runtime.evaluate', { expression: x, awaitPromise: true, returnByValue: true });
    if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; };
  const until = async (x, w, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await ev(x)) return Date.now() - t; await sleep(150); } throw new Error('timeout ' + w); };
  return { ev, until, errors };
}
const must = (c, s) => { if (!c) throw new Error('FAILED: ' + s); console.log('ok  ' + s); };
const H = await attach(9222), V = await attach(9223);
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; arbitrate = () => false; upd.auto = false; store.set('server','${RELAY}'); S.server='${RELAY}'; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server==='${RELAY}'`, 'online');
const id = await H.ev('S.id'), pw = await H.ev('S.pw');
await H.ev(`S.unattended = true`);
await V.ev(`startConnect('${id}', { pw: '${pw}' })`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'first frame', 30000);

// capture health
await sleep(2500);
const h = await H.ev(`invoke('capture_status')`);
must(h.running === true && h.age_ms < 3000 && h.locked === false, `capture healthy while sharing (age ${h.age_ms} ms, locked ${h.locked})`);
must((await V.ev(`S.sessions.values().next().value.rtt`)) > 0, 'the viewer measures the delay to the host');
await V.until(`!document.querySelector('#lat-badge').hidden`, 'latency badge', 5000);
must(true, 'latency badge shown');

// capture stops producing -> restarted by itself, pictures come back
await H.ev(`invoke('stop_capture')`);
await sleep(1500);
await V.ev(`window.__n = 0; const o = onVideo; onVideo = (s, b) => { window.__n++; return o(s, b); }`);
await V.ev(`sendTo(S.sessions.values().next().value, { t: 'ctrl', op: 'refresh' })`);
const took = await V.until(`window.__n > 0`, 'pictures after a capture stall', 15000);
must(await H.ev(`EVENTS.some((e) => e.includes('capture-restart'))`), `a stopped capture is restarted by itself (pictures after ${(took / 1000 + 1.5).toFixed(1)} s)`);

// locked screen: the viewer is told, and does not judge the session dead
await H.ev(`(() => { pollDesk = async () => {}; setDeskLocked(true); })()`);
await V.until(`S.sessions.values().next().value.deskState === 'protected'`, 'viewer told', 4000);
must(await V.ev(`!document.querySelector('#desk-badge').hidden && document.querySelector('#desk-badge').textContent.includes('مقفلة')`), 'the viewer sees the locked notice');
must(await H.ev(`!document.querySelector('#lock-banner').hidden`), 'the host shows the locked banner');
await H.ev(`(() => { invoke('stop_capture'); })()`);   // a locked desktop produces nothing
await sleep(30000);
must(await V.ev(`S.sessions.size === 1 && !S.sessions.values().next().value.stalled`), 'no false "stalled" or reconnect while locked');
await H.ev(`(() => { invoke('stop_capture'); startHostCapture(); setDeskLocked(false); })()`);
await V.until(`S.sessions.values().next().value.deskState === 'user'`, 'back to normal', 4000);
must(true, 'unlocking restores the picture notice');

// report: saved, readable, and free of secrets
await V.ev(`(() => { const a = [...S.sessions.values()][0]; send({ t: 'chat', to: a.id, text: 'SECRET-CHAT-LINE' }); addChatTo(a, 'SECRET-CHAT-LINE', true); })()`);
await sleep(500);
for (const [x, who] of [[H, 'host'], [V, 'viewer']]) {
  const text = await x.ev(`diagnosticsText()`);
  must(text.includes('session ') && text.includes('serverRtt'), `${who} report has the session and the server delay`);
  must(!text.includes(pw) && !text.includes('SECRET-CHAT-LINE') && !(await x.ev(`diagnosticsText().then((t) => t.includes(S.key))`)), `${who} report has no password, key or chat`);
}
const path = await V.ev(`diagnosticsText().then((text) => invoke('save_diagnostics', { text }))`);
must(/zakilink-diag-\d+\.txt$/.test(path), 'report saved: ' + path);
console.log('PATH ' + path);
for (const x of [H, V]) must(!x.errors.length, 'no page errors ' + x.errors.join(' | '));
await V.ev(`(() => { for (const i of [...S.sessions.keys()]) endSession(i, null); })()`);
console.log('HEALTH CHECKS PASSED');
process.exit(0);
