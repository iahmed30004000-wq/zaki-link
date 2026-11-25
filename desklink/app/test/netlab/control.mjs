// Real DOM mouse/keyboard events on the viewer must reach the host's injection step.
// Nothing is injected: the host's arbitrate() is replaced by a recorder that answers "not your turn".
const RELAY = process.argv[2];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map();
  ws.onmessage = (e) => { const m = JSON.parse(e.data); waits.get(m.id)?.(m); };
  const call = (method, params = {}) => new Promise((res) => { const i = ++id; waits.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
  const ev = async (expr) => { const r = await call('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; };
  const until = async (expr, what, ms = 20000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await ev(expr)) return; await sleep(150); } throw new Error('timeout waiting for: ' + what); };
  return { ev, until, call };
}
const H = await attach(9222), V = await attach(9223);
for (const x of [H, V]) await x.ev(`(()=>{ S.clipSync=false; store.set('server', ${JSON.stringify(RELAY)}); S.server=${JSON.stringify(RELAY)}; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server===${JSON.stringify(RELAY)}`, 'online');
await H.ev(`window.__in = []; arbitrate = (s) => { window.__in.push(1); return false; }; const o = onRemoteInput; window.__ev = []; onRemoteInput = (m, s) => { window.__ev.push(m.k); return o(m, s); };`);
const hid = await H.ev('S.id'), pw = await H.ev('S.pw');
await V.ev(`startConnect('${hid}')`);
await V.until(`document.querySelector('#dlg-password').open`, 'pw');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await H.until(`document.querySelector('#dlg-incoming').open`, 'incoming');
console.log('incoming dialog defaults:', JSON.stringify(await H.ev(`({control: document.querySelector('#perm-control').checked, files: document.querySelector('#perm-files').checked})`)));
await H.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'frame', 30000);
await sleep(1500);
const r = await V.ev(`(()=>{ const s=[...S.sessions.values()][0]; const b=s.canvas.getBoundingClientRect(); return {perms:s.perms, viewonly:s.viewonly, hidden:s.canvas.hidden, x:b.x+b.width/2, y:b.y+b.height/2, w:b.width, h:b.height, cw:s.canvas.width, ch:s.canvas.height, top: document.elementFromPoint(b.x+b.width/2, b.y+b.height/2)?.className}; })()`);
console.log('viewer state:', JSON.stringify(r));
for (let i = 0; i < 5; i++) { await V.call('Input.dispatchMouseEvent', { type: 'mouseMoved', x: r.x + i * 7, y: r.y + i * 3 }); await sleep(60); }
await V.call('Input.dispatchMouseEvent', { type: 'mousePressed', x: r.x, y: r.y, button: 'left', clickCount: 1 });
await V.call('Input.dispatchMouseEvent', { type: 'mouseReleased', x: r.x, y: r.y, button: 'left', clickCount: 1 });
await V.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x: r.x, y: r.y, deltaX: 0, deltaY: 120 });
await sleep(200);
await V.call('Input.dispatchKeyEvent', { type: 'keyDown', code: 'KeyA', key: 'a', windowsVirtualKeyCode: 65 });
await V.call('Input.dispatchKeyEvent', { type: 'keyUp', code: 'KeyA', key: 'a', windowsVirtualKeyCode: 65 });
await sleep(1000);
const got = await H.ev('__ev');
console.log('host received:', JSON.stringify([...new Set(got)]), 'reached injection step:', await H.ev('__in.length'));
for (const k of ['mm', 'md', 'mu', 'wh', 'kd', 'ku']) if (!got.includes(k)) { console.log('MISSING ' + k); process.exitCode = 1; }
// picture quality numbers per preset
for (const q of ['speed', 'balanced', 'quality']) {
  await V.ev(`(()=>{ const sel=document.querySelector('#quality'); sel.value='${q}'; sel.dispatchEvent(new Event('change')); })()`);
  await sleep(1500);
  await V.ev(`(()=>{ const s=[...S.sessions.values()][0]; sendTo(s,{t:'ctrl',op:'refresh'}); })()`);
  await sleep(1500);
  const m = await V.ev(`(()=>{ const s=[...S.sessions.values()][0]; return {w:s.canvas.width, h:s.canvas.height, stats:s.statsText}; })()`);
  console.log(q.padEnd(9), JSON.stringify(m), JSON.stringify(await H.ev('S.sessions.values().next().value.cfg')));
}
console.log(process.exitCode ? 'CONTROL PATH FAILED' : 'CONTROL PATH PASSED');
await V.ev(`(() => { for (const id of [...S.sessions.keys()]) endSession(id, null); })()`);
process.exit(process.exitCode || 0);
