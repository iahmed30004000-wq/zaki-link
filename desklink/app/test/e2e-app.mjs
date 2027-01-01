// Whole-UI integration test (not bundled): the REAL ui/ (index.html + app.js + vdec.js + p2p.js) runs in two
// headless Edge pages against the REAL relay (server/server.js on a local port). Only the Tauri side is
// faked: a shim answers invoke() and the "host" page's capture channel replays the H.264 stream written by
// `cargo test h264 -- --ignored` (or synthetic JPEGs when the codec is 0).
//   node app/test/e2e-app.mjs        (exit code 0 = all passed)
// Ports: static 18471, relay 18474, DevTools 18475 (override with PORT / RELAY / CDP). It only ever kills the processes it spawned.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import net from 'node:net';
import { createRequire } from 'node:module';
import { server } from './serve.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const EDGE = process.env.EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const WORK = process.env.WORK || 'C:/Users/LOQ/dlt-h264p2p';
const PORT = Number(process.env.PORT || 18471), RELAY = Number(process.env.RELAY || 18474), CDP = Number(process.env.CDP || 18475);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const results = { checks: {}, pass: true, failures: [] };
function check(name, ok, detail) {
  results.checks[name] = ok ? 'pass' : 'FAIL ' + JSON.stringify(detail);
  if (!ok) { results.pass = false; results.failures.push(name); }
}

/* ---------------------------------------------------------------- the Tauri shim (runs in the page) */
const shim = (cfg) => `(() => {
  const CFG = ${JSON.stringify(cfg)};
  try {
    const set = (k, v) => localStorage.setItem('dl.' + k, JSON.stringify(v));
    set('id', CFG.id); set('key', CFG.key); set('pw', CFG.pw); set('server', CFG.server);
    if (!sessionStorage.getItem('zl.init')) { sessionStorage.setItem('zl.init', '1'); localStorage.removeItem('dl.alias'); localStorage.removeItem('dl.aliasChosen'); localStorage.removeItem('dl.autostart_decided'); localStorage.removeItem('zl.return'); localStorage.removeItem('zl.trust'); localStorage.removeItem('zl.devices'); for (const k of ['contacts', 'contacts_at', 'recent', 'trust', 'rec', 'recfps', 'recseg', 'reccap', 'mv', 'mvmax', 'mvptr', 'mvmode', 'mvlbl']) localStorage.removeItem('dl.' + k); }   // a clean install; a reload keeps what the app saved
    if (CFG.alias) { set('alias', CFG.alias); set('aliasChosen', true); }   // a chosen user name (6b); without it the app makes its own
    if (CFG.autostartDecided) set('autostart_decided', true);   // this scenario is about the Settings switch itself, not the first-start default (see the return scenario)
    set('direct', CFG.direct); set('h264', CFG.h264); set('unattended', true); set('rotate', false);
  } catch { /* about:blank */ }
  // counters: what crossed the relay, what objects were ever created
  window.__wsBin = {};
  const send0 = WebSocket.prototype.send;
  WebSocket.prototype.send = function (d) {
    if (CFG.stripCaps && typeof d === 'string') { const m = JSON.parse(d); if ('caps' in m) { delete m.caps; d = JSON.stringify(m); } }   // pretend to be a 0.4.0 client
    if (typeof d !== 'string') { const u = d instanceof ArrayBuffer ? new Uint8Array(d) : new Uint8Array(d.buffer, d.byteOffset, d.byteLength); window.__wsBin[u[4]] = (window.__wsBin[u[4]] || 0) + 1; }
    return send0.call(this, d);
  };
  window.__made = { pc: 0, vd: 0 };
  for (const [name, key] of [['RTCPeerConnection', 'pc'], ['VideoDecoder', 'vd']]) {
    const C = window[name];
    if (C) window[name] = new Proxy(C, { construct(t, a, n) { window.__made[key]++; return Reflect.construct(t, a, n); } });
  }
  const frames = [];
  const loaded = fetch('/out/test640.frames').then((r) => r.arrayBuffer()).then((b) => {
    const dv = new DataView(b);
    for (let at = 0; at + 4 <= b.byteLength;) { const n = dv.getUint32(at); frames.push(new Uint8Array(b, at + 4, n)); at += 4 + n; }
  });
  const H = { ch: null, cfg: null, timer: null, idx: 0, seq: 0, needKey: true, inputs: [], cfgLog: [], sent: { 1: 0, 5: 0 }, released: 0,
    injects: [], autostart: false, autostartCalls: [], secArm: [], armCalls: [], armLog: [], sasCalls: 0, secState: null, secFrame: null, secureOn: false, arm: null,
    audit: [], calls: [], returnSaves: 0, trustSaves: 0, installCalls: [], uninstallCalls: 0, preloginSets: [], preloginClears: 0, preloginOn: false, bridgeReady: false, installResult: null, unattendedNow: null, alive: 0, black: false, localOff: false, blackFail: null,
    rec: false, recStarts: 0, recPics: [], recFail: null, recErr: '' };
  H.recvDir = null; H.recvStale = false; H.recvNext = null;
  H.recvInfo = () => { const own = H.recvDir && !H.recvStale; return { path: (own ? H.recvDir : 'C:/Users/x/Downloads') + '/ZakiLink', custom: !!own, fallback: !!H.recvDir && H.recvStale }; };
  window.__H = H;
  let jpegN = 0;
  async function tick() {
    if (!H.ch || !H.cfg || H.secureOn) return;   // secureOn: the lock screen is up, the normal capture idles like xcap does
    if (H.cfg.codec === 1) {
      if (H.needKey || H.idx >= 60) { H.idx = 0; H.needKey = false; }
      const msg = new Uint8Array(frames[H.idx++]);                         // a copy: header + Annex-B
      new DataView(msg.buffer).setUint32(6, ++H.seq);                      // our own monotonic seq, like capture.rs
      H.sent[5]++;
      H.ch.onmessage(msg.buffer);
    } else {
      H.needKey = false;
      const cv = new OffscreenCanvas(320, 180); const g = cv.getContext('2d');
      g.fillStyle = '#' + ((jpegN * 40) & 255).toString(16).padStart(2, '0') + '8844'; g.fillRect(0, 0, 320, 180); g.fillStyle = '#fff'; g.fillText(String(jpegN++), 20, 90);
      const jpg = new Uint8Array(await (await cv.convertToBlob({ type: 'image/jpeg', quality: 0.6 })).arrayBuffer());
      const out = new Uint8Array(5 + jpg.length); out[4] = 1; out.set(jpg, 5);
      if (!H.ch) return;   // the capture was stopped while the picture was being made (a race of this shim, not of the app)
      H.sent[1]++;
      H.ch.onmessage(out.buffer);
    }
  }
  H.emitSecureFrame = async () => {   // what helper_client.rs forwards: [5 reserved, kind=1][JPEG] of the lock screen
    const cv = new OffscreenCanvas(77, 55); const g = cv.getContext('2d'); g.fillStyle = '#123456'; g.fillRect(0, 0, 77, 55);
    const jpg = new Uint8Array(await (await cv.convertToBlob({ type: 'image/jpeg', quality: 0.6 })).arrayBuffer());
    const out = new Uint8Array(5 + jpg.length); out[4] = 1; out.set(jpg, 5);
    H.secFrame.onmessage(out.buffer);
  };
  class Channel { constructor() { this.onmessage = null; } }
  const invoke = async (cmd, args = {}) => {
    switch (cmd) {
      case 'device_name': return CFG.name;
      case 'list_monitors': return [{ index: 0, name: 'M', x: 0, y: 0, width: 640, height: 360, primary: true }];
      case 'start_capture': await loaded; H.ch = args.onFrame; H.cfg = args.cfg; H.cfgLog.push(args.cfg); H.needKey = true; clearInterval(H.timer); H.timer = setInterval(tick, 100); return null;
      case 'set_capture': H.cfg = args.cfg; H.cfgLog.push(args.cfg); H.needKey = true; return null;
      case 'request_frame': H.needKey = true; return null;
      case 'stop_capture': clearInterval(H.timer); H.ch = null; return null;
      case 'local_watch': (H.localWatch ??= []).push(args.on); return null;   // the thread in Rust that looks at the cursor: on while sharing, off otherwise
      case 'local_idle_ms': return H.localIdle ?? 1e13;   // H.localIdle = 0: the person at this PC has just moved the real mouse
      case 'set_touch_mode': (H.touchMode ??= []).push(args.on); return null;
      case 'inject_touch': (H.touches ??= []).push({ id: args.id, phase: args.phase, x: args.x, y: args.y }); return null;
      case 'inject_input': H.inputs.push(args.ev); H.injects.push({ ev: args.ev, secureOk: args.secureOk }); return null;
      case 'secure_helper_info': return { path: 'C:/app/zakilink-helper.exe', sha256: 'ab'.repeat(32) };
      case 'secure_install': H.installCalls.push({ unattended: args.unattended, sasPolicy: args.sasPolicy, expectSha256: args.expectSha256 }); if ((H.installResult || 'done') === 'done') { H.notInstalled = false; H.unattendedNow = !!args.unattended; } return H.installResult || 'done';
      case 'secure_uninstall': H.uninstallCalls++; if ((H.installResult || 'done') === 'done') { H.notInstalled = true; H.unattendedNow = null; } return H.installResult || 'done';
      case 'secure_status': return { ok: true, installed: !H.notInstalled, running: true, trusted: true, armed: false, unattended: H.unattendedNow ?? !!CFG.helperUnattended, sas_ready: true, ver: '0.4.0', bundled: !H.notBundled, bridge_ready: !!H.bridgeReady, prelogin: !!H.preloginOn, net: H.preloginOn ? 'online' : 'off' };
      case 'secure_prelogin_set': H.preloginSets.push({ ...args }); if ((H.installResult || 'done') === 'done') H.preloginOn = true; return H.installResult || 'done';
      case 'secure_prelogin_clear': H.preloginClears++; if ((H.installResult || 'done') === 'done') H.preloginOn = false; return H.installResult || 'done';
      case 'secure_request_arm': H.armCalls.push(args.minutes); H.armLog.push({ minutes: args.minutes, interactive: args.interactive }); return H.arm || 'armed';
      case 'secure_arm': H.secArm.push({ on: args.on, hasFrame: !!args.onFrame }); if (args.on) { H.secState = args.onState; H.secFrame = args.onFrame; } return null;
      case 'secure_sas': H.sasCalls++; return null;
      case 'release_all_input': H.released++; return null;
      case 'h264_supported': return true;
      case 'get_low_memory': return false;
      // received-files folder (recvdir.rs): Rust owns the choice and the picker; the page only sees what it reports and never sends a path
      case 'recv_dir_get': H.calls.push({ cmd, args }); return H.recvInfo();
      case 'recv_dir_pick': {
        H.calls.push({ cmd, args });
        const n = H.recvNext; H.recvNext = null;
        if (n === 'busy' || n === 'unusable' || n === 'long') throw n;   // what the app reports (a string)
        if (n) { H.recvDir = n.dir; H.recvStale = !!n.stale; }
        return n ? H.recvInfo() : null;   // nothing set up = the person closed the picker
      }
      case 'recv_dir_reset': H.calls.push({ cmd, args }); H.recvDir = null; H.recvStale = false; return H.recvInfo();
      case 'autostart_get': return { enabled: H.autostart, stale: false };
      case 'autostart_set': H.autostartCalls.push(args.on); H.autostart = args.on; return null;
      // remote restart / return: what the Rust side would do, recorded. The return file survives a page reload (= a restart of the app).
      // DPAPI stand-in: an opaque hex blob (the text is not in it), so a test can tell a protected password from a plain one
      case 'secret_protect': return [...new TextEncoder().encode(args.text)].map((b) => (b ^ 0x5a).toString(16).padStart(2, '0')).join('');
      case 'secret_unprotect': { const h = String(args.data); if (!/^([0-9a-f]{2})+$/.test(h)) return null; return new TextDecoder().decode(new Uint8Array(h.match(/../g).map((x) => parseInt(x, 16) ^ 0x5a))); }
      // the device book file (devices.json in Rust): survives a page reload like the real file survives a restart
      case 'devices_save': (H.deviceSaves ??= []).push(args.text.length); localStorage.setItem('zl.devices', args.text); return null;
      case 'devices_load': return localStorage.getItem('zl.devices');
      case 'return_save': localStorage.setItem('zl.return', args.text); H.returnSaves++; return null;
      case 'return_load': return localStorage.getItem('zl.return');
      case 'trust_save': localStorage.setItem('zl.trust', args.text); H.trustSaves++; return null;
      case 'trust_load': return localStorage.getItem('zl.trust');
      case 'audit_log': H.audit.push(args.line); return null;
      case 'system_restart': H.calls.push({ cmd, args }); return null;
      case 'app_hard_restart': H.calls.push({ cmd, args }); return null;
      case 'watchdog_set': H.calls.push({ cmd, args }); return args.on === true;
      case 'watchdog_pause': H.calls.push({ cmd, args }); return null;
      case 'app_alive': H.alive++; return null;
      // hiding the PC's screen from the room (blackout.rs): black = windows are up; localOff = the owner pressed Ctrl+Alt+Shift+B
      case 'blackout_set': H.calls.push({ cmd, args }); if (args.on && H.blackFail) throw H.blackFail; H.black = args.on; return null;
      case 'blackout_status': { const lo = H.localOff; H.localOff = false; return [H.black, lo]; }
      // session recording (recorder.rs): H.rec = recording now; every picture is kept as (size, first two bytes, width from the JPEG header)
      case 'rec_start': H.calls.push({ cmd, args }); if (H.recFail) throw H.recFail; H.rec = true; H.recStarts++; return '/recordings';
      case 'rec_frame': {
        if (!H.rec) return null;
        const u = new Uint8Array(args); let w = 0;
        for (let i = 2; i + 8 < u.length; ) { if (u[i] !== 0xFF) break; const mk = u[i + 1]; if (mk >= 0xC0 && mk <= 0xC2) { w = (u[i + 7] << 8) | u[i + 8]; break; } i += 2 + ((u[i + 2] << 8) | u[i + 3]); }
        H.recPics.push({ n: u.length, magic: (u[0] << 8) | u[1], w, at: performance.now() });
        return null;
      }
      case 'rec_stop': H.calls.push({ cmd, args }); H.rec = false; return null;
      case 'rec_status': return [H.rec, 0, 0, H.recErr || ''];
      case 'rec_open_folder': H.calls.push({ cmd, args }); return null;
      default: return null;
    }
  };
  const noop = async () => {};
  window.__TAURI__ = { core: { invoke, Channel }, window: { getCurrentWindow: () => ({ unminimize: noop, show: noop, setFocus: noop, requestUserAttention: noop, setFullscreen: noop }) },
    app: { getVersion: async () => '0.0.0-test' }, updater: { check: async () => null } };
})();`;

