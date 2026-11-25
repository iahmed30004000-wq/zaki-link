// Voice chat E2E between two real app instances. usage: node voice.mjs <relayWsUrl>   (fake mic via Chromium flags)
const RELAY = process.argv[2];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function attach(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const page = list.find((t) => t.type === 'page');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0; const waits = new Map();
  ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id && waits.has(m.id)) { waits.get(m.id)(m); waits.delete(m.id); } };
  const call = (method, params = {}) => new Promise((res) => { const i = ++id; waits.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
  const ev = async (expr) => {
    const r = await call('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails.exception?.description ?? r.result.exceptionDetails));
    return r.result.result.value;
  };
  const until = async (expr, what, ms = 15000) => {
    const t0 = Date.now();
    while (Date.now() - t0 < ms) { if (await ev(expr)) return; await sleep(120); }
    throw new Error('timeout waiting for: ' + what);
  };
  return { ev, until };
}
const ok = (s) => console.log('ok  ' + s);
const must = (c, s) => { if (!c) throw new Error('FAILED: ' + s); };
const H = await attach(9222), V = await attach(9223);

for (const x of [H, V]) await x.ev(`(()=>{ store.set('server', ${JSON.stringify(RELAY)}); S.server=${JSON.stringify(RELAY)}; S.reconnectDelay=1000; connectWs(); })()`);
for (const x of [H, V]) await x.until(`S.wsState==='on' && S.server===${JSON.stringify(RELAY)}`, 'online on local relay');
const hid = await H.ev('S.id');

// count voice frames received on each side, per direction
for (const x of [H, V]) await x.ev(`(()=>{ window.__vrx=0; const o = onVoicePacket; onVoicePacket = (s, b) => { window.__vrx++; return o(s, b); }; })()`);

// connect V -> H
const pw = await H.ev('S.pw');
await V.ev(`(()=>{const i=document.querySelector('#remote-id'); i.value='${hid}'; document.querySelector('#connect-form').requestSubmit();})()`);
await V.until(`document.querySelector('#dlg-password').open`, 'password dialog');
await V.ev(`(()=>{document.querySelector('#pw-input').value='${pw}'; document.querySelector('#dlg-password button[value=connect]').click();})()`);
await H.until(`document.querySelector('#dlg-incoming').open`, 'incoming dialog');
await H.ev(`document.querySelector('#dlg-incoming button[value=accept]').click()`);
await V.until(`S.sessions.size===1 && !S.sessions.values().next().value.waiting`, 'first frame', 25000);
ok('session up');

must(await V.ev('voiceOk()') && await H.ev('voiceOk()'), 'voice supported in both webviews');
must(await V.ev(`!document.querySelector('#btn-voice').hidden`), 'viewer sees the voice button');
must(await V.ev(`document.querySelector('#btn-mute').hidden`) && await H.ev(`document.querySelector('#btn-mute').hidden`), 'no mic indicator before a call');

// 1. nothing opens before consent
await V.ev(`document.querySelector('#btn-voice').click()`);
await H.until(`!document.querySelector('#voice-ask').hidden`, 'host sees the consent card');
await sleep(800);
must((await H.ev('VOICE.eng?.mic ?? null')) === null && (await V.ev('VOICE.eng?.mic ?? null')) === null, 'a mic opened before the host said yes');
must(await V.ev(`S.sessions.values().next().value.voice.state`) === 'asking', 'viewer is waiting');
ok('consent card shown, no microphone opened yet');

// 2. host rejects -> viewer told, nothing opens
await H.ev(`document.querySelector('#voice-reject').click()`);
await V.until(`S.sessions.values().next().value.voice.state==='off'`, 'viewer back to off after reject');
must(await H.ev(`document.querySelector('#voice-ask').hidden`), 'card closed');
must((await H.ev('VOICE.eng?.mic ?? null')) === null, 'mic opened despite reject');
ok('reject: nobody talks, viewer is told');

// 3. ask again, host accepts -> both mics open, frames flow both ways
await V.ev(`document.querySelector('#btn-voice').click()`);
await H.until(`!document.querySelector('#voice-ask').hidden`, 'consent card again');
await H.ev(`document.querySelector('#voice-accept').click()`);
for (const x of [H, V]) await x.until(`VOICE.eng?.mic != null`, 'mic opened');
for (const x of [H, V]) await x.until(`!document.querySelector('#btn-mute').hidden`, 'mic-open indicator visible');
await sleep(2500);
const [hrx, vrx] = [await H.ev('__vrx'), await V.ev('__vrx')];
must(hrx > 40 && vrx > 40, `frames flowing both ways (host got ${hrx}, viewer got ${vrx})`);
ok(`two-way voice: host received ${hrx} frames, viewer received ${vrx} in 2.5 s`);
// decoded + scheduled for playback
for (const x of [H, V]) must(await x.ev(`[...VOICE.eng.rx.values()].some((r) => r.next > 0)`), 'frames decoded and queued for playback');
ok('frames decode and reach playback on both sides');

// 4. mute on the viewer: its frames stop, the host is told
await V.ev(`document.querySelector('#btn-mute').click()`);
await H.until(`S.sessions.values().next().value.voice.peerMuted === true`, 'host sees the peer muted');
await sleep(500);
const before = await H.ev('__vrx'); await sleep(1500);
const after = await H.ev('__vrx');
must(after - before <= 3, `muted viewer still sending (${after - before} frames in 1.5 s)`);
must((await V.ev(`document.querySelector('#mute-txt').textContent`)).includes('مكتوم'), 'indicator says muted');
await V.ev(`document.querySelector('#btn-mute').click()`);
await sleep(1200);
const b2 = await H.ev('__vrx'); await sleep(1000);
must((await H.ev('__vrx')) - b2 > 20, 'unmute resumes sending');
ok('mute / unmute: frames stop and resume, peer is told');

// 5. host-side capture isolation (process loopback excluding this app); falls back to false on old Windows
const iso = await H.ev(`(async () => { const ch = new window.__TAURI__.core.Channel(); ch.onmessage = () => {}; const r = await invoke('audio_start', { onPcm: ch, excludeSelf: true }); await invoke('audio_stop'); return r; })()`);
console.log('    audio_start(excludeSelf) ->', iso);
must(iso === true || iso === false, 'audio_start returns a bool');
const plain = await H.ev(`(async () => { const ch = new window.__TAURI__.core.Channel(); ch.onmessage = () => {}; const r = await invoke('audio_start', { onPcm: ch }); await invoke('audio_stop'); return r; })()`);
must(plain === false, 'normal capture reports not-isolated');
ok(`capture isolation call works (isolated: ${iso})`);

// 6. end by the host: both close their mic, indicator gone
await H.ev(`[...document.querySelectorAll('#host-peers button')].find((b) => b.textContent.includes('إنهاء')).click()`);
for (const x of [H, V]) await x.until(`VOICE.eng.mic == null && document.querySelector('#btn-mute').hidden`, 'mic closed after the call ended');
ok('end: both microphones closed, indicator hidden');

// 7. session end while talking closes the mic too
await H.ev(`[...document.querySelectorAll('#host-peers button')].find((b) => b.textContent.includes('محادثة')).click()`);
await V.until(`!document.querySelector('#voice-ask').hidden`, 'viewer is asked by the host');
await V.ev(`document.querySelector('#voice-accept').click()`);
for (const x of [H, V]) await x.until(`VOICE.eng?.mic != null`, 'mic opened (host-initiated)');
ok('host-initiated call works');
await V.ev(`document.querySelector('#btn-end').click()`);
for (const x of [H, V]) await x.until(`VOICE.eng.mic == null`, 'mic closed after the session ended');
ok('ending the session closes the microphone');

console.log('\nVOICE CHAT E2E PASSED');
process.exit(0);
