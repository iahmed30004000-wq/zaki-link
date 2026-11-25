// Can the automatic update reach its "install" step (where the real app exits) while a session is open?
// The updater is faked: nothing is downloaded or installed. Host = 9222, viewer = 9223 (TEST instances).
// Expected: connections are refused while installing, and the install step never sees a session.
const RELAY = process.argv[2];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map(); ws.onmessage = (e) => { const m = JSON.parse(e.data); waits.get(m.id)?.(m); };
  const ev = async (x) => { const i = ++id; const r = await new Promise((res) => { waits.set(i, res); ws.send(JSON.stringify({ id: i, method: 'Runtime.evaluate', params: { expression: x, awaitPromise: true, returnByValue: true } })); });
    if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; };
  const until = async (x, w, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await ev(x)) return; await sleep(150); } throw new Error('timeout ' + w); };
  return { ev, until };
}
const must = (c, s) => { if (!c) throw new Error('FAILED: ' + s); console.log('ok  ' + s); };
const H = await attach(9222), V = await attach(9223);
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; arbitrate = () => false; upd.auto = false; store.set('server','${RELAY}'); S.server='${RELAY}'; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server==='${RELAY}'`, 'online');

// the host: unattended, an update "exists", its download takes 8 s; the fake install only records what the app was doing
await H.ev(`(() => { S.unattended = true; upd.auto = true; window.__log = []; const t0 = Date.now(); window.__T = () => ((Date.now() - t0) / 1000).toFixed(1);
  window.__TAURI__.updater.check = async () => ({ version: '99.0.0', downloadAndInstall: async () => {
    __log.push(__T() + 's download starts, sessions=' + S.sessions.size);
    await new Promise((r) => setTimeout(r, 8000));
    __log.push(__T() + 's INSTALL STEP, sessions=' + S.sessions.size + ' handshakes=' + S.hostPending.size);
    window.__done = true;
  } }); })()`);

// 1. no install before a full quiet minute
await H.ev(`(() => { S.lastBusyAt = Date.now(); return checkUpdate(true); })()`);
await sleep(8000);
must(!(await H.ev('upd.busy')), 'nothing installs while the app was in use less than a minute ago');

// 2. after the quiet minute it starts by itself; a connection during it is refused
await H.ev(`S.lastBusyAt = Date.now() - 61000`);
await H.until(`upd.busy && S.updating`, 'install started', 9000);
const id = await H.ev('S.id'), pw = await H.ev('S.pw');
await V.ev(`(() => { window.__toasts = []; const o = toast; toast = (m, e) => { __toasts.push(m); return o(m, e); }; startConnect('${id}'); })()`);
await V.until(`!S.pending`, 'refused', 8000);
must(await V.ev(`__toasts.some(t => t.includes('يثبّت تحديثاً'))`), 'the viewer is told the other side is installing an update');
must((await V.ev('S.sessions.size')) === 0 && (await H.ev('S.sessions.size')) === 0, 'no session started');
await H.until('window.__done === true', 'install step', 15000);
const log = await H.ev('__log');
console.log(log.join('\n'));
must(log.at(-1).includes('sessions=0'), 'the install step never sees a session');

// 3. a session that already exists blocks the install (manual button included)
await H.ev(`(() => { upd.busy = false; S.updating = false; window.__done = false; __log.length = 0; })()`);
await V.ev(`startConnect('${id}', { pw: '${pw}' })`);
await V.until(`S.sessions.size === 1`, 'session', 20000);
await H.ev(`(async () => { S.lastBusyAt = 0; await checkUpdate(true); await installUpdate(); })()`);
await sleep(6000);
must(!(await H.ev('upd.busy')) && !(await H.ev('S.updating')) && (await H.ev('__log.length')) === 0, 'no install (automatic or by hand) while a session is open');
await V.ev(`(() => { for (const x of [...S.sessions.keys()]) endSession(x, null); })()`);
console.log('UPDATE RACE PASSED');
process.exit(0);