/* ---------------------------------------------------------------- CDP helpers */
async function openPage(url, cfg) {
  // each page in its OWN window, so neither is a throttled background tab
  const bws = new WebSocket((await (await fetch(`http://127.0.0.1:${CDP}/json/version`)).json()).webSocketDebuggerUrl);
  await new Promise((r, j) => { bws.onopen = r; bws.onerror = () => j(new Error('cdp browser')); });
  const targetId = await new Promise((r) => { bws.onmessage = (ev) => r(JSON.parse(ev.data).result.targetId); bws.send(JSON.stringify({ id: 1, method: 'Target.createTarget', params: { url: 'about:blank', newWindow: true } })); });
  bws.close();
  const t = (await (await fetch(`http://127.0.0.1:${CDP}/json/list`)).json()).find((x) => x.id === targetId);
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = () => j(new Error('cdp')); });
  let id = 0; const waiting = new Map(); const logs = [];
  ws.onmessage = (ev) => {
    const m = JSON.parse(ev.data);
    if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
    else if (m.method === 'Runtime.exceptionThrown') logs.push('EXC ' + (m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text));
    else if (m.method === 'Runtime.consoleAPICalled' && m.params.type === 'error') logs.push('console.error ' + m.params.args.map((a) => a.value ?? a.description).join(' '));
  };
  const call = (method, params = {}) => new Promise((r) => { const n = ++id; waiting.set(n, r); ws.send(JSON.stringify({ id: n, method, params })); });
  await call('Runtime.enable'); await call('Page.enable');
  if (!cfg.noShim) await call('Page.addScriptToEvaluateOnNewDocument', { source: shim(cfg) });   // the phone page has no Tauri
  await call('Page.navigate', { url });
  const ev = async (expr) => { const r = (await call('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true })).result; if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || 'eval failed: ' + expr); return r.result.value; };
  const until = async (expr, ms = 15000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { try { if (await ev(expr)) return true; } catch { /* page not ready */ } await sleep(100); } return false; };
  return { ev, until, logs, close: async () => { try { ws.close(); await fetch(`http://127.0.0.1:${CDP}/json/close/${t.id}`); } catch { /* gone */ } } };
}

async function scenario(label, on, legacyViewer = false) {
  const tag = (s) => `${label}: ${s}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: on, h264: on };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const view = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWPC', stripCaps: legacyViewer });
  try {
    check(tag('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    await view.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    const joined = (await host.until('S.sessions.size === 1 && S.role === "host"')) && (await view.until('S.sessions.size === 1 && S.role === "viewer"'));
    check(tag('session established through the relay'), joined);
    if (!joined) return;
    const vs = 'S.sessions.get(111111111)';
    const hs = 'S.sessions.get(222222222)';
    check(tag('frames arrive (waiting cleared)'), await view.until(`${vs}.waiting === false`));

    if (on && !legacyViewer) {
      check(tag('caps negotiated on both sides'), await host.until(`${hs}.caps.h264 === true && ${hs}.caps.rtc === true`) && await view.until(`${vs}.caps.h264 === true && ${vs}.caps.rtc === true`));
      check(tag('host switched the encoder to H.264 (codec 1)'), await host.until('S.codecApplied === 1'));
      check(tag('viewer decodes H.264 (lastKind 5, frames decoded)'), await view.until(`${vs}.lastKind === 5 && ${vs}.vdec && ${vs}.vdec.stats.decoded > 5`));
      check(tag('direct P2P connection up on both sides'), await view.until(`${vs}.rtc && ${vs}.rtc.state === "direct"`) && await host.until(`${hs}.rtc && ${hs}.rtc.state === "direct"`));
      check(tag('route badge shows direct'), await view.until('document.querySelector("#route-badge").textContent === I18N.ar.route_direct', 4000));
      // video now travels over the data channel, not the relay
      const relay0 = await host.ev('({ ...window.__wsBin })');
      const d0 = await view.ev(`${vs}.vdec.stats.decoded`);
      await sleep(1500);
      const relay1 = await host.ev('({ ...window.__wsBin })');
      const d1 = await view.ev(`${vs}.vdec.stats.decoded`);
      check(tag('video over P2P: decoded frames keep growing'), d1 - d0 >= 5, { d0, d1, vdec: await view.ev(`${vs}.vdec.stats`), hostSent: await host.ev('__H.sent'), rtc: await host.ev(`${hs}.rtc.stats`), needKey: await host.ev(`${hs}.needKey`), cfg: await host.ev('__H.cfg') });
      check(tag('video over P2P: no new frame went through the relay'), (relay1[5] || 0) === (relay0[5] || 0) && (relay1[1] || 0) === (relay0[1] || 0), { relay0, relay1 });
      check(tag('host media channel really sent frames'), (await host.ev(`${hs}.rtc.stats.framesSent`)) > 5);
      // input goes over ctl (and arrives once)
      const in0 = await host.ev('__H.inputs.length');
      await view.ev(`${vs}.sendIn({ k: "mm", x: 0.25, y: 0.75 }); ${vs}.sendIn({ k: "kd", code: "KeyA" }); 1`);
      check(tag('input over P2P reaches the host once'), await host.until(`__H.inputs.length === ${in0 + 2}`), await host.ev('__H.inputs'));
      check(tag('input used the ctl channel'), (await view.ev(`${vs}.rtc.stats.ctlSent`)) >= 2);
      // a viewer cannot make the host do things by lying about who it is
      await view.ev(`${vs}.rtc.sendCtl({ t: "input", from: 999, k: "mm", x: 0.5, y: 0.5 }); 1`);
      check(tag('P2P message carries no identity: still attributed to the real peer'), await host.until(`__H.inputs.length === ${in0 + 3}`));
      // direct path dies -> relay takes over, no human involved
      await host.ev(`${hs}.rtc.pc.close(); 1`);
      const t0 = Date.now();
      check(tag('peer closes its pc: viewer back on the relay within 2 s'), await view.until(`${vs}.rtc === null || ${vs}.rtc.state === "relay"`, 2500), Date.now() - t0);
      check(tag('badge shows relay'), await view.until('document.querySelector("#route-badge").textContent === I18N.ar.route_relay', 3000));
      const dd0 = await view.ev(`${vs}.vdec.stats.decoded`);
      await sleep(1500);
      const relay2 = await host.ev('({ ...window.__wsBin })');
      check(tag('after the fallback video flows over the relay again'), (await view.ev(`${vs}.vdec.stats.decoded`)) - dd0 >= 5 && (relay2[5] || 0) > (relay1[5] || 0), { relay1, relay2 });
      check(tag('route change released input on the host'), (await host.ev('__H.released')) >= 1);
      const in1 = await host.ev('__H.inputs.length');
      await view.ev(`${vs}.sendIn({ k: "mm", x: 0.1, y: 0.1 }); 1`);
      check(tag('input after the fallback goes over the relay'), await host.until(`__H.inputs.length === ${in1 + 1}`));
      // host turns H.264 off: JPEG for everybody, seamlessly
      await host.ev('applyExperimental(S.direct, false); 1');
      check(tag('toggling H.264 off: codec 0 and JPEG frames arrive'), await host.until('S.codecApplied === 0') && await view.until(`${vs}.lastKind === 1`));
      await host.ev('applyExperimental(S.direct, true); 1');
      check(tag('toggling H.264 on again: codec 1 and H.264 frames arrive'), await host.until('S.codecApplied === 1') && await view.until(`${vs}.lastKind === 5`));
      // direct toggled off on the viewer: no PC is kept
      await view.ev('applyExperimental(false, S.h264); 1');
      check(tag('direct toggled off: caps broadcast and no live PC'), await view.until(`${vs}.rtc === null`) && await host.until(`${hs}.caps.rtc === false && ${hs}.rtc === null`));
    } else {
      await sleep(1500);
      if (legacyViewer) check(tag('host (both toggles ON) sees a legacy viewer without caps'), (await host.ev(`${hs}.caps.h264`)) === false && (await host.ev(`${hs}.caps.rtc`)) === false);
      if (!legacyViewer) check(tag('caps say no h264 / no direct'), (await host.ev(`${hs}.caps.rtc`)) === false && (await view.ev(`${vs}.caps.rtc`)) === false);
      check(tag('capture stays JPEG (codec 0 everywhere)'), (await host.ev('__H.cfgLog.every((c) => !c.codec) && S.codecApplied === 0')) === true, await host.ev('__H.cfgLog'));
      check(tag('only kind-1 frames cross the relay'), await host.ev('(window.__wsBin[1] || 0) > 5 && !window.__wsBin[5]'), await host.ev('window.__wsBin'));
      check(tag('no RTCPeerConnection and no VideoDecoder ever created'), (await host.ev('window.__made.pc + window.__made.vd')) === 0 && (legacyViewer || ((await view.ev('window.__made.pc')) === 0 && (await view.ev('window.__made.vd')) === 0)), [await host.ev('window.__made'), await view.ev('window.__made')]);
      check(tag('JPEG pump decoded frames'), (await view.ev(`${vs}.lastKind`)) === 1 && (await view.ev(`${vs}.vdec`)) === null);
      const in0 = await host.ev('__H.inputs.length');
      await view.ev(`${vs}.sendIn({ k: "mm", x: 0.2, y: 0.2 }); 1`);
      check(tag('input over the relay works'), await host.until(`__H.inputs.length === ${in0 + 1}`));
    }
    // teardown on both sides leaves nothing behind
    await view.ev(`endSession(111111111, null); 1`);
    check(tag('viewer ended: host session goes away'), await host.until('S.sessions.size === 0 && S.role === null'));
    check(tag('host capture stopped'), await host.until('__H.ch === null'));
    check(tag('no page errors'), host.logs.length === 0 && view.logs.length === 0, [host.logs, view.logs]);
  } finally {
    await host.close(); await view.close();
  }
}

/* the lock-screen / UAC grant, end to end through the REAL UI and relay (only the Tauri side is faked) */
async function secureScenario() {
  const L = (x) => `secure: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const A = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWA' });
  const B = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 333333333, key: 'w'.repeat(32), name: 'VIEWB' });
  const toastHas = (key) => `[...document.querySelectorAll("#toasts .toast")].some((e) => e.textContent === I18N.ar.${key})`;
  try {
    check(L('three pages online'), (await host.until('S.online')) && (await A.until('S.online')) && (await B.until('S.online')));
    await A.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    await B.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(L('two viewers connected'), await host.until('S.sessions.size === 2') && await A.until('S.role === "viewer"') && await B.until('S.role === "viewer"'));
    const hA = 'S.sessions.get(222222222)', hB = 'S.sessions.get(333333333)', vs = 'S.sessions.get(111111111)';
    await sleep(500);
    check(L('nothing is granted or armed by default'), (await host.ev(`!${hA}.perms.secure && !${hB}.perms.secure && !S.secureArmed && __H.secArm.length === 0 && __H.armCalls.length === 0`)) === true);
    check(L('no viewer has a Ctrl+Alt+Del button without the grant'), (await A.ev('document.querySelector("#btn-sas").hidden')) === true);

    // settings: install is offered only when the build ships the helper, uninstall only when it is installed
    const vis = async () => (await host.ev('JSON.stringify([!document.querySelector("#sec-install").hidden, !document.querySelector("#sec-uninstall").hidden])'));
    await host.ev('refreshSecureSettings(); 1'); await sleep(400);
    check(L('settings: bundled + installed -> both buttons shown'), (await vis()) === '[true,true]', await vis());
    await host.ev('__H.notBundled = true; refreshSecureSettings(); 1'); await sleep(400);
    check(L('settings: not bundled -> no install button'), (await vis()) === '[false,true]', await vis());
    await host.ev('__H.notBundled = false; __H.notInstalled = true; refreshSecureSettings(); 1'); await sleep(400);
    check(L('settings: not installed -> no uninstall button'), (await vis()) === '[true,false]', await vis());
    await host.ev('__H.notInstalled = false; 1');

    // the PC's user declines the UAC prompt: nobody gets anything, the viewer is told
    await host.ev('__H.arm = "declined"; grantSecure([' + hB + '], 15); 1');
    check(L('UAC declined: no grant, viewer told'), await B.until(toastHas('secure_denied_viewer')) && (await host.ev(`${hB}.perms.secure`)) === false && (await host.ev('__H.secArm.length')) === 0);

    // consent given: ONLY the chosen viewer holds the grant
    await host.ev('__H.arm = null; __H.armCalls.length = 0; __H.armLog.length = 0; grantSecure([' + hA + '], 15, true); 1');
    check(L('a grant the person at the PC asked for may show the consent prompt (interactive)'), (await host.ev('__H.armLog[0]?.interactive')) === true);
    check(L('A holds the grant, B does not'), await host.until(`${hA}.perms.secure === true`) && (await host.ev(`${hB}.perms.secure`)) === false && (await host.ev('__H.armCalls[0]')) === 15);
    check(L('A is told and sees the Ctrl+Alt+Del button; B does not'), await A.until(`${vs}.perms.secure === true && !document.querySelector("#btn-sas").hidden`) && (await B.ev('document.querySelector("#btn-sas").hidden')) === true);
    check(L('helper manager started once with a state and a frame channel'), await host.until('__H.secArm.length === 1 && __H.secArm[0].on === true && __H.secArm[0].hasFrame'));
    check(L('host banner shows while armed, with the connecting note until ready'), await host.until('!document.querySelector("#secure-host-banner").hidden'));
    await host.ev('__H.secState.onmessage({ ready: true }); 1');

    // the lock screen comes up
    await host.ev('__H.secureOn = true; __H.secState.onmessage({ desk: "secure" }); 1');
    check(L('A is told "secure", B "protected"'), await A.until(`${vs}.deskState === "secure"`) && await B.until(`${vs}.deskState === "protected"`));
    check(L('B sees the protected look (blurred picture + notice)'), (await B.ev(`${vs}.canvas.classList.contains("protected") && !document.querySelector("#desk-badge").hidden && document.querySelector("#desk-badge").textContent === I18N.ar.desk_protected`)) === true);
    check(L('A sees the secure badge, not blurred'), (await A.ev(`!${vs}.canvas.classList.contains("protected") && document.querySelector("#desk-badge").textContent === I18N.ar.desk_secure`)) === true);
    await sleep(600);
    // the secure frame is 77x55, the normal capture 320x180: the canvas size tells which picture a viewer got
    const b0 = await B.ev(`${vs}.canvas.width`);
    for (let i = 0; i < 6; i++) { await host.ev('__H.emitSecureFrame()'); await sleep(80); }
    check(L('secure-desktop frames reach A'), await A.until(`${vs}.canvas.width === 77 && ${vs}.canvas.height === 55`, 4000), await A.ev(`[${vs}.canvas.width, ${vs}.canvas.height]`));
    await sleep(500);
    check(L('secure-desktop frames NEVER reach B (no grant)'), (await B.ev(`${vs}.canvas.width`)) === b0 && b0 !== 77, { b0, b1: await B.ev(`${vs}.canvas.width`) });

    // the input gate gets the DRIVING viewer's grant with every event (the one authoritative gate is in Rust)
    await B.ev(`${vs}.sendIn({ k: "mm", x: 0.3, y: 0.3 }); 1`);
    check(L('B drives: the event carries secureOk=false'), await host.until('__H.injects.length >= 1') && (await host.ev('__H.injects.at(-1).secureOk')) === false);
    await host.ev('S.controller = null; 1');
    await A.ev(`${vs}.sendIn({ k: "mm", x: 0.6, y: 0.6 }); 1`);
    check(L('A drives: the event carries secureOk=true'), await host.until('__H.injects.length >= 2 && __H.injects.at(-1).secureOk === true'));

    // Ctrl+Alt+Del: A asks, the helper's REAL result comes back to A in Arabic
    await host.ev('S.controller = null; 1');
    await A.ev('document.querySelector("#btn-sas").click(); 1');
    check(L('the SAS request reaches the helper'), await host.until('__H.sasCalls === 1'));
    await host.ev('__H.secState.onmessage({ sas: { ok: false, code: "policy" } }); 1');
    check(L('A is told why it failed (policy), in Arabic'), await A.until(toastHas('sas_fail_policy'), 4000));
    await host.ev('__H.secState.onmessage({ sas: { ok: true, code: "sent" } }); 1');
    check(L('A is told it was sent when it really was'), await A.until(toastHas('sas_done'), 4000));
    await B.ev('send({ t: "ctrl", to: 111111111, op: "sas" }); 1');
    check(L('B (no grant) is refused, helper never called'), await B.until(toastHas('sas_fail_denied'), 4000) && (await host.ev('__H.sasCalls')) === 1);

    // the helper dies / the arming ends: the grant is revoked for everybody and both sides are told
    await host.ev('__H.secState.onmessage({ err: "lost" }); 1');
    check(L('A loses the grant and is told'), await A.until(`${vs}.perms.secure === false && ${vs}.deskState === "user" && ${toastHas('secure_down_viewer')}`, 4000));
    check(L('host: banner gone, helper disarmed, nobody holds the grant'), await host.until(`document.querySelector("#secure-host-banner").hidden && !S.secureArmed && !${hA}.perms.secure && __H.secArm.at(-1).on === false`));
    check(L('the Ctrl+Alt+Del button is gone for A'), await A.until('document.querySelector("#btn-sas").hidden'));
    await host.ev('__H.secureOn = false; 1');
    check(L('no page errors'), host.logs.length === 0 && A.logs.length === 0 && B.logs.length === 0, [host.logs, A.logs, B.logs]);
  } finally {
    await host.close(); await A.close(); await B.close();
  }
}

