// Can the automatic update reach its "install" step (where the real app exits) while a session is open?
// The updater is faked: nothing is downloaded or installed. Host = 9222, viewer = 9223 (TEST instances).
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
const H = await attach(9222), V = await attach(9223);
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; arbitrate = () => false; store.set('server','${RELAY}'); S.server='${RELAY}'; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server==='${RELAY}'`, 'online');
await V.ev(`upd.auto = false`);
// host: unattended, an update "exists", its download takes 8 s; the fake install only records what the app was doing
await H.ev(`(() => { S.unattended = true; window.__log = []; const t0 = Date.now(); window.__T = () => ((Date.now() - t0) / 1000).toFixed(1);
  window.__TAURI__.updater.check = async () => ({ version: '99.0.0', downloadAndInstall: async (cb) => {
    __log.push(__T() + 's download starts, sessions=' + S.sessions.size);
    await new Promise((r) => setTimeout(r, 8000));
    __log.push(__T() + 's INSTALL STEP (the real app exits here), sessions=' + S.sessions.size + ', incoming handshakes=' + S.hostPending.size);
  } });
  checkUpdate(true).then(() => __log.push(__T() + 's update found, auto-install armed=' + !!upd.timer)); })()`);
await sleep(12500);   // the 10 s notice has passed, the download is running
const id = await H.ev('S.id'), pw = await H.ev('S.pw');
await V.ev(`startConnect('${id}')`); await V.until(`document.querySelector('#dlg-password').open`, 'pw');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'first frame');
await H.ev(`__log.push(__T() + 's a viewer connected and sees the screen, update busy=' + upd.busy)`);
await sleep(8000);
console.log((await H.ev('__log')).join('\n'));
await V.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
process.exit(0);