/* ---------------------------------------------------------------- automatic quality drop (app/ui/adapt.js) */
// The viewer stops acknowledging pictures: the host's real flow control fills up, pictures are skipped for lack of room,
// and after ~5 s the host serves that viewer the "speed" settings, tells it, and the badge appears. Choosing a quality
// by hand ends it. JPEG path only (toggles off).
async function aqScenario() {
  const tag = (x) => `quality drop: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const view = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWPC' });
  const vs = 'S.sessions.get(111111111)', hs = 'S.sessions.get(222222222)';
  try {
    check(tag('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    await view.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(tag('session established'), (await host.until('S.sessions.size === 1 && S.role === "host"')) && (await view.until('S.sessions.size === 1 && S.role === "viewer"')));
    check(tag('frames arrive'), await view.until(`${vs}.waiting === false`));
    check(tag('caps: viewer says aq, host built the rule'), await host.until(`${hs}.caps && ${hs}.caps.aq === true && ${hs}.aq && ${hs}.aq.active === false`));
    check(tag('normal line: stays off'), (await host.ev(`${hs}.aq.active`)) === false && (await view.ev(`${vs}.aq`)) !== true);
    const quality0 = await host.ev('__H.cfgLog.at(-1).quality');
    // the viewer's acknowledgements no longer leave: to the host this is a line that carries almost nothing
    await view.ev('window.__sendTo0 = sendTo; sendTo = (s, m) => (m && m.op === "fa" && window.__noAcks ? undefined : window.__sendTo0(s, m)); window.__noAcks = true; 1');
    check(tag('slow line: the host lowers this viewer within 15 s'), await host.until(`${hs}.aq.active === true`, 15000), await host.ev(`({ w: ${hs}.flow.w, fps: ${hs}.aq.fps() })`));
    const last = await host.ev('__H.cfgLog.at(-1)');
    check(tag('capture now uses the speed settings (q40, scale 0.5, fps <= 15)'), last.quality === 40 && last.scale === 0.5 && last.fps <= 15 && quality0 > 40, { last, quality0 });
    check(tag('viewer was told and shows the badge'), await view.until(`${vs}.aq === true && !document.querySelector("#aq-badge").hidden`, 4000));
    // the person picks a quality: that beats the drop, at once
    await view.ev('window.__noAcks = false; const q = document.querySelector("#quality"); q.value = "quality"; q.dispatchEvent(new Event("change")); 1');
    check(tag('own choice ends it on the host'), await host.until(`${hs}.aq.active === false`, 4000));
    const back = await host.ev('__H.cfgLog.at(-1)');
    check(tag('capture serves the chosen quality again'), back.quality === 80 && back.scale === 1, back);
    check(tag('viewer: notice gone'), await view.until(`${vs}.aq === false && document.querySelector("#aq-badge").hidden`, 4000));
    // switched off in the viewer's settings: caps change, the host drops the rule
    await view.ev('S.autoQuality = false; broadcastCaps(); 1');
    check(tag('setting off: host forgets the rule'), await host.until(`${hs}.caps.aq === false && ${hs}.aq === null`, 4000));
  } finally { await host.close(); await view.close(); }
}

/* ---------------------------------------------------------------- a host that is installing an update (retry by itself) */
// The host refuses every connect with `updating` (S.updating) for a while. The person who asked is told once, and the
// connect is repeated by itself until the host is back: desktop viewer first, then the phone page. A host that never
// comes back ends with the usual error after the last try.
async function updatingScenario() {
  const tag = (x) => `host updating: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const view = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWPC' });
  const phone = await openPage(`http://127.0.0.1:${RELAY}/m/`, { noShim: true });
  const toastText = 'document.body.innerText';
  try {
    check(tag('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    await host.ev('S.updating = true; 1');
    await view.ev('AUTO_RETRY_MS = 1200; 1');
    await view.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(tag('desktop: told that it will retry by itself'), await view.until(`${toastText}.includes(I18N.ar.err_updating_wait)`, 6000));
    check(tag('desktop: no session while the host updates'), (await view.ev('S.sessions.size')) === 0);
    await sleep(3500);
    check(tag('desktop: still waiting, no error shown'), !(await view.ev(`${toastText}.includes(I18N.ar.err_updating)`)) && (await view.ev('S.sessions.size')) === 0);
    await host.ev('S.updating = false; 1');
    check(tag('desktop: connects by itself once the host is back'), (await view.until('S.sessions.size === 1 && S.role === "viewer"', 8000)) && (await host.until('S.sessions.size === 1', 3000)));
    await view.ev('endSession(111111111, null); 1');
    check(tag('desktop: host session gone after the viewer leaves'), await host.until('S.sessions.size === 0', 5000));

    // the host never comes back: a few tries, then the usual message
    await host.ev('S.updating = true; 1');
    await view.ev('UPDATE_TRIES = 2; startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(tag('desktop: gives up after the last try with the usual message'), await view.until(`${toastText}.includes(I18N.ar.err_updating)`, 12000) && (await view.ev('S.sessions.size === 0 && S.pending === null')));

    // the phone page
    await phone.ev('ZProto.UPDATE_RETRY_MS = 1200; document.querySelector("#in-id").value = "111111111"; document.querySelector("#in-pw").value = "TESTPW12"; 1');
    await phone.until('document.querySelector("#conn").dataset.state === "on"', 8000);
    await phone.ev('document.querySelector("#btn-connect").click(); 1');
    check(tag('phone: told that it will retry by itself'), await phone.until('!document.querySelector("#err").hidden && document.querySelector("#err").textContent.length > 10 && document.querySelector("#err").textContent.includes("تلقائياً")', 8000));
    await sleep(3500);
    check(tag('phone: still on the connect screen, button busy'), await phone.ev('!document.querySelector("#connect").hidden && document.querySelector("#btn-connect").disabled'), await phone.ev('document.querySelector("#err").textContent'));
    await host.ev('S.updating = false; 1');
    check(tag('phone: connects by itself once the host is back'), await phone.until('document.querySelector("#connect").hidden && !document.querySelector("#session").hidden', 9000), await phone.ev('document.querySelector("#err").textContent'));
    check(tag('phone: the host saw the session'), await host.until('S.sessions.size === 1', 3000));
  } finally { await host.close(); await view.close(); await phone.close(); }
}

/* ---------------------------------------------------------------- "start with Windows" (opt-in) */
async function autostartScenario() {
  const tag = (x) => `autostart: ${x}`;
  const page = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: 333333333, key: 'a'.repeat(32), name: 'PC', autostartDecided: true });
  const open = async () => { await page.ev('document.querySelector("#btn-settings").click(); 1'); return page.until('document.querySelector("#dlg-settings").open && document.querySelector("#set-autostart") !== null', 4000); };
  const save = async () => { await page.ev('document.querySelector("#dlg-settings").close("save"); 1'); await sleep(300); };
  try {
    check(tag('page online'), await page.until('S.online'));
    check(tag('settings open'), await open());
    check(tag('off by default, switch enabled'), (await page.ev('document.querySelector("#set-autostart").checked')) === false && (await page.ev('document.querySelector("#set-autostart").disabled')) === false);
    await save();
    check(tag('saving without a change does not touch it'), (await page.ev('__H.autostartCalls.length')) === 0);
    await open();
    await page.ev('document.querySelector("#set-autostart").checked = true; 1');
    await save();
    check(tag('switching it on asks the app once'), JSON.stringify(await page.ev('__H.autostartCalls')) === '[true]', await page.ev('__H.autostartCalls'));
    await open();
    check(tag('reopening shows it on (read from the app, not remembered by the page)'), (await page.ev('document.querySelector("#set-autostart").checked')) === true);
    await save();
    check(tag('no repeat call without a change'), (await page.ev('__H.autostartCalls.length')) === 1);
    await open();
    await page.ev('document.querySelector("#set-autostart").checked = false; 1');
    await save();
    check(tag('switching it off asks the app once'), JSON.stringify(await page.ev('__H.autostartCalls')) === '[true,false]', await page.ev('__H.autostartCalls'));
    check(tag('no page errors'), page.logs.length === 0, page.logs);
  } finally { await page.close(); }
}



/* ---------------------------------------------------------------- the folder received files go to (settings) */
async function recvDirScenario() {
  const tag = (x) => `recv folder: ${x}`;
  const page = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: 333333344, key: 'a'.repeat(32), name: 'PC', autostartDecided: true });
  const open = async () => { await page.ev('document.querySelector("#btn-settings").click(); 1'); return page.until('document.querySelector("#dlg-settings").open && document.querySelector("#recv-dir-path") !== null', 4000); };
  const shown = () => page.ev('document.querySelector("#recv-dir-path").textContent');
  const resetHidden = () => page.ev('document.querySelector("#recv-dir-reset").hidden');
  const fallbackHidden = () => page.ev('document.querySelector("#recv-dir-fallback").hidden');
  const pick = async () => { await page.ev('document.querySelector("#recv-dir-pick").click(); 1'); await sleep(400); };
  try {
    check(tag('page online'), await page.until('S.online'));
    check(tag('settings open'), await open());
    check(tag('default: Downloads\\ZakiLink, no reset button, no warning'), (await page.until('document.querySelector("#recv-dir-path").textContent !== ""', 3000)) && (await shown()) === 'C:/Users/x/Downloads/ZakiLink' && (await resetHidden()) === true && (await fallbackHidden()) === true, await shown());
    // the person closes the picker: nothing changes
    await pick();
    check(tag('closing the picker changes nothing'), (await shown()) === 'C:/Users/x/Downloads/ZakiLink' && (await resetHidden()) === true);
    // a real pick
    await page.ev('__H.recvNext = { dir: "D:/Inbox" }; 1');
    await pick();
    check(tag('a picked folder shows <folder>\\ZakiLink and offers the way back'), (await shown()) === 'D:/Inbox/ZakiLink' && (await resetHidden()) === false, await shown());
    check(tag('the page is told where it went (a message)'), await page.until('[...document.querySelectorAll("#toasts .toast")].some((e) => e.textContent.includes("D:/Inbox/ZakiLink"))', 2000));
    // a folder that cannot be used: refused with a message, the earlier choice stays
    await page.ev('__H.recvNext = "unusable"; 1');
    await pick();
    check(tag('an unusable folder is refused with a message'), await page.until('document.querySelector("#toasts .toast.err") !== null', 2000));
    check(tag('...and the earlier choice stays'), (await shown()) === 'D:/Inbox/ZakiLink');
    // reopening reads it from the app, not from the page
    await page.ev('document.querySelector("#dlg-settings").close("save"); 1'); await sleep(300);
    await open();
    check(tag('reopening shows the choice (read from the app)'), await page.until('document.querySelector("#recv-dir-path").textContent === "D:/Inbox/ZakiLink"', 3000));
    // the chosen drive is gone: the app falls back to Downloads and says so
    await page.ev('__H.recvStale = true; 1');
    await page.ev('document.querySelector("#dlg-settings").close("save"); 1'); await sleep(300);
    await open();
    check(tag('a folder that is gone: Downloads is shown, with a warning and the reset button'), await page.until('document.querySelector("#recv-dir-path").textContent === "C:/Users/x/Downloads/ZakiLink" && document.querySelector("#recv-dir-fallback").hidden === false && document.querySelector("#recv-dir-reset").hidden === false', 3000), await shown());
    await page.ev('document.querySelector("#recv-dir-reset").click(); 1');
    check(tag('reset goes back to Downloads, no warning, no reset button'), await page.until('document.querySelector("#recv-dir-path").textContent === "C:/Users/x/Downloads/ZakiLink" && document.querySelector("#recv-dir-reset").hidden === true && document.querySelector("#recv-dir-fallback").hidden === true', 3000), await shown());
    // the rule: no command takes a path from the page
    const calls = await page.ev('JSON.stringify(__H.calls.filter((c) => c.cmd.startsWith("recv_dir")))');
    const list = JSON.parse(calls);
    check(tag('the page asked the app only to pick / reset / read, never with a path'), list.length >= 4 && list.every((c) => c.args === undefined || c.args === null || Object.keys(c.args).length === 0), calls);
    check(tag('no page errors'), page.logs.length === 0, page.logs);
  } finally { await page.close(); }
}

/* ---------------------------------------------------------------- the owner moves the real mouse: the viewer held back is told */
async function ownerBusyScenario() {
  const L = (x) => `owner busy notice: ${x}`;
  const HOSTID = 111111111;   // (the phone stand-in always connects to this id)
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: HOSTID, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  const p = await phone(565656561, 'q'.repeat(31) + '1');
  try {
    check(L('host online'), await host.until('S.online'));
    const a = await p.connect({ pw: 'TESTPW12' });
    check(L('a viewer with control is in'), a.t === 'accept', a);
    p.send({ t: 'hello', to: HOSTID, name: 'P1', caps: {} });
    const before = await host.ev('__H.inputs.length');
    const busy = () => p.inbox.filter((m) => m.t === 'ctrl' && m.op === 'owner_busy').length;
    // nobody at the PC: the pointer is made, nothing is said
    p.send({ t: 'input', to: HOSTID, k: 'mm', x: 0.2, y: 0.2 });
    check(L('nobody at the PC: the move is made'), await host.until(`__H.inputs.length === ${before + 1}`, 3000));
    await sleep(300);
    check(L('...and no notice'), busy() === 0);
    // the person at the PC moves the real mouse: the viewer's moves wait, and it is told once
    await host.ev('__H.localIdle = 0; 1');
    await sleep(400);
    for (let i = 0; i < 5; i++) { p.send({ t: 'input', to: HOSTID, k: 'mm', x: 0.3 + i * 0.01, y: 0.3 }); await sleep(50); }
    const note = await p.take((m) => m.t === 'ctrl' && m.op === 'owner_busy', 4000);
    check(L('the held-back viewer is told (ctrl owner_busy), and the message carries nothing else'), note && Object.keys(note).sort().join() === 'from,op,t', note);
    await sleep(300);
    check(L('five moves, ONE notice (the one taken above; no second one waiting)'), busy() === 0, busy());
    check(L('the held-back moves were not made'), (await host.ev('__H.inputs.length')) === before + 1, await host.ev('__H.inputs.length'));
    // the person stops: the viewer works again, and nothing is said
    await host.ev('__H.localIdle = 1e13; 1');
    await sleep(400);
    p.send({ t: 'input', to: HOSTID, k: 'mm', x: 0.8, y: 0.8 });
    check(L('after the person stopped the move is made again'), await host.until(`__H.inputs.length === ${before + 2}`, 3000));
    check(L('...with no new notice'), busy() === 0);
    // the viewer side (PC app as a viewer): the message shows a notice
    await host.ev('onHostCtrl({ op: "owner_busy" }, { id: 1 }); 1');
    check(L('a PC viewer shows the notice'), await host.until('document.querySelector("#toasts").textContent.includes("صاحب الجهاز بيحرّك الماوس")', 2000));
    // the cursor is looked at by Rust's own thread: switched on while the PC is shared, never asked twice in a row
    const lw = JSON.stringify(await host.ev('__H.localWatch'));
    check(L('Rust\'s cursor-looking thread was switched on once while somebody is connected'), lw === '[true]', lw);
    p.send({ t: 'bye', to: HOSTID, reason: 'closed' });
    check(L('...and switched off when nobody is left'), await host.until('JSON.stringify(__H.localWatch) === "[true,false]"', 4000), await host.ev('JSON.stringify(__H.localWatch)'));
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { p.ws.close(); await host.close(); }
}

/* ---------------------------------------------------------------- the device book: every device stays, passwords kept protected, survives a restart */
async function bookScenario() {
  const L = (x) => `device book: ${x}`;
  const HOST = 111111111, OTHER = 444444444;
  const HOSTPW = 'TESTPW12', NEWPW = 'NEWPW9876', MYPW = 'VIEWERPW1';
  // the host page first, the viewer page last: the pages share one storage, and the viewer's own password must be the one left in it
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: HOSTPW, direct: false, h264: false, id: HOST, key: 'h'.repeat(32), name: 'OFFICEPC', autostartDecided: true });
  const view = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: MYPW, direct: false, h264: false, id: 222222233, key: 'v'.repeat(32), name: 'MYPC', autostartDecided: true });
  const book = () => view.ev('JSON.stringify(JSON.parse(localStorage.getItem("dl.contacts") || "[]"))').then(JSON.parse);
  const file = () => view.ev('localStorage.getItem("zl.devices")');
  const everything = () => view.ev('JSON.stringify(Object.fromEntries(Object.entries(localStorage)))');
  const rows = () => view.ev('[...document.querySelectorAll("#contacts li.contact-row")].map((li) => li.textContent).join("|")');
  const dialogOpen = () => view.ev('document.querySelector("#dlg-password").open');
  const typeAndConnect = async (pw, keep) => {
    await view.until('document.querySelector("#dlg-password").open', 8000);
    await view.ev(`document.querySelector("#pw-input").value = ${JSON.stringify(pw)}; document.querySelector("#pw-save-pw").checked = ${keep}; document.querySelector("#dlg-password").close("connect"); 1`);
  };
  try {
    check(L('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    check(L('empty at the start, and the «clear all» button is hidden'), (await book()).length === 0 && (await view.ev('document.querySelector("#contacts-clear").hidden')) === true);

    // 1. a first connection by typing the password: the dialog has «keep the password» ticked by default, and no «save the device» choice (it is always saved)
    await view.ev(`startConnect("${HOST}"); 1`);
    await view.until('document.querySelector("#dlg-password").open', 8000);
    check(L('the password dialog offers «keep the password», ticked by default'), (await view.ev('document.querySelector("#pw-save-pw").checked')) === true);
    check(L('...and no «save this device» box any more: every device is kept'), (await view.ev('document.querySelector("#pw-save") === null')) === true);
    await typeAndConnect(HOSTPW, true);
    check(L('connected'), await view.until(`S.sessions.get(${HOST})?.role === "viewer"`, 10000));
    check(L('the device is in the book with its name, number and the time of this connection'), await view.until(`JSON.parse(localStorage.getItem("dl.contacts") || "[]").some((c) => c.id === ${HOST} && c.at > 0)`, 4000));
    let b = await book();
    const mine = b.find((c) => c.id === HOST);
    check(L('its name is the one the device gave itself'), mine?.name === 'OFFICEPC', mine);
    check(L('the password is kept, as an opaque protected blob'), /^[0-9a-f]+$/.test(mine?.pwe || '') && mine.pwe.length > 8, mine);
    check(L('the list shows the number, the name and «last connected»'), (await rows()).includes('111 111 111') && (await rows()).includes('OFFICEPC') && (await rows()).includes('آخر اتصال'), await rows());
    check(L('the file Rust keeps has the same book (written at the change)'), JSON.parse(await file() || 'null')?.list?.some((c) => c.id === HOST && c.pwe === mine.pwe), await file());
    check(L('the password is NOWHERE as text: not in the page storage, not in the file, not in any key'), !(await everything()).includes(HOSTPW) && !(await file()).includes(HOSTPW));

    // 2. one click reconnects with nothing typed
    await view.ev(`endSession(${HOST}, null, { notify: true }); 1`);
    check(L('the session ended'), await view.until(`!S.sessions.has(${HOST})`, 6000));
    await view.ev('document.querySelector("#contacts li.contact-row button").click(); 1');
    check(L('ONE click: connected again with no dialog and nothing typed'), await view.until(`S.sessions.get(${HOST})?.role === "viewer"`, 10000) && !(await dialogOpen()));
    check(L('the time of the last connection moved on'), (await book()).find((c) => c.id === HOST).at >= mine.at);

    // 3. the other side changed its password: told, asked for the new one, and the device is NOT deleted
    await view.ev(`endSession(${HOST}, null, { notify: true }); 1`);
    await view.until(`!S.sessions.has(${HOST})`, 6000);
    await host.ev(`S.pw = ${JSON.stringify(NEWPW)}; 1`);
    await view.ev('document.querySelector("#contacts li.contact-row button").click(); 1');
    check(L('the saved password is refused: the dialog opens again by itself'), await view.until('document.querySelector("#dlg-password").open', 12000));
    check(L('...and says the password changed'), (await view.ev('document.querySelector("#password-body").textContent')).includes('تغيّرت'));
    b = await book();
    check(L('the device is still in the book, only its old password is gone'), b.some((c) => c.id === HOST) && !b.find((c) => c.id === HOST).pwe, b);
    await typeAndConnect(NEWPW, true);
    check(L('the new password works and is kept'), await view.until(`S.sessions.get(${HOST})?.role === "viewer" && JSON.parse(localStorage.getItem("dl.contacts")).find((c) => c.id === ${HOST}).pwe`, 10000));
    check(L('...and is not in any storage as text either'), !(await everything()).includes(NEWPW) && !(await file()).includes(NEWPW));

    // 4. pin, edit the name, delete (a second device is added the way a connection would)
    await view.ev(`storeContacts(ZLBook.connected(contacts(), { id: ${OTHER}, name: "HOMEPC", now: Date.now() + 5000 })); 1`);
    check(L('the newest device is on top'), (await rows()).startsWith('444 444 444') || (await rows()).replace(/\s/g, '').startsWith('444444444'), await rows());
    await view.ev(`document.querySelectorAll("#contacts li.contact-row")[1].querySelector(".contact-pin").click(); 1`);
    check(L('pinned: the older device goes to the top and stays there'), (await book())[0].id === HOST && (await book())[0].pin === true, await book());
    await view.ev(`openContactEditor(${HOST}); 1`);
    await view.ev('document.querySelector("#ct-label").value = "Accounting laptop"; document.querySelector("#contact-form button[value=save]").click(); 1');
    check(L('the person\'s own name is kept, with the pin, the time and the password'), await view.until(`JSON.parse(localStorage.getItem("dl.contacts")).find((c) => c.id === ${HOST})?.label === "Accounting laptop"`, 4000));
    b = await book(); const e = b.find((c) => c.id === HOST);
    check(L('...renaming did not lose anything'), e.pin === true && e.pwe && e.at > 0, e);
    check(L('the own name is what the list shows'), (await rows()).includes('Accounting laptop'), await rows());
    await view.ev(`document.querySelectorAll("#contacts li.contact-row")[1].querySelector(".contact-del").click(); 1`);
    check(L('delete: the device is gone from the book and from the file'), await view.until(`!JSON.parse(localStorage.getItem("dl.contacts")).some((c) => c.id === ${OTHER})`, 3000) && !(await file()).includes(String(OTHER)));

    // 5. «forget the password»: the device stays, the password is gone, the dialog does not tick it again
    await view.ev(`endSession(${HOST}, null, { notify: true }); 1`);
    await view.until(`!S.sessions.has(${HOST})`, 6000);
    await view.ev(`openContactEditor(${HOST}); 1`);
    check(L('the editor has a «forget the password» button when one is kept'), (await view.ev('document.querySelector("#ct-pw-forget").hidden')) === false);
    await view.ev('document.querySelector("#ct-pw-forget").click(); 1');
    b = await book();
    check(L('forgotten: no password, the device and its name stay'), b.some((c) => c.id === HOST && c.label === 'Accounting laptop' && !c.pwe && c.npw === true), b);
    check(L('...also in the file'), !JSON.parse(await file()).list.find((c) => c.id === HOST).pwe);
    await view.ev('document.querySelector("#contact-form button[value=cancel]").click(); 1');
    await view.ev('document.querySelector("#contacts li.contact-row button").click(); 1');
    check(L('the next connection asks for the password (nothing saved)'), await view.until('document.querySelector("#dlg-password").open', 10000));
    check(L('...and the «keep» box is NOT ticked again (the person said forget)'), (await view.ev('document.querySelector("#pw-save-pw").checked')) === false);
    await view.ev('document.querySelector("#dlg-password").close("cancel"); 1'); await sleep(300);

    // 6. it all survives a restart of the app (the page is loaded again), and a wiped page storage (the file brings it back)
    await typeAndConnectHelper(view, HOST, NEWPW, true);
    await view.ev(`endSession(${HOST}, null, { notify: true }); 1`);
    await view.until(`!S.sessions.has(${HOST})`, 6000);
    const before = await book();
    await view.ev('location.reload(); 1'); await sleep(800);
    check(L('restart: the page comes back and the book is the same'), await view.until('S.online', 10000) && JSON.stringify(await book()) === JSON.stringify(before), await book());
    await view.ev('localStorage.removeItem("dl.contacts"); localStorage.removeItem("dl.contacts_at"); 1');
    await view.ev('location.reload(); 1'); await sleep(800);
    check(L('the page\'s storage was wiped: the file brings the whole book back, passwords included'), await view.until(`JSON.parse(localStorage.getItem("dl.contacts") || "[]").find((c) => c.id === ${HOST})?.pwe`, 8000) && JSON.stringify(await book()) === JSON.stringify(before), await book());
    await view.ev('document.querySelector("#contacts li.contact-row button").click(); 1');
    check(L('...and one click still connects with the restored password'), await view.until(`S.sessions.get(${HOST})?.role === "viewer"`, 10000) && !(await dialogOpen()));
    await view.ev(`endSession(${HOST}, null, { notify: true }); 1`);
    await view.until(`!S.sessions.has(${HOST})`, 6000);
    // the file was lost instead: the page's copy goes back into it
    await view.ev('localStorage.removeItem("zl.devices"); 1');
    await view.ev('location.reload(); 1'); await sleep(800);
    check(L('the file was lost: the page\'s copy is written back to it'), await view.until('localStorage.getItem("zl.devices") !== null', 8000) && JSON.parse(await file()).list.some((c) => c.id === HOST && c.pwe), await file());

    // 7. «clear all»: asks first, then everything goes (devices, names, passwords), in both copies, and stays gone after a restart
    check(L('«clear all» is shown when there is something'), (await view.ev('document.querySelector("#contacts-clear").hidden')) === false);
    await view.ev('document.querySelector("#contacts-clear").click(); 1');
    check(L('it asks first'), (await view.ev('document.querySelector("#dlg-clear").open')) === true && (await book()).length > 0);
    await view.ev('document.querySelector("#dlg-clear").close("cancel"); 1');
    check(L('cancel changes nothing'), (await book()).length > 0);
    await view.ev('document.querySelector("#contacts-clear").click(); 1');
    await view.ev('document.querySelector("#clear-yes").click(); 1');
    check(L('cleared: no devices, no passwords, in the page and in the file'), await view.until('JSON.parse(localStorage.getItem("dl.contacts") || "[]").length === 0', 4000) && JSON.parse(await file()).list.length === 0, await file());
    check(L('the list is empty again and the button is hidden'), (await view.ev('document.querySelector("#contacts-clear").hidden')) === true && (await view.ev('document.querySelector("#contacts").textContent')) === 'ما في أجهزة بعد — كل جهاز بتتصل فيه بيظهر هون لحاله');
    await view.ev('location.reload(); 1'); await sleep(800);
    check(L('after a restart nothing comes back'), await view.until('S.online', 10000) && (await book()).length === 0, await book());
    check(L('no page errors'), view.logs.length === 0 && host.logs.length === 0, [view.logs, host.logs]);
  } finally { await view.close(); await host.close(); }
}
async function typeAndConnectHelper(view, host, pw, keep) {
  await view.ev(`startConnect("${host}"); 1`);
  await view.until('document.querySelector("#dlg-password").open', 8000);
  await view.ev(`document.querySelector("#pw-input").value = ${JSON.stringify(pw)}; document.querySelector("#pw-save-pw").checked = ${keep}; document.querySelector("#dlg-password").close("connect"); 1`);
  await view.until(`S.sessions.get(${host})?.role === "viewer"`, 10000);
}

/* a stand-in for the Android app: just the relay protocol (shared by the scenarios that talk to a host page like a phone does) */
const mac = async (k, nonce) => {
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(k), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return Buffer.from(await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(nonce))).toString('hex');
};
const phone = async (id, key) => {   // stands in for the Android app: just the relay protocol
  const ws = new WebSocket(`ws://127.0.0.1:${RELAY}`);
  const inbox = [];
  ws.onmessage = (e) => { if (typeof e.data === 'string') inbox.push(JSON.parse(e.data)); };
  await new Promise((r) => { ws.onopen = r; });
  const send = (o) => ws.send(JSON.stringify(o));
  const take = async (pred, ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const i = inbox.findIndex(pred); if (i >= 0) return inbox.splice(i, 1)[0]; await sleep(30); } return null; };
  send({ t: 'register', id, key });
  await take((m) => m.t === 'registered');
  // 'password' or { token }: answers the host's challenge the way the phone does
  const connect = async (answer) => {
    send({ t: 'connect', to: 111111111 });
    const ch = await take((m) => m.t === 'challenge');
    if (!ch) return { error: 'no challenge' };
    send({ t: 'auth', to: 111111111, mac: await mac(answer.trust ? 'TT:' + answer.trust : answer.token ? 'RT:' + answer.token : answer.pw, ch.nonce) });
    return await take((m) => m.t === 'accept' || m.t === 'reject' || m.t === 'bye') ?? { error: 'no answer' };
  };
  return { ws, send, take, connect, inbox };
};

/* ---------------------------------------------------------------- remote restart from the phone, and coming back with the token */
async function returnScenario() {
  const L = (x) => `return: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, helperUnattended: true };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const hasSystemRestart = (force) => host.ev(`__H.calls.filter((c) => c.cmd === "system_restart" && c.args.force === ${force}).length`);
  let p1, p2, p3;
  try {
    check(L('host online'), await host.until('S.online'));
    check(L('the page tells the watcher it is alive, and asks for one'), await host.until('__H.alive >= 1 && __H.calls.some((c) => c.cmd === "watchdog_set" && c.args.on === true)'));
    check(L('autostart is switched on by default, once'), await host.until('__H.autostartCalls.includes(true)'));

    // 1. a phone comes in with the password (unattended mode): accepted, gets a token, the secure grant is requested by itself
    p1 = await phone(444444444, 'p'.repeat(32));
    const acc = await p1.connect({ pw: 'TESTPW12' });
    check(L('phone accepted with control'), acc.t === 'accept' && acc.perms?.control === true, acc);
    check(L('the accept itself never carries the secure grant'), acc.perms?.secure === false, acc);
    const ret = await p1.take((m) => m.t === 'ctrl' && m.op === 'return');
    check(L('host hands the phone a one-time token (64 hex) and a window'), !!ret && /^[0-9a-f]{64}$/.test(ret.token) && ret.minutes === 15, ret);
    check(L('Ctrl+Alt+Del: the secure grant is requested by itself (helper in unattended mode)'), await host.until('__H.armCalls.length === 1'));
    check(L('that request is NOT interactive: a returning/unattended viewer never raises a UAC prompt'), (await host.ev('__H.armLog[0]?.interactive')) === false);
    check(L('...and the phone is told it has it'), !!(await p1.take((m) => m.t === 'desk' && m.state === 'secure_granted')));
    check(L('the token is written to disk, protected, and not in the audit log'), (await host.until('__H.returnSaves >= 1')) && !(await host.ev('__H.audit.join("\\n")')).includes(ret.token));
    check(L('audit: issue + auto-secure recorded'), (await host.ev('__H.audit.join("\\n")')).includes('return issued') && (await host.ev('__H.audit.join("\\n")')).includes('auto-secure'));

    // 2. restart Windows from the phone: answered first, executed after a moment, with force
    p1.send({ t: 'ctrl', to: 111111111, op: 'restart', force: true });
    const ok = await p1.take((m) => m.t === 'ctrl' && m.op === 'restart_ok');
    check(L('restart_ok names what and force, and the window is at least 30 min'), ok?.what === 'pc' && ok.force === true && ok.minutes >= 30 && typeof ok.autostart === 'boolean', ok);
    check(L('no restart before the phone was told'), (await hasSystemRestart(true)) === 0);
    check(L('Windows is restarted with force, with no countdown and no dialog on this PC'), await host.until('__H.calls.some((c) => c.cmd === "system_restart" && c.args.force === true)', 5000) && (await host.ev('document.querySelector("#dlg-incoming").open')) === false);
    p1.send({ t: 'ctrl', to: 111111111, op: 'restart' });
    const rate = await p1.take((m) => m.t === 'ctrl' && m.op === 'restart_denied');
    check(L('a second request within seconds is refused (rate limit)'), rate?.reason === 'rate', rate);
    check(L('audit: request + restart now recorded'), (await host.ev('__H.audit.join("\\n")')).includes('restart pc force=true') && (await host.ev('__H.audit.join("\\n")')).includes('restart pc now'));

    // 3. the PC restarts (the app starts again: page reload), the phone walks back in with the token, nobody at the PC
    const newToken = (await p1.take((m) => m.t === 'ctrl' && m.op === 'return'))?.token ?? ret.token;
    p1.ws.close();
    await host.ev('location.reload(); 1');
    await sleep(500);
    check(L('host back online after the restart'), await host.until('S.online'));
    check(L('the return record survived the restart'), await host.until('S.returns.size === 1'), await host.ev('JSON.stringify({ ls: localStorage.getItem("zl.return"), n: S.returns.size })'));
    p2 = await phone(444444444, 'p'.repeat(32));
    const back = await p2.connect({ token: newToken });
    check(L('the phone comes back with its token: accepted with control + files, secure NOT in the accept'), back.t === 'accept' && back.perms?.control === true && back.perms?.files === true && back.perms?.secure === false, back);
    check(L('...with nobody answering a dialog on this PC'), (await host.ev('document.querySelector("#dlg-incoming").open')) === false);
    check(L('...and the secure grant is requested again by itself'), await host.until('__H.armCalls.length === 1'));
    check(L('audit: return used'), await host.until('__H.audit.some((l) => l.startsWith("return used"))'));
    check(L('the token is used up'), (await host.ev('S.returns.get(444444444)?.token === undefined || S.returns.get(444444444).token !== "' + newToken + '"')) === true);
    const fresh = await p2.take((m) => m.t === 'ctrl' && m.op === 'return');
    check(L('the returning phone gets a NEW token'), !!fresh && fresh.token !== newToken, fresh);

    // 4. the used token is worthless, and so is it for another phone
    p2.ws.close(); await sleep(300);
    p3 = await phone(444444444, 'p'.repeat(32));
    const again = await p3.connect({ token: newToken });
    check(L('the same token a second time -> refused (bad password path)'), again.t === 'reject', again);
    p3.ws.close();
    const other = await phone(555555555, 'q'.repeat(32));
    const stolen = await other.connect({ token: fresh.token });
    check(L('another phone cannot use that token'), stolen.t === 'reject', stolen);
    other.ws.close();

    // 5. the owner's switches: restart off in Settings -> denied; auto Ctrl+Alt+Del off -> no automatic request
    const p4 = await phone(666666666, 'r'.repeat(32));
    await p4.connect({ pw: 'TESTPW12' });
    await host.ev('S.remoteRestart = false; S.restartAt = 0; 1');
    p4.send({ t: 'ctrl', to: 111111111, op: 'restart' });
    const off = await p4.take((m) => m.t === 'ctrl' && m.op === 'restart_denied');
    check(L('"restart" switched off in Settings -> denied, nothing runs'), off?.reason === 'disabled' && (await hasSystemRestart(false)) === 0, off);
    p4.send({ t: 'ctrl', to: 111111111, op: 'restart_app' });
    await host.ev('S.remoteAppRestart = true; S.restartAt = 0; 1');
    p4.send({ t: 'ctrl', to: 111111111, op: 'restart_app' });
    const okApp = await p4.take((m) => m.t === 'ctrl' && m.op === 'restart_ok');
    check(L('"restart the app" -> kill the process (app_hard_restart) after the phone was told'), okApp?.what === 'app' && await host.until('__H.calls.some((c) => c.cmd === "app_hard_restart")', 5000), okApp);
    p4.ws.close(); await sleep(300);
    await host.ev('S.autoSecure = false; 1');
    const armBefore = await host.ev('__H.armCalls.length');
    const p5 = await phone(777777777, 's'.repeat(32));
    await p5.connect({ pw: 'TESTPW12' });
    await sleep(600);
    check(L('auto Ctrl+Alt+Del switched off -> no secure request'), (await host.ev('__H.armCalls.length')) === armBefore);
    p5.ws.close();
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); for (const p of [p1, p2, p3]) { try { p?.ws.close(); } catch { /* gone */ } } }
}


/* ---------------------------------------------------------------- «ثق بهالجهاز»: OFF by default; ON = an approved phone comes back with no dialog; revoked by one click */
async function trustScenario() {
  const L = (x) => `trust: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, helperUnattended: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const dlgOpen = () => host.ev('document.querySelector("#dlg-incoming").open');
  const approve = async () => { check(L('the dialog asks the person at the PC'), await host.until('document.querySelector("#dlg-incoming").open')); await host.ev('document.querySelector("#dlg-incoming").close("accept"); 1'); };
  const setTrust = async (on) => {   // through the real Settings dialog
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open');
    await host.ev(`document.querySelector("#set-trust").checked = ${on}; document.querySelector("#dlg-settings").close("save"); 1`);
    await sleep(300);
  };
  const ps = [];
  const mk = async (id, ch) => { const p = await phone(id, ch.repeat(32)); ps.push(p); return p; };
  try {
    check(L('host online, owner approves by hand (not unattended)'), await host.until('S.online'));
    await host.ev('S.unattended = false; 1');
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open');
    check(L('the switch is OFF by default (and so is the one in Settings)'), (await host.ev('S.trustOn')) === false && (await host.ev('document.querySelector("#set-trust").checked')) === false);
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');

    // 1. OFF = exactly as today: the dialog, no key
    const a = await mk(464646401, 'a');
    const pa = a.connect({ pw: 'TESTPW12' });
    await approve();
    const accA = await pa;
    check(L('OFF: accepted after the dialog, as today'), accA.t === 'accept' && accA.perms?.control === true, accA);
    await sleep(700);
    check(L('OFF: the phone is not offered any key'), (await a.take((m) => m.t === 'ctrl' && m.op === 'trust', 300)) === null && (await host.ev('S.trusted.length')) === 0);
    a.ws.close(); await sleep(300);
    const a2 = await mk(464646401, 'a');
    const pa2 = a2.connect({ pw: 'TESTPW12' });
    check(L('OFF: the same phone again must be approved again'), await host.until('document.querySelector("#dlg-incoming").open'));
    await host.ev('document.querySelector("#dlg-incoming").close("reject"); 1');
    await pa2;
    a2.ws.close();

    // 2. switch it on in Settings
    await setTrust(true);
    check(L('ON: saved in Settings'), (await host.ev('S.trustOn')) === true);
    const b = await mk(464646402, 'b');
    const pb = b.connect({ pw: 'TESTPW12' });
    await approve();
    const accB = await pb;
    check(L('ON: first time still needs the person at the PC'), accB.t === 'accept' && accB.perms?.secure === false, accB);
    const off = await b.take((m) => m.t === 'ctrl' && m.op === 'trust');
    check(L('ON: the phone is handed a long-lived key (64 hex)'), !!off && /^[0-9a-f]{64}$/.test(off.token), off);
    check(L('the key is on disk (protected) and not in the audit log'), (await host.until('__H.trustSaves >= 1')) && !(await host.ev('__H.audit.join("\\n")')).includes(off.token) && (await host.ev('__H.audit.join("\\n")')).includes('trust issued'));
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    check(L('the owner sees the device in Settings, with a revoke button'), await host.until('document.querySelectorAll("#trust-list [data-revoke]").length === 1'));
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');

    // 3. it comes back by itself: no dialog, same control/files, never the secure grant, key not used up and not re-issued
    b.ws.close(); await sleep(400);
    const b2 = await mk(464646402, 'b');
    const back = await b2.connect({ trust: off.token });
    check(L('ON: the phone comes back with the key, no dialog'), back.t === 'accept' && back.perms?.control === true && back.perms?.files === true && back.perms?.secure === false && !(await dlgOpen()), back);
    check(L('audit: trusted device recorded'), await host.until('__H.audit.some((l) => l.startsWith("trusted device in"))'));
    check(L('a trusted entry is not re-issued on every visit'), (await b2.take((m) => m.t === 'ctrl' && m.op === 'trust', 500)) === null && (await host.ev('S.trusted.length')) === 1);

    // 4. another phone cannot use it
    const c = await mk(464646403, 'c');
    const stolen = await c.connect({ trust: off.token });
    check(L('another phone number cannot use the key'), stolen.t === 'reject', stolen);
    c.ws.close();

    // 5. the PC restarts (the app starts again): the key survives
    b2.ws.close();
    await host.ev('location.reload(); 1'); await sleep(500);
    check(L('host back online'), await host.until('S.online'));
    await host.ev('S.unattended = false; 1');
    check(L('the trusted list survived the restart and the switch is still on'), await host.until('S.trusted.length === 1 && S.trustOn === true'), await host.ev('JSON.stringify([localStorage.getItem("zl.trust"), S.trusted.length])'));
    const b3 = await mk(464646402, 'b');
    const again = await b3.connect({ trust: off.token });
    check(L('after the restart the phone still walks in with no dialog'), again.t === 'accept' && !(await dlgOpen()), again);
    b3.ws.close(); await sleep(300);

    // 6. revoke with ONE click
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelectorAll("#trust-list [data-revoke]").length === 1');
    await host.ev('document.querySelector("#trust-list [data-revoke]").click(); 1');
    check(L('one click removes it'), await host.until('S.trusted.length === 0') && await host.until('document.querySelectorAll("#trust-list [data-revoke]").length === 0'));
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');
    check(L('audit: revoked'), await host.until('__H.audit.some((l) => l.startsWith("trust revoked"))'));
    const b4 = await mk(464646402, 'b');
    const gone = await b4.connect({ trust: off.token });
    check(L('revoked: the key is refused'), gone.t === 'reject' && gone.reason === 'bad_password', gone);
    b4.ws.close(); await sleep(300);
    await host.ev('location.reload(); 1'); await sleep(500);
    check(L('revoked stays revoked after a restart'), (await host.until('S.online')) && (await host.ev('S.trusted.length')) === 0);
    await host.ev('S.unattended = false; 1');

    // 7. switching the switch OFF removes every key at once and stops using them
    await setTrust(true);
    const d = await mk(464646404, 'd');
    const pd = d.connect({ pw: 'TESTPW12' });
    await approve(); await pd;
    const offD = await d.take((m) => m.t === 'ctrl' && m.op === 'trust');
    check(L('a fresh key after the revoke'), !!offD && offD.token !== off.token && (await host.ev('S.trusted.length')) === 1);
    d.ws.close(); await sleep(300);
    await setTrust(false);
    check(L('OFF again: all keys removed, nothing stored'), (await host.ev('S.trusted.length')) === 0 && (await host.ev('S.trustOn')) === false && await host.until('(async () => { const d = JSON.parse(localStorage.getItem("zl.trust") || "null")?.d; return !d || (await invoke("secret_unprotect", { data: d })) === "[]"; })()'));
    const d2 = await mk(464646404, 'd');
    const dead = await d2.connect({ trust: offD.token });
    check(L('OFF again: the old key is refused'), dead.t === 'reject', dead);
    d2.ws.close();

    // 8. unattended mode and trust do not mix: a viewer let in with the password gets no long-lived key
    await setTrust(true);
    await host.ev('S.unattended = true; 1');
    const e = await mk(464646405, 'e');
    const accE = await e.connect({ pw: 'TESTPW12' });
    check(L('unattended: accepted by itself and handed no trust key'), accE.t === 'accept' && (await e.take((m) => m.t === 'ctrl' && m.op === 'trust', 500)) === null && (await host.ev('S.trusted.length')) === 0, accE);
    e.ws.close();
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); for (const p of ps) { try { p.ws.close(); } catch { /* gone */ } } }
}

/* ---------------------------------------------------------------- «وضع الخدمة»: one switch for the SYSTEM service (one UAC to install, one to remove). OFF by default. */
async function svcScenario() {
  const L = (x) => `service mode: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const open = async () => {
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open');
    await host.until('document.querySelector("#sec-status").textContent !== "" && document.querySelector("#sec-status").textContent !== I18N.ar.sec_checking');
  };
  const close = () => host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');
  const sw = () => host.ev('document.querySelector("#sec-mode").checked');
  const confirmAs = (v) => host.ev(`window.__confirms = []; window.confirm = (m) => { window.__confirms.push(m); return ${v}; }; 1`);
  try {
    check(L('host online'), await host.until('S.online'));
    // a PC with no service installed
    await host.ev('__H.notInstalled = true; 1');
    await open();
    check(L('OFF by default: the switch is there and unticked, nothing was installed'), (await host.ev('!!document.querySelector("#sec-mode")')) === true && (await sw()) === false && (await host.ev('__H.installCalls.length + __H.uninstallCalls')) === 0);

    // asked, then cancelled: nothing happens
    await confirmAs(false);
    await host.ev('document.querySelector("#sec-mode").click(); 1'); await sleep(400);
    check(L('cancelled at the question: nothing installed, the switch goes back to OFF'), (await host.ev('__H.installCalls.length')) === 0 && (await sw()) === false);
    check(L('the question names the file, its SHA-256, the one UAC and the trade-off'), await host.ev('(() => { const m = window.__confirms[0] || ""; return m.includes("C:/app/zakilink-helper.exe") && m.includes("ab".repeat(32)) && m.includes(I18N.ar.sec_mode_tradeoff_marker); })()'));

    // accepted: ONE install, unattended + the Ctrl+Alt+Del policy, with the digest that was shown
    await confirmAs(true);
    await host.ev('document.querySelector("#sec-mode").click(); 1');
    check(L('ON: exactly one install call, unattended + SAS policy, with the shown digest'), await host.until('__H.installCalls.length === 1') && (await host.ev('JSON.stringify(__H.installCalls[0])')) === JSON.stringify({ unattended: true, sasPolicy: true, expectSha256: 'ab'.repeat(32) }), await host.ev('JSON.stringify(__H.installCalls)'));
    check(L('...and the switch shows ON, the status says unattended'), await host.until('document.querySelector("#sec-mode").checked === true') && await host.until('document.querySelector("#sec-status").textContent.includes(I18N.ar.sec_mode_unattended)'));
    await sleep(300);
    check(L('only one question and one install for one click'), (await host.ev('window.__confirms.length')) === 1 && (await host.ev('__H.installCalls.length')) === 1);

    // off again: ONE uninstall
    await host.ev('document.querySelector("#sec-mode").click(); 1');
    check(L('OFF: exactly one uninstall call, the switch shows OFF'), await host.until('__H.uninstallCalls === 1') && await host.until('document.querySelector("#sec-mode").checked === false'));

    // the UAC window was declined: nothing changes and the person is told
    await host.ev('__H.installResult = "declined"; 1');
    await host.ev('document.querySelector("#sec-mode").click(); 1');
    check(L('UAC declined: the switch stays OFF and the person is told'), await host.until('__H.installCalls.length === 2') && await host.until('document.querySelector("#sec-mode").checked === false') && await host.until(`[...document.querySelectorAll("#toasts .toast")].some((e) => e.textContent === I18N.ar.sec_declined)`));
    await host.ev('__H.installResult = null; 1');

    // the old buttons are exactly as before (install with the two ticks as chosen there)
    await host.ev('__H.notInstalled = true; document.querySelector("#sec-refresh").click(); 1'); await sleep(500);
    await host.ev('document.querySelector("#sec-unattended").checked = false; document.querySelector("#sec-sas").checked = false; document.querySelector("#sec-install").click(); 1');
    check(L('the old «تثبيت الخدمة» button is unchanged: unattended and SAS only if ticked there'), await host.until('__H.installCalls.length === 3') && (await host.ev('JSON.stringify(__H.installCalls[2])')) === JSON.stringify({ unattended: false, sasPolicy: false, expectSha256: 'ab'.repeat(32) }));
    await sleep(400);
    check(L('an attended service is shown as OFF (service mode = the unattended one)'), (await sw()) === false);

    // an existing unattended install is shown truthfully
    await host.ev('__H.notInstalled = false; __H.unattendedNow = true; document.querySelector("#sec-refresh").click(); 1');
    check(L('an already-installed unattended service shows ON'), await host.until('document.querySelector("#sec-mode").checked === true'));
    await close();
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); }
}

/* ---------------------------------------------------------------- «allow before sign-in» (8-3d): hidden until the bridge works, OFF by default, asked first */
async function preloginScenario() {
  const L = (x) => `prelogin switch: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111112, key: 'h'.repeat(32), name: 'HOSTPC' });
  const open = async () => {
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open');
    await host.until('document.querySelector("#sec-status").textContent !== "" && document.querySelector("#sec-status").textContent !== I18N.ar.sec_checking');
  };
  const refresh = async () => { await host.ev('document.querySelector("#sec-refresh").click(); 1'); await sleep(450); };
  const on = () => host.ev('document.querySelector("#sec-prelogin").checked');
  const shown = () => host.ev('(() => { const r = document.querySelector("#sec-prelogin-row"); return !!r && !r.hidden && r.offsetParent !== null; })()');
  const confirmAs = (v) => host.ev(`window.__confirms = []; window.confirm = (m) => { window.__confirms.push(m); return ${v}; }; 1`);
  try {
    check(L('host online'), await host.until('S.online'));
    await host.ev('__H.notInstalled = false; __H.unattendedNow = true; __H.bridgeReady = false; 1');
    await open();
    check(L('hidden while the bridge is not ready (no net process / no bridge / not service mode)'), (await shown()) === false);
    check(L('and nothing was asked of the helper'), (await host.ev('__H.preloginSets.length + __H.preloginClears')) === 0);

    await host.ev('__H.bridgeReady = true; 1'); await refresh();
    check(L('shown when the helper reports the bridge ready, OFF by default'), (await shown()) === true && (await on()) === false);

    // asked first; cancelled: nothing happens
    await confirmAs(false);
    await host.ev('document.querySelector("#sec-prelogin").click(); 1'); await sleep(400);
    check(L('cancelled at the question: nothing sent, the switch goes back to OFF'), (await host.ev('__H.preloginSets.length')) === 0 && (await on()) === false);
    const q = await host.ev('window.__confirms[0] || ""');
    const pw = (q.match(/‏?\b([A-HJ-NP-Z2-9]{4}) ([A-HJ-NP-Z2-9]{4}) ([A-HJ-NP-Z2-9]{4})\b/) || []).slice(1).join('');
    check(L('the question shows the new password (12 characters, no look-alikes) and says what it allows'), pw.length === 12 && q.includes(await host.ev('I18N.ar.prelogin_risk_marker')));

    // accepted: ONE call with this PC's relay, id, key and the very password that was shown
    await confirmAs(true);
    await host.ev('document.querySelector("#sec-prelogin").click(); 1');
    check(L('ON: exactly one set call'), await host.until('__H.preloginSets.length === 1'));
    const a = await host.ev('JSON.stringify(__H.preloginSets[0])');
    const shownPw = (await host.ev('window.__confirms[0]')).match(/([A-HJ-NP-Z2-9]{4}) ([A-HJ-NP-Z2-9]{4}) ([A-HJ-NP-Z2-9]{4})/).slice(1).join('');
    const sent = JSON.parse(a);
    check(L('...with this PC\'s relay, id and key and the password the person saw'), sent.relay === `ws://127.0.0.1:${RELAY}` && sent.id === 111111112 && sent.key === 'h'.repeat(32) && sent.password === shownPw && sent.name === 'HOSTPC', a.replace(/"(key|password)":"[^"]*"/g, '"$1":"…"'));
    check(L('...and the switch shows ON with the status of the net process'), await host.until('document.querySelector("#sec-prelogin").checked === true') && await host.until('document.querySelector("#sec-prelogin-status").textContent === I18N.ar.prelogin_net_online'));
    check(L('the password is not kept anywhere in the page\'s storage'), (await host.ev(`(() => { let t = ''; for (let i = 0; i < localStorage.length; i++) t += localStorage.key(i) + '=' + localStorage.getItem(localStorage.key(i)) + ';'; return t.includes(${JSON.stringify(shownPw)}); })()`)) === false);
    await sleep(300);
    check(L('one question and one call for one click'), (await host.ev('window.__confirms.length')) === 1 && (await host.ev('__H.preloginSets.length')) === 1);

    // off: one clear call, no question
    await host.ev('document.querySelector("#sec-prelogin").click(); 1');
    check(L('OFF: exactly one clear call and the switch shows OFF'), await host.until('__H.preloginClears === 1') && await host.until('document.querySelector("#sec-prelogin").checked === false'));

    // UAC declined: stays OFF, the person is told
    await host.ev('__H.installResult = "declined"; 1');
    await host.ev('document.querySelector("#sec-prelogin").click(); 1');
    check(L('UAC declined: the switch stays OFF and the person is told'), await host.until('__H.preloginSets.length === 2') && await host.until('document.querySelector("#sec-prelogin").checked === false') && await host.until(`[...document.querySelectorAll("#toasts .toast")].some((e) => e.textContent === I18N.ar.sec_declined)`));
    await host.ev('__H.installResult = null; 1');

    // an existing ON state is shown truthfully, and turning service mode off hides the switch again
    await host.ev('__H.preloginOn = true; 1'); await refresh();
    check(L('an already-ON PC shows ON'), (await on()) === true);
    await host.ev('__H.bridgeReady = false; 1'); await refresh();
    check(L('hidden again when the bridge is not ready any more'), (await shown()) === false);
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); }
}

/* ---------------------------------------------------------------- hiding the PC's screen from the room, asked by the phone */
/* ---------------------------------------------------------------- no UAC prompt on update / start (static facts about what ships) */
async function uacScenario() {
  const L = (x) => `uac: ${x}`;
  const root = path.resolve(here, '..');
  const rd = (f) => fs.readFileSync(path.join(root, f), 'utf8');
  const conf = JSON.parse(rd('src-tauri/tauri.conf.json'));
  const nsis = conf.bundle?.windows?.nsis ?? {};
  check(L('the app installs per user (no administrator rights to install or update it)'), !nsis.installMode || nsis.installMode === 'currentUser', nsis);
  check(L('the in-app updater runs the installer passively'), conf.plugins?.updater?.windows?.installMode === 'passive');
  const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.name === 'target' || e.name === 'node_modules') ? [] : e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]);
  const sources = [...walk(path.join(root, 'src-tauri')), ...walk(path.join(root, 'helper'))].filter((f) => /\.(rs|toml|xml|manifest|rc|nsh|nsi|json)$/.test(f));
  const bad = sources.filter((f) => /requireAdministrator|highestAvailable|RequestExecutionLevel\s+admin/i.test(fs.readFileSync(f, 'utf8')) && !f.endsWith('e2e-app.mjs'));
  check(L('no executable asks Windows for administrator rights by manifest'), bad.length === 0, bad);
  check(L('the installer hooks never start anything elevated (runas / ExecShell)'), !/runas|ExecShell/i.test(rd('src-tauri/installer-hooks.nsh')));
  const rs = rd('src-tauri/src/helper_client.rs');
  check(L('the arming prompt can only be raised on behalf of a person (request_arm has an `interactive` flag)'), /pub fn request_arm\(minutes: u32, interactive: bool\)/.test(rs));
  check(L('and the rule is one tested function'), /pub fn may_prompt\(unattended: bool, interactive: bool\) -> bool/.test(rs));
}

async function blankScenario() {
  const L = (x) => `blackout: ${x}`;
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  const audit = () => host.ev('__H.audit.join("\\n")');
  const settings = async (fn) => {
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    await host.ev(fn + '; document.querySelector("#dlg-settings").close("save"); 1');
    await sleep(300);
  };
  const ps = [];
  const join = async (id, key) => { const p = await phone(id, key); ps.push(p); const a = await p.connect({ pw: 'TESTPW12' }); return { p, a }; };
  try {
    check(L('host online'), await host.until('S.online'));
    check(L('ON by default: the setting and its switch'), (await host.ev('S.blankAllowed === true')) === true);
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    check(L('Settings shows the switch ticked'), (await host.ev('document.querySelector("#set-blankout").checked')) === true);
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');

    const { p: p1, a } = await join(444444444, 'p'.repeat(32));
    check(L('phone in with control'), a.t === 'accept' && a.perms?.control === true, a);
    check(L('the host says in `accept` that it knows restart / hide-screen (caps.rc), an optional extra field'), a.caps?.rc === true && a.caps?.rec === true, a.caps);
    p1.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    const on = await p1.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    check(L('on: confirmed to the phone, the black windows are up'), on?.on === true && (await host.ev('__H.black')) === true, on);
    check(L('audit: who hid the screen'), (await audit()).includes('blackout on by'));
    p1.send({ t: 'ctrl', to: 111111111, op: 'blank', on: false });
    const off = await p1.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    check(L('off: the screen is shown again'), off?.on === false && (await host.ev('__H.black')) === false, off);

    // the phone's link is lost while the screen is hidden: lifted at once, nobody waits for it
    await sleep(1700);
    p1.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    await p1.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    check(L('hidden again'), (await host.ev('__H.black')) === true);
    p1.ws.close();
    check(L('link lost -> the screen comes back at once'), await host.until('__H.black === false', 5000));
    check(L('audit: lifted because the link was lost'), (await audit()).includes('blackout off (link lost)'));

    // the person in front of the PC presses the hotkey: back at once, and the phone is told
    await sleep(300);
    const { p: p2 } = await join(555555555, 'q'.repeat(32));
    await sleep(1600);
    p2.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    await host.ev('__H.black = false; __H.localOff = true; 1');
    const st = await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_state', 4000);
    check(L('hotkey: the viewer is told the owner brought it back'), st?.on === false && st.by === 'local', st);
    check(L('audit: hotkey'), (await audit()).includes('blackout off (hotkey)'));

    // the owner switches the option off while the screen is hidden: shown again, the phone told, new requests refused
    await sleep(1600);
    p2.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    await settings('document.querySelector("#set-blankout").checked = false');
    const own = await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_state', 4000);
    check(L('switched off in Settings: screen shown, phone told'), own?.by === 'owner' && (await host.ev('__H.black')) === false, own);
    await sleep(1600);
    p2.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    const den = await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_denied');
    check(L('...and a new request is refused (disabled), nothing is hidden'), den?.reason === 'disabled' && (await host.ev('__H.black')) === false, den);

    // Windows too old: refused, never half done
    await settings('document.querySelector("#set-blankout").checked = true');
    await host.ev('__H.blackFail = "unsupported"; 1');
    await sleep(1600);
    p2.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    const uns = await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_denied');
    check(L('Windows without capture exclusion -> unsupported, the screen is not hidden'), uns?.reason === 'unsupported' && (await host.ev('__H.black')) === false, uns);
    await host.ev('__H.blackFail = null; 1');

    // the viewer ends the session on purpose while hidden: shown again
    await sleep(1600);
    p2.send({ t: 'ctrl', to: 111111111, op: 'blank', on: true });
    await p2.take((m) => m.t === 'ctrl' && m.op === 'blank_ok');
    p2.send({ t: 'bye', to: 111111111, reason: 'closed' });
    check(L('session ended by the viewer -> the screen comes back'), await host.until('__H.black === false', 5000));
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally {
    try { await host.ev('for (const k of ["mv", "mvmax", "mvptr", "mvmode", "mvlbl"]) localStorage.removeItem("dl." + k); 1'); } catch { /* page gone */ }
    await host.close(); for (const p of ps) { try { p.ws.close(); } catch { /* gone */ } }
  }
}


/* ---------------------------------------------------------------- session recording: consent of every viewer, banner first, limits */
async function recScenario() {
  const L = (x) => `recording: ${x}`;
  const HOSTID = 111111111;
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: HOSTID, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  const audit = () => host.ev('__H.audit.join("\\n")');
  const settings = async (fn) => {
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    await host.ev(fn + '; document.querySelector("#dlg-settings").close("save"); 1');
    await sleep(300);
  };
  const ps = [];
  // a viewer: connects, then says what it can do in its hello (caps = null: it never sends one)
  const join = async (id, caps, name = 'Phone') => {
    const p = await phone(id, 'p'.repeat(31) + String(id % 10)); ps.push(p);
    const a = await p.connect({ pw: 'TESTPW12' });
    if (caps) p.send({ t: 'hello', to: HOSTID, name, caps });
    return { p, a, id };
  };
  const recMsg = (p, on, ms = 6000) => p.take((m) => m.t === 'ctrl' && m.op === 'rec' && m.on === on, ms);
  const pics = () => host.ev('__H.recPics.length');
  try {
    check(L('host online'), await host.until('S.online'));
    check(L('OFF by default: the setting, and Settings shows the switch unticked with the default values'), (await host.ev('S.recEnabled === false')) === true);
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    check(L('Settings: unticked, 2 pictures/s, 10-minute files, 2048 MB cap'), (await host.ev('[document.querySelector("#set-rec").checked, document.querySelector("#set-rec-fps").value, document.querySelector("#set-rec-seg").value, document.querySelector("#set-rec-cap").value].join("/")')) === 'false/2/10/2048');
    await host.ev('document.querySelector("#set-rec-open").click(); 1');
    check(L('the "open recordings folder" button reaches the app'), await host.until('__H.calls.some((c) => c.cmd === "rec_open_folder")', 3000));
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');

    // A: a viewer that can show the banner. Recording is OFF: nothing is recorded, nothing is announced.
    const A = await join(444444441, { rec: true });
    check(L('viewer A in with control'), A.a.t === 'accept' && A.a.perms?.control === true, A.a);
    await sleep(1500);
    check(L('off: no recording started, no pictures kept, A is told nothing'), (await host.ev('__H.recStarts')) === 0 && (await pics()) === 0 && !A.p.inbox.some((m) => m.op === 'rec'));

    // the owner turns it on in Settings, with their own numbers
    await settings('document.querySelector("#set-rec").checked = true; document.querySelector("#set-rec-fps").value = "3"; document.querySelector("#set-rec-seg").value = "5"; document.querySelector("#set-rec-cap").value = "500"');
    const on = await recMsg(A.p, true);
    check(L('A is told at once (banner message with since/ago)'), !!on && Number.isFinite(on.since) && on.ago >= 0 && on.ago < 3000, on);
    check(L('the app is asked to record with the Settings values'), await host.until('__H.calls.some((c) => c.cmd === "rec_start" && c.args.fps === 3 && c.args.segmentMin === 5 && c.args.maxMb === 500)', 3000));
    check(L('pictures arrive and they are real JPEGs (raw body from the JPEG start)'), (await host.until('__H.recPics.length >= 3', 6000)) && (await host.ev('__H.recPics.every((p) => p.magic === 0xFFD8)')));
    check(L('the red indicator with the elapsed time and a stop button is up on the PC'), (await host.ev('!document.querySelector("#rec-chip").hidden && /\\d:\\d\\d:\\d\\d/.test(document.querySelector("#rec-chip-text").textContent)')) === true);
    check(L('audit: recording on, setting on'), (await audit()).includes('recording on (') && (await audit()).includes('recording setting on'));
    const n0 = await pics(); await sleep(2000); const n1 = await pics();
    check(L('at most the chosen rate (3/s) is kept although the screen sends 10/s'), n1 - n0 >= 3 && n1 - n0 <= 8, n1 - n0);

    // the lock screen / UAC picture is never kept
    await host.ev('__H.secFrame = { onmessage: onSecureFrame }; S.secureDesk = true; 1');
    await host.ev('__H.emitSecureFrame().then(() => 1)');
    await sleep(1500);
    check(L('secure-desktop frames are not kept (only 320-wide screen pictures; the 77-wide lock-screen one was sent)'), (await host.ev('__H.recPics.length > 0 && __H.recPics.every((p) => p.w === 320)')) === true);
    await host.ev('S.secureDesk = false; 1');

    // B joins: until it says what it can do, nothing is recorded; then it is told as well, and a new file starts
    const starts0 = await host.ev('__H.recStarts');
    const B = await join(444444442, null);
    check(L('a viewer whose hello has not come: recording stops, A is told'), (await host.until('__H.rec === false', 3000)) && !!(await recMsg(A.p, false)));
    const afterStop = await pics(); await sleep(1200);
    check(L('...and no picture is kept while B is unknown'), (await pics()) === afterStop);
    B.p.send({ t: 'hello', to: HOSTID, name: 'Phone B', caps: { rec: true } });
    check(L('B says it shows the banner: recording resumes (new file), both are told'), (await host.until(`__H.rec === true && __H.recStarts === ${starts0 + 1}`, 5000)) && !!(await recMsg(B.p, true)) && !!(await recMsg(A.p, true)));

    // C: an old app / the web page: no banner -> recording stops for as long as it is connected; the owner is told why
    const C = await join(444444443, { v: 2 });
    check(L('a viewer that cannot show the banner stops the recording, A and B are told'), (await host.until('__H.rec === false', 3000)) && !!(await recMsg(A.p, false)) && !!(await recMsg(B.p, false)));
    check(L('the owner is told why on the PC (the reason names the viewer without the banner); audit says recording ended'), (await host.until('S.recWhy === "legacy_viewer" && !document.querySelector("#rec-note").hidden && document.querySelector("#rec-note").textContent.includes("شريط")', 3000)) && (await audit()).includes('recording off (unknown_caps)'));
    const p0 = await pics(); await sleep(1500);
    check(L('nothing is kept while C is there'), (await pics()) === p0);
    C.p.send({ t: 'bye', to: HOSTID, reason: 'closed' });
    check(L('C leaves: recording resumes, A and B are told again'), (await host.until('__H.rec === true', 5000)) && !!(await recMsg(A.p, true)) && !!(await recMsg(B.p, true)));

    // a viewer whose link drops and comes back is told again, with the time already recorded
    await host.ev(`onPeerState({ from: ${A.id}, state: "down" }); 1`);
    await sleep(1300);
    await host.ev(`onPeerState({ from: ${A.id}, state: "up" }); 1`);
    const again = await recMsg(A.p, true);
    check(L('a returning viewer gets the banner message again, with the time recorded so far'), !!again && again.ago >= 1000, again);

    // the owner presses "stop": it is the setting turned off, viewers are told, it does not restart by itself
    await host.ev('document.querySelector("#rec-stop").click(); 1');
    check(L('stop: recording ends, the setting is off, viewers are told'), (await host.until('__H.rec === false && S.recEnabled === false', 3000)) && !!(await recMsg(A.p, false)) && !!(await recMsg(B.p, false)));
    check(L('the indicator goes away and audit says the owner stopped it'), (await host.ev('document.querySelector("#rec-chip").hidden')) === true && (await audit()).includes('switched off by the owner'));
    await sleep(1200);
    check(L('it does not start again by itself'), (await host.ev('__H.rec')) === false);

    // a write error ends it for good and everybody is told
    await settings('document.querySelector("#set-rec").checked = true');
    check(L('switched on again: recording and banner'), (await host.until('__H.rec === true', 5000)) && !!(await recMsg(A.p, true)));
    await host.ev('__H.recErr = "disk full"; 1');
    check(L('a write error: recording stops, viewers are told, the owner sees the reason'), (await host.until('__H.calls.filter((c) => c.cmd === "rec_stop").length >= 3 && document.querySelector("#rec-chip").hidden', 9000)) && !!(await recMsg(A.p, false)) && (await host.ev('document.querySelector("#rec-note").textContent.includes("disk full")')) === true);
    await host.ev('__H.recErr = ""; 1');

    // the app cannot start it: the banner message is taken back at once and nothing is kept
    await host.ev('__H.recFail = "no folder"; 1');
    await settings('document.querySelector("#set-rec").checked = true');
    check(L('start fails: A saw "on" then "off", nothing kept, the owner is told'), !!(await recMsg(A.p, true)) && !!(await recMsg(A.p, false)) && (await host.ev('__H.rec')) === false && (await host.ev('document.querySelector("#rec-note").textContent.includes("no folder")')) === true);
    await host.ev('__H.recFail = null; 1');

    // H.264 pictures are not kept: that mode refuses recording (and says so); back to JPEG it records
    for (const x of [A, B]) x.p.send({ t: 'bye', to: HOSTID, reason: 'closed' });
    await host.until('S.sessions.size === 0', 4000);
    const D = await join(444444449, { rec: true, h264: true });
    await settings('document.querySelector("#set-rec").checked = true; document.querySelector("#set-h264").checked = true');
    await sleep(1500);
    check(L('H.264 on: not recorded, the owner is told'), (await host.ev('__H.rec')) === false && (await host.ev('S.recWhy')) === 'h264' && (await host.ev('document.querySelector("#rec-note").textContent.length > 10')) === true);
    await settings('document.querySelector("#set-h264").checked = false');
    check(L('H.264 off again: recording starts'), await host.until('__H.rec === true', 5000));
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); for (const p of ps) { try { p.ws.close(); } catch { /* gone */ } } }
}

/* the real desktop viewer page (not a stand-in) is the other side: it announces the banner, shows it, and cannot close it */
async function recViewerScenario() {
  const L = (x) => `recording (desktop viewer): ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, autostartDecided: true };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const view = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWPC' });
  try {
    check(L('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    await view.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(L('session established'), (await host.until('S.sessions.size === 1 && S.role === "host"')) && (await view.until('S.sessions.size === 1 && S.role === "viewer" && S.sessions.get(111111111).waiting === false')));
    check(L('the viewer announces the banner in its caps; the host sees it'), await host.until('S.sessions.get(222222222)?.caps?.rec === true'));
    check(L('no banner while nothing is recorded'), (await view.ev('document.querySelector("#rec-viewer").hidden')) === true);
    await host.ev('S.recEnabled = true; recSync(); 1');
    check(L('host records'), await host.until('__H.rec === true', 6000));
    check(L('the viewer shows the banner with a timer'), await view.until('!document.querySelector("#rec-viewer").hidden && /\\d:\\d\\d:\\d\\d/.test(document.querySelector("#rec-viewer-text").textContent)', 4000));
    check(L('nothing on it can be clicked away (no button, no link)'), (await view.ev('document.querySelectorAll("#rec-viewer button, #rec-viewer a").length')) === 0);
    check(L('viewer log says the host records'), (await view.ev('S.sessions.get(111111111).recording === true')) === true);
    await sleep(2500);
    const txt = await view.ev('document.querySelector("#rec-viewer-text").textContent');
    check(L('the timer keeps counting'), /0:00:0[1-9]|0:00:[1-5]\d|0:0[1-9]:/.test(txt), txt);
    await host.ev('S.recEnabled = false; recSync(); 1');
    check(L('host stops: the banner goes'), await view.until('document.querySelector("#rec-viewer").hidden', 4000));
    check(L('no page errors'), host.logs.length === 0 && view.logs.length === 0, [host.logs, view.logs]);
  } finally { await host.close(); await view.close(); }
}


/* ---------------------------------------------------------------- the connection to the relay: time-out, progressive retry, refusal, reason on screen */
async function connScenario() {
  const L = (x) => `connection: ${x}`;
  const { WebSocketServer } = createRequire(import.meta.url)(path.resolve(here, '../../server/node_modules/ws'));
  const BH = RELAY + 10, FAKE = RELAY + 11, SILENT = RELAY + 12;
  const text = (h) => h.ev('document.querySelector("#conn-text").textContent');
  const state = (h) => h.ev('document.querySelector("#conn").dataset.state');
  const I = async (h, k) => h.ev(`window.I18N.ar[${JSON.stringify(k)}]`);

  // 1. a port that accepts the TCP connection and never speaks (a firewall that swallows the handshake): used to stay on "connecting" for ever
  const hole = net.createServer((sock) => { sock.on('error', () => {}); });
  await new Promise((r) => hole.listen(BH, '127.0.0.1', r));
  const h1 = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${BH}`, pw: 'TESTPW12', direct: false, h264: false, id: 222222222, key: 'c'.repeat(32), name: 'CONNPC', autostartDecided: true });
  try {
    check(L('page up, connecting'), await h1.until('document.querySelector("#conn-text")?.textContent.length > 0', 8000));
    await h1.ev('ZLLink.CONNECT_TIMEOUT_MS = 1500; connectWs(); 1');
    check(L('black hole: the attempt is given up (off, not "connecting" for ever)'), await h1.until('document.querySelector("#conn").dataset.state === "off"', 6000), await state(h1));
    const why = await I(h1, 'why_timeout');
    check(L('black hole: the screen says why'), !!why && (await text(h1)).includes(why), await text(h1));
    check(L('black hole: it tries again by itself, more than once'), await h1.until('S.attempt >= 3', 15000), await h1.ev('S.attempt'));
    check(L('black hole: no page errors'), h1.logs.length === 0, h1.logs);
  } finally { await h1.close(); hole.close(); }

  // 2. the relay refuses the registration (bad_register): one fresh identity, then it stops changing it and says so
  const seen = [];
  const fake = new WebSocketServer({ port: FAKE, host: '127.0.0.1' });
  fake.on('connection', (ws) => ws.on('message', (d) => { try { const m = JSON.parse(String(d)); if (m.t === 'register') { seen.push(m.id); ws.send(JSON.stringify({ t: 'error', code: 'bad_register' })); } } catch { /* ignore */ } }));
  const h2 = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${FAKE}`, pw: 'TESTPW12', direct: false, h264: false, id: 333333333, key: 'd'.repeat(32), name: 'CONNPC2', autostartDecided: true });
  try {
    check(L('refused: the screen says the relay refused this device'), await h2.until('document.querySelector("#conn").dataset.state === "off" && document.querySelector("#conn-text").textContent.includes(window.I18N.ar.why_bad_register)', 8000), await text(h2));
    await sleep(4500);
    check(L('refused: one new identity was tried, then the same one (no loop of new numbers)'), new Set(seen).size === 2 && seen.length >= 2, seen);
    check(L('refused: the new identity was stored'), (await h2.ev('S.id === ' + JSON.stringify(seen[1]))) === true, seen);
    check(L('refused: no page errors'), h2.logs.length === 0, h2.logs);
  } finally { await h2.close(); fake.close(); }

  // 3. the relay accepts the socket but never answers `register`
  const quiet = new WebSocketServer({ port: SILENT, host: '127.0.0.1' });
  const h3 = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${SILENT}`, pw: 'TESTPW12', direct: false, h264: false, id: 444444441, key: 'e'.repeat(32), name: 'CONNPC3', autostartDecided: true });
  try {
    await h3.until('document.querySelector("#conn-text")?.textContent.length > 0', 8000);
    await h3.ev('ZLLink.CONNECT_TIMEOUT_MS = 1500; connectWs(); 1');
    check(L('silent relay: given up with the time-out reason'), await h3.until('document.querySelector("#conn").dataset.state === "off" && document.querySelector("#conn-text").textContent.includes(window.I18N.ar.why_timeout)', 6000), await text(h3));
  } finally { await h3.close(); quiet.close(); }
}

/* ---------------------------------------------------------------- the phone's «special keys» panel: every button's messages reach the host's injector, in order */
async function panelScenario() {
  const L = (x) => `special keys panel: ${x}`;
  const HOSTID = 111111111;
  const fixture = JSON.parse(fs.readFileSync(path.resolve(here, '../../mobile/test/fixtures/panel_events.json'), 'utf8'));
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: HOSTID, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  let p;
  try {
    check(L('host online'), await host.until('S.online'));
    p = await phone(444444443, 'p'.repeat(31) + '3');
    const a = await p.connect({ pw: 'TESTPW12' });
    check(L('phone in with control'), a.t === 'accept' && a.perms?.control === true, a);
    for (const b of fixture) {
      await host.ev('__H.inputs.length = 0; 1');
      for (const ev of b.events) p.send({ t: 'input', to: HOSTID, ...ev });
      const ok = await host.until(`__H.inputs.length === ${b.events.length}`, 4000);
      const got = await host.ev('JSON.stringify(__H.inputs)');
      check(L(`${b.button}: the host injects exactly ${b.events.length} events, in the order the phone sent them`), ok && got === JSON.stringify(b.events), got);
    }
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); try { p?.ws.close(); } catch { /* gone */ } }
}



/* ---------------------------------------------------------------- user names (6b): every device has one, connect by name, copy both, change it */
async function accountScenario() {
  const L = (x) => `user names: ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, autostartDecided: true };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC', alias: 'Host-PC' });
  const view = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWPC' });
  try {
    check(L('both pages online'), (await host.until('S.online')) && (await view.until('S.online')));
    check(L('a device with no name made itself one'), (await view.ev('/^zaki-[a-z2-9]{5}$/.test(document.querySelector("#my-user").textContent)')) === true);
    check(L('the chosen name is shown, lower case'), (await host.ev('document.querySelector("#my-user").textContent')) === 'host-pc');
    // unknown name: told, nothing connects
    await view.ev('startConnect("nobody-here"); 1');
    check(L('an unknown name says so'), await view.until('document.querySelector("#toasts").textContent.includes("ما في جهاز بهذا الاسم")', 6000));
    check(L('the connect button is free again'), (await view.ev('document.querySelector("#btn-connect").disabled')) === false);
    // the copy button puts name and password together
    await host.ev('window.__copied = null; Object.defineProperty(navigator, "clipboard", { value: { writeText: async (t) => { window.__copied = t; } }, configurable: true }); document.querySelector("#btn-copy-cred").click(); 1');
    check(L('«copy» puts the name and the password on the clipboard together'), await host.until('window.__copied === "اسم المستخدم: host-pc\\nكلمة السر: TESTPW12"', 3000), await host.ev('window.__copied'));
    // connect with what the copy button made (name + password pasted as one text)
    const pasted = await host.ev('window.__copied');
    await view.ev(`startConnect(${JSON.stringify(pasted)}); 1`);
    check(L('name + password in one text: in, without asking for the password'), (await host.until('S.sessions.size === 1 && S.role === "host"')) && (await view.until('S.sessions.size === 1 && S.role === "viewer" && S.sessions.get(111111111).waiting === false')));
    await view.ev('endSession(111111111, "closed"); 1');
    await host.until('S.sessions.size === 0');
    // by name only (any letter case): the password is asked, then in
    await view.ev('startConnect("HOST-pc"); 1');
    check(L('by name only: the password dialog opens'), await view.until('document.querySelector("#dlg-password").open', 8000));
    // change the name; a taken one is refused and the old one stays
    await view.ev('failPending("x"); 1');   // drop the pending connect to the host: a pair of devices holds one session at a time
    await view.ev('document.querySelector("#btn-edit-user").click(); document.querySelector("#user-input").value = "host-pc"; document.querySelector("#user-form").requestSubmit(); 1');
    check(L('a name somebody holds is refused'), await view.until('document.querySelector("#toasts").textContent.includes("مستعمل")', 5000));
    check(L('and the old name stays'), (await view.ev('/^zaki-/.test(S.alias)')) === true, await view.ev('S.alias + " / " + document.querySelector("#my-user").textContent'));
    await view.ev('document.querySelector("#btn-edit-user").click(); document.querySelector("#user-input").value = "View-PC"; document.querySelector("#user-form").requestSubmit(); 1');
    check(L('a free name is taken'), await view.until('S.alias === "view-pc" && document.querySelector("#my-user").textContent === "view-pc"', 5000));
    await sleep(500);
    await host.ev('startConnect("view-pc"); 1');
    check(L('the other device now finds it by the new name'), await host.until('document.querySelector("#dlg-password").open', 8000));
    check(L('no page errors'), host.logs.length === 0 && view.logs.length === 0, [host.logs, view.logs]);
  } finally { await host.close(); await view.close(); }
}

/* ---------------------------------------------------------------- more than one mouse: several viewers, pointers, who holds the control */
async function multiScenario() {
  const L = (x) => `more than one mouse: ${x}`;
  const HOSTID = 111111111;
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: HOSTID, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  const ps = [];
  const mk = async (id) => { const p = await phone(id, 'p'.repeat(31) + String(id % 10)); ps.push(p); return p; };
  const join = async (id) => { const p = await mk(id); const a = await p.connect({ pw: 'TESTPW12' }); if (a.t === 'accept') p.send({ t: 'hello', to: HOSTID, name: 'P' + (id % 10), caps: { mv: 1 } }); return { p, a, id }; };
  // refused: the host answers `reject` instead of a challenge
  const refused = async (id) => { const p = await mk(id); p.send({ t: 'connect', to: HOSTID }); return p.take((m) => m.t === 'reject' || m.t === 'challenge', 6000); };
  const settings = async (fn) => {
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    await host.ev(fn + '; document.querySelector("#dlg-settings").close("save"); 1');
    await sleep(300);
  };
  const injected = () => host.ev('__H.inputs.length');
  const send = (x, o) => x.p.send({ t: 'input', to: HOSTID, ...o });
  const state = (x, pred = () => true, ms = 4000) => x.p.take((m) => m.t === 'ctrl' && m.op === 'ctl_state' && pred(m), ms);
  try {
    check(L('host online'), await host.until('S.online'));
    // OFF by default: as before (up to 8 viewers), nothing new on the wire
    check(L('OFF by default: the switch is off, the numbers have their defaults'), (await host.ev('JSON.stringify([S.mvEnabled, S.mvMax, S.mvPointers, S.mvMode, S.mvLabels])')) === JSON.stringify([false, 4, true, 'ask', true]));
    const A = await join(454545441);
    check(L('OFF: the first viewer is accepted'), A.a.t === 'accept', A.a);
    const A2 = await join(454545442);
    check(L('OFF: a second viewer is still accepted, exactly as before this feature (the old limit is 8)'), A2.a.t === 'accept', A2.a);
    await sleep(600);
    check(L('OFF: no ctl_state and no new field is ever sent'), ![A, A2].some((x) => x.p.inbox.some((m) => m.op === 'ctl_state' || 'lbl' in m || m.caps?.mv)) && !A.a.caps?.mv && !A2.a.caps?.mv);
    for (const x of [A, A2]) x.p.send({ t: 'bye', to: HOSTID, reason: 'closed' });
    check(L('OFF: both leave, the host has no sessions left'), await host.until('hostSessions().length === 0', 8000));
    for (const x of [A, A2]) x.p.ws.close();
    ps.length = 0;

    // Settings: the switches and numbers exist, are saved and read back
    await host.ev('document.querySelector("#btn-settings").click(); 1');
    await host.until('document.querySelector("#dlg-settings").open', 4000);
    check(L('Settings has the five options (switch, number, switch, mode, switch), at their defaults'), (await host.ev('[document.querySelector("#set-mv").checked, document.querySelector("#set-mvmax").value, document.querySelector("#set-mvptr").checked, document.querySelector("#set-mvmode").value, document.querySelector("#set-mvlbl").checked].join("/")')) === 'false/4/true/ask/true');
    await host.ev('document.querySelector("#dlg-settings").close("cancel"); 1');
    await settings('document.querySelector("#set-mv").checked = true; document.querySelector("#set-mvmax").value = "3"');
    check(L('saved: on, at most 3 viewers'), (await host.ev('[S.mvEnabled, S.mvMax].join("/")')) === 'true/3');

    // ON: three viewers, the fourth refused
    const a = await join(454545441), b = await join(454545442), c = await join(454545443);
    check(L('ON: three viewers are accepted'), [a, b, c].every((x) => x.a.t === 'accept'), [a.a, b.a, c.a]);
    check(L('the accept says the host knows this (caps.mv)'), a.a.caps?.mv === 1, a.a.caps);
    const r4 = await refused(454545444);
    check(L('ON: the fourth is refused (the limit is the number in Settings)'), r4?.t === 'reject' && r4.reason === 'busy', r4);

    // the first viewer holds the control; the others' pointers are visible to everybody
    const st0 = await state(a);
    check(L('the first viewer got the control'), st0?.holder === 454545441 && st0.mode === 'ask' && st0.control === true, st0);
    const in0 = await injected();
    send(a, { k: 'mm', x: 0.25, y: 0.5 });
    send(b, { k: 'mm', x: 0.75, y: 0.5 });
    const cur = await c.p.take((m) => m.t === 'cursors' && m.list.length === 2, 4000);
    const byId = Object.fromEntries((cur?.list ?? []).map((e) => [e.id, e]));
    check(L('the third viewer sees BOTH other pointers, each at its place'), byId[454545441]?.x === 0.25 && byId[454545442]?.x === 0.75, cur);
    check(L('...and not its own'), !byId[454545443], cur);
    check(L('only the holder moved the real mouse'), (await injected()) === in0 + 1, await host.ev('__H.inputs'));
    send(b, { k: 'kd', code: 'KeyA' }); send(b, { k: 'ku', code: 'KeyA' });
    await sleep(500);
    check(L('a viewer that does not hold the control drives nothing (its keys are dropped)'), (await injected()) === in0 + 1);

    // «take control» (mode ask): immediate, everybody is told
    b.p.send({ t: 'ctrl', to: HOSTID, op: 'ctl_take' });
    const sb = await state(b, (m) => m.holder === 454545442);
    const sa = await state(a, (m) => m.holder === 454545442);
    check(L('ask mode: the second viewer takes the control, all are told'), !!sb && !!sa, [sb, sa]);
    const in1 = await injected();
    send(a, { k: 'md', b: 0 }); send(a, { k: 'mu', b: 0 });
    send(b, { k: 'md', b: 0 }); send(b, { k: 'mu', b: 0 });
    check(L('now only the new holder drives'), await host.until(`__H.inputs.length === ${in1 + 2}`, 3000) && (await injected()) === in1 + 2);

    // give it back
    b.p.send({ t: 'ctrl', to: HOSTID, op: 'ctl_release' });
    const rel = await state(c, (m) => m.holder === null);
    check(L('«give the control back»: nobody holds it'), !!rel, rel);
    const in2 = await injected();
    send(b, { k: 'md', b: 0 }); send(a, { k: 'md', b: 0 });
    await sleep(400);
    check(L('nobody holding: nothing is injected'), (await injected()) === in2);

    // host mode: a request goes to the host, which gives it
    await settings('document.querySelector("#set-mvmode").value = "host"');
    const sm = await state(a, (m) => m.mode === 'host');
    check(L('host mode: every viewer is told the mode'), !!sm, sm);
    c.p.send({ t: 'ctrl', to: HOSTID, op: 'ctl_take' });
    await sleep(500);
    check(L('host mode: a request does not take the control'), (await host.ev('S.controller')) === null);
    check(L('host mode: the host sees who asked'), (await host.ev('mvAsked().includes(454545443)')) === true);
    await host.ev('mvGive(454545443); 1');
    const sg = await state(c, (m) => m.holder === 454545443);
    check(L('host mode: the host gives it'), !!sg, sg);
    await host.ev('mvHostTake(); 1');
    const sh = await state(c, (m) => m.holder === null);
    check(L('the host takes the control for itself: viewers are pointers only'), !!sh, sh);

    // per person: watch only
    await host.ev('mvSetControl(454545442, false); 1');
    const sw = await state(b, (m) => m.control === false);
    check(L('the host makes one person watch-only: that person is told'), !!sw, sw);
    await settings('document.querySelector("#set-mvmode").value = "ask"');
    b.p.send({ t: 'ctrl', to: HOSTID, op: 'ctl_take' });
    const den = await b.p.take((m) => m.t === 'ctrl' && m.op === 'ctl_denied', 3000);
    check(L('a watch-only person cannot take it'), den?.reason === 'view_only', den);
    await host.ev('mvSetControl(454545442, true); 1');

    // labels / pointers off
    await settings('document.querySelector("#set-mvlbl").checked = false');
    send(a, { k: 'mm', x: 0.3, y: 0.3 });
    const nl = await c.p.take((m) => m.t === 'cursors' && m.lbl === false, 4000);
    check(L('labels off: the pointer messages say so (lbl:false)'), !!nl, nl);
    await settings('document.querySelector("#set-mvptr").checked = false');
    c.p.inbox.length = 0;
    send(a, { k: 'mm', x: 0.4, y: 0.4 });
    await sleep(700);
    check(L('pointers off: no pointer messages at all'), !c.p.inbox.some((m) => m.t === 'cursors'));

    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); for (const p of ps) { try { p.ws.close(); } catch { /* gone */ } } }
}

/* ---------------------------------------------------------------- more than one mouse: the desktop VIEWER's side (real pages for host and viewers) */
async function mvViewerScenario() {
  const L = (x) => `more than one mouse (viewer): ${x}`;
  const common = { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false };
  const host = await openPage(`http://localhost:${PORT}/index.html`, { ...common, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC' });
  const A = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 222222222, key: 'v'.repeat(32), name: 'VIEWA' });
  const B = await openPage(`http://127.0.0.1:${PORT}/index.html`, { ...common, id: 333333333, key: 'w'.repeat(32), name: 'VIEWB' });
  const hs = 'S.sessions.get(111111111)';
  const toastHas = (key) => `[...document.querySelectorAll("#toasts .toast")].some((e) => e.textContent === I18N.ar.${key})`;
  const take = (x) => x.ev('(() => { const b = document.querySelector("#btn-take"); return b && !b.hidden ? b.textContent.trim() + (b.disabled ? "|disabled" : "") : null; })()');
  const click = (x) => x.ev('document.querySelector("#btn-take").click(); 1');
  try {
    check(L('three pages online'), (await host.until('S.online')) && (await A.until('S.online')) && (await B.until('S.online')));
    // OFF (default): nobody has a take button, nobody is sent any state
    await A.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(L('A connected'), await host.until('S.sessions.size === 1') && await A.until('S.role === "viewer"'));
    await sleep(500);
    check(L('OFF: no take button and no state at the viewer'), (await take(A)) === null && (await A.ev(`${hs}.mv === undefined`)) === true);
    // ON
    await host.ev('S.mvEnabled = true; mvApply(false); 1');
    check(L('ON: the lone viewer holds the control and its button says «give it back»'), await A.until(`(() => { const b = document.querySelector("#btn-take"); return b && !b.hidden && b.dataset.mode === "release"; })()`));
    check(L('...and its note says it is controlling'), await A.until('document.querySelector("#perm-note").textContent === I18N.ar.ctl_you'));
    await B.ev('startConnect(111111111, { pw: "TESTPW12" }); 1');
    check(L('B connected'), await host.until('S.sessions.size === 2') && await B.until('S.role === "viewer"'));
    check(L('B (not the holder) has «take the control»; A still «give it back»'), await B.until('document.querySelector("#btn-take")?.dataset.mode === "take" && !document.querySelector("#btn-take").hidden') && (await A.ev('document.querySelector("#btn-take").dataset.mode')) === 'release');
    check(L('B sees who controls'), await B.until('document.querySelector("#perm-note").textContent.length > 0 && document.querySelector("#perm-note").textContent !== I18N.ar.ctl_you'));
    // B takes it (mode «ask»: at once)
    await click(B);
    check(L('B took it: the host holder is B, B says it controls, A has «take»'), await host.until('S.controller === 333333333') && await B.until('document.querySelector("#btn-take").dataset.mode === "release"') && await A.until('document.querySelector("#btn-take").dataset.mode === "take"'));
    // B gives it back
    await click(B);
    check(L('B gave it back: nobody holds it, both have «take»'), await host.until('S.controller === null') && await B.until('document.querySelector("#btn-take").dataset.mode === "take"') && await A.until('document.querySelector("#btn-take").dataset.mode === "take"'));
    // mode «host»: asking waits for the host
    await host.ev('S.mvMode = "host"; broadcastCtlState(); 1');
    await click(A);
    check(L('mode host: A asked, its button waits (disabled) and the host sees the request'), await A.until('document.querySelector("#btn-take").dataset.mode === "waiting" && document.querySelector("#btn-take").disabled') && (await host.ev('mvAsked().includes(222222222)')) === true);
    await host.ev('mvGive(222222222); 1');
    check(L('the host gave it: A controls'), await A.until('document.querySelector("#btn-take").dataset.mode === "release" && !document.querySelector("#btn-take").disabled'));
    // a viewer made watch-only has no button
    await host.ev('mvSetControl(333333333, false); 1');
    check(L('B made watch-only: no take button'), await B.until('document.querySelector("#btn-take").hidden === true'));
    await host.ev('mvSetControl(333333333, true); 1');
    // a request the host refuses is explained
    await host.ev('mvSetControl(222222222, false); 1');
    await A.ev('sendTo(' + hs + ', { t: "ctrl", op: "ctl_take" }); 1');
    check(L('a request from a watch-only viewer is answered «no» and explained'), await A.until(toastHas('mv_denied_view_only')));
    // labels switched off at the host: no name over the other pointers
    await host.ev('mvSetControl(222222222, true); S.mvLabels = false; broadcastRoster(); 1');
    await B.ev(`${hs}.lastCursors = [{ id: 222222222, x: 0.3, y: 0.3 }]; renderGhosts(${hs}); 1`);
    check(L('labels off at the host: the ghost carries no name'), await B.until(`(() => { const g = ${hs}.ghosts.get(222222222); return !!g && g.lastChild.textContent === ""; })()`));
    // OFF again: everything goes back, the buttons disappear
    await host.ev('S.mvEnabled = false; mvApply(true); 1');
    check(L('switched off: no take button at either viewer'), await A.until('document.querySelector("#btn-take").hidden === true') && await B.until('document.querySelector("#btn-take").hidden === true'));
    await A.ev('sendTo(' + hs + ', { t: "ctrl", op: "ctl_take" }); 1');
    check(L('a take request while it is off is answered and explained'), await A.until(toastHas('mv_denied_off')));
    check(L('no page errors'), host.logs.length === 0 && A.logs.length === 0 && B.logs.length === 0, [host.logs, A.logs, B.logs]);
  } finally {
    try { await host.ev('for (const k of ["mv", "mvmax", "mvptr", "mvmode", "mvlbl"]) localStorage.removeItem("dl." + k); 1'); } catch { /* page gone */ }
    await host.close(); await A.close(); await B.close();
  }
}

/* ---------------------------------------------------------------- the size of the other viewers' pointers (a setting, smaller by default) */
async function ptrScenario() {
  const L = (x) => `pointer size: ${x}`;
  const host = await openPage(`http://localhost:${PORT}/index.html`, { server: `ws://127.0.0.1:${RELAY}`, pw: 'TESTPW12', direct: false, h264: false, id: 111111111, key: 'h'.repeat(32), name: 'HOSTPC', autostartDecided: true });
  const width = () => host.ev('(() => { const g = makeGhost(); document.body.append(g); const w = g.querySelector("svg").getBoundingClientRect().width; g.remove(); return w; })()');
  const openSettings = async () => { await host.ev('document.querySelector("#btn-settings").click(); 1'); await host.until('document.querySelector("#dlg-settings").open', 4000); };
  try {
    check(L('host online'), await host.until('S.online'));
    check(L('default: 60 % of the old size (it was 100 %)'), (await host.ev('S.ptrSize')) === 0.6, await host.ev('S.ptrSize'));
    const w0 = await width();
    check(L('default: the drawn pointer is clearly smaller than the old 16 px'), w0 > 0 && w0 <= 10.5, w0);
    await openSettings();
    check(L('Settings has the slider, at the default, with its limits'), (await host.ev('[document.querySelector("#set-ptrsize").value, document.querySelector("#set-ptrsize").min, document.querySelector("#set-ptrsize").max].join("/")')) === '60/20/200');
    await host.ev('document.querySelector("#set-ptrsize").value = "30"; document.querySelector("#dlg-settings").close("save"); 1');
    await sleep(300);
    check(L('saved: 30 %'), (await host.ev('S.ptrSize')) === 0.3);
    check(L('remembered on this device'), Number(await host.ev('store.get("ptrsize", null)')) === 0.3);
    const w1 = await width();
    check(L('the pointer follows the slider (smaller still)'), w1 > 0 && w1 < w0 - 2, [w0, w1]);
    await openSettings();
    await host.ev('document.querySelector("#set-ptrsize").value = "200"; document.querySelector("#dlg-settings").close("save"); 1');
    await sleep(300);
    const w2 = await width();
    check(L('and larger when asked (200 % = twice the old size)'), w2 >= 31 && w2 <= 33, w2);
    check(L('no page errors'), host.logs.length === 0, host.logs);
  } finally { await host.close(); }
}

/* ---------------------------------------------------------------- main */
await new Promise((r) => server.listen(PORT, '127.0.0.1', r));
const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zl-e2e-'));
const relay = spawn(process.execPath, [path.resolve(here, '../../server/server.js')], { env: { ...process.env, PORT: String(RELAY), HOST: '127.0.0.1', DATA_DIR: dataDir }, stdio: 'ignore' });
fs.mkdirSync(`${WORK}/edge2`, { recursive: true });
const edge = spawn(EDGE, ['--headless=new', `--remote-debugging-port=${CDP}`, `--user-data-dir=${WORK}/edge2`, '--disable-features=WebRtcHideLocalIpsWithMdns',
  '--disable-background-timer-throttling', '--disable-renderer-backgrounding', '--disable-backgrounding-occluded-windows',   // same as the app
  '--no-first-run', '--no-default-browser-check', 'about:blank'], { stdio: 'ignore' });
let code = 2;
try {
  for (let i = 0; i < 100; i++) { try { await fetch(`http://127.0.0.1:${CDP}/json/version`); break; } catch { await sleep(200); } }
  // ONLY=aq / ONLY=updating / ONLY=autostart: just that scenario. ONLY=jpeg: everything that needs no H.264 encoder output (runs on Linux with an empty $H264_OUT/test640.frames).
  if (process.env.ONLY === 'aq') await aqScenario();
  else if (process.env.ONLY === 'updating') await updatingScenario();
  else if (process.env.ONLY === 'autostart') await autostartScenario();
  else if (process.env.ONLY === 'recvdir') await recvDirScenario();
  else if (process.env.ONLY === 'return') await returnScenario();
  else if (process.env.ONLY === 'blank') await blankScenario();
  else if (process.env.ONLY === 'rec') { await recScenario(); await recViewerScenario(); }
  else if (process.env.ONLY === 'conn') await connScenario();
  else if (process.env.ONLY === 'panel') await panelScenario();
  else if (process.env.ONLY === 'multi') await multiScenario();
  else if (process.env.ONLY === 'book') await bookScenario();
  else if (process.env.ONLY === 'ownerbusy') await ownerBusyScenario();
  else if (process.env.ONLY === 'mvview') await mvViewerScenario();
  else if (process.env.ONLY === 'multi+mvview') { await multiScenario(); await mvViewerScenario(); }
  else if (process.env.ONLY === 'ptr') await ptrScenario();
  else if (process.env.ONLY === 'account') await accountScenario();
  else if (process.env.ONLY === 'uac') await uacScenario();
  else if (process.env.ONLY === 'trust') await trustScenario();
  else if (process.env.ONLY === 'svc') await svcScenario();
  else if (process.env.ONLY === 'prelogin') await preloginScenario();
  else {
    if (process.env.ONLY !== 'jpeg') await scenario('toggles ON', true);
    await scenario('toggles OFF (default)', false);
    await scenario('host ON + legacy 0.4.0 viewer', true, true);
    await secureScenario();
    await aqScenario();
    await updatingScenario();
    await autostartScenario();
    await recvDirScenario();
    await returnScenario();
    await blankScenario();
    await recScenario();
    await recViewerScenario();
    await connScenario();
    await panelScenario();
    await accountScenario();
    await multiScenario();
    await bookScenario();
    await ownerBusyScenario();
    await mvViewerScenario();
    await ptrScenario();
    await uacScenario();
    await trustScenario();
    await svcScenario();
    await preloginScenario();
  }
  results.edge = (await (await fetch(`http://127.0.0.1:${CDP}/json/version`)).json()).Browser;
  console.log(JSON.stringify(results, null, 1));
  code = results.pass ? 0 : 1;
} catch (e) {
  console.error(String(e && e.stack || e));
  console.log(JSON.stringify(results, null, 1));
} finally {
  for (const p of [edge, relay]) { try { p.kill(); } catch { /* gone */ } if (process.platform === 'win32' && p.pid) spawnSync('taskkill', ['/PID', String(p.pid), '/T', '/F'], { stdio: 'ignore' }); }
  server.close();
  setTimeout(() => process.exit(code), 300);
}
