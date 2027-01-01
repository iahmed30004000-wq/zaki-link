'use strict';
/* Zaki Link frontend.
 * Rust (src-tauri) provides native capabilities: screen capture, input
 * injection, receiving files. This file owns the network protocol (see
 * server/server.js), the UI and the session state machine.
 *
 * Sessions: a device is either a HOST (any number of viewers at once) or a
 * VIEWER (any number of hosts at once, one tab each). The relay already keeps
 * one session per (viewer, host) pair, so this is all client side. */

const { invoke, Channel } = window.__TAURI__.core;
const appWindow = window.__TAURI__.window.getCurrentWindow();
const $ = (s, r = document) => r.querySelector(s);
const enc = new TextEncoder();
const DEFAULT_SERVER = 'wss://link.zakiai.io';

/* ------------------------------------------------------------------ utils */
const store = {
  get(k, d = null) { try { const v = localStorage.getItem('dl.' + k); return v === null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem('dl.' + k, JSON.stringify(v)); } catch { /* ignore */ } },
};
const rand = (n) => crypto.getRandomValues(new Uint8Array(n));
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, '0')).join('');
const fmtId = (id) => String(id).replace(/(\d{3})(?=\d)/g, '$1 ');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// the last events, for the diagnostics report. Never passwords, keys, chat or clipboard contents.
const EVENTS = [];
function logEvent(type, info = '') {
  EVENTS.push(`${new Date().toISOString().slice(11, 23)} ${type}${info ? ' ' + String(info).slice(0, 160) : ''}`);
  if (EVENTS.length > 400) EVENTS.shift();
}
const t = (k, vars = {}) => (window.I18N.ar[k] ?? k).replace(/\{(\w+)\}/g, (_, v) => vars[v] ?? '');
const fmtSize = (n) => (n < 1024 ? `${n} ${t('u_b')}` : n < 1048576 ? `${(n / 1024).toFixed(1)} ${t('u_kb')}` : n < 1073741824 ? `${(n / 1048576).toFixed(1)} ${t('u_mb')}` : `${(n / 1073741824).toFixed(2)} ${t('u_gb')}`);

function applyI18n() {
  for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
  for (const el of document.querySelectorAll('[data-i18n-title]')) el.title = t(el.dataset.i18nTitle);
  for (const el of document.querySelectorAll('[data-i18n-label]')) el.setAttribute('aria-label', t(el.dataset.i18nLabel));
  for (const el of document.querySelectorAll('[data-i18n-ph]')) el.placeholder = t(el.dataset.i18nPh);
  renderConn(); renderRecent(); renderContacts(); renderSessions(); renderActive();
}

function toast(msg, isErr = false) {
  const el = document.createElement('div');
  el.className = 'toast' + (isErr ? ' err' : '');
  el.textContent = msg;
  $('#toasts').append(el);
  setTimeout(() => el.remove(), isErr ? 5000 : 2500);
}

async function hmacHex(password, nonce) {
  const key = await crypto.subtle.importKey('raw', enc.encode(password), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return hex(await crypto.subtle.sign('HMAC', key, enc.encode(nonce)));
}
const normPw = (s) => s.replace(/\s+/g, '').toUpperCase();
const PW_ALPHABET = 'ABCDEFGHJKMNPQRSTUVWXYZ23456789';
function randomPassword() {
  // rejection sampling to avoid modulo bias
  let out = '';
  while (out.length < 8) {
    for (const b of rand(16)) { if (b < 248 && out.length < 8) out += PW_ALPHABET[b % PW_ALPHABET.length]; }
  }
  return out;
}
function randomId() {
  const n = 100000000 + (new DataView(rand(4).buffer).getUint32(0) % 900000000);
  return n;
}

const QUALITY = {
  speed: { fps: 15, quality: 40, scale: 0.5 },
  balanced: { fps: 24, quality: 55, scale: 0.75 },
  quality: { fps: 30, quality: 80, scale: 1 },
};
const MAX_FILE = 4 * 1024 * 1024 * 1024;
const CHUNK = 64 * 1024;
const SET_MAX_ENTRIES = 2000;          // files + folders in one copied-files set (Rust enforces the same cap)
const MAX_VIEW_SESSIONS = 6;           // hosts one viewer keeps open at once
const BACKGROUND_FPS = 2;              // a tab you are not looking at only needs a trickle
const CONTROL_IDLE_MS = 1200;          // a viewer keeps the real mouse until it has been idle this long
const PALETTE = ['#e8590c', '#1c7ed6', '#2f9e44', '#ae3ec9', '#f08c00', '#0ca678', '#d6336c', '#4263eb'];

/* ------------------------------------------------------------------ state */
const S = {
  ws: null, online: false, wsState: 'off',
  id: store.get('id'), key: store.get('key'), pw: store.get('pw'),
  alias: store.get('alias'), aliasChosen: store.get('aliasChosen', false),   // the user name (6b): a generated one until the person picks his own
  lookups: new Map(),   // viewer: lowercase user name -> { opts, timer } waiting for the relay's answer
  server: store.get('server', DEFAULT_SERVER),
  rotate: store.get('rotate', true), remoteLock: store.get('remotelock', false),
  // remote restart / come back (return-gate.js): the PC's owner decides, ON by default, and can switch each off in Settings
  remoteRestart: store.get('remoterestart', true), remoteAppRestart: store.get('remoteapprestart', true),
  trustOn: store.get('trust', false), trusted: [],   // «ثق بهالجهاز» (trust-gate.js): OFF by default = exactly as before
  autoSecure: store.get('autosecure', true), watchdog: store.get('watchdog', true), returnMin: store.get('returnmin', 15),
  blankAllowed: store.get('blankout', true),   // may a viewer with control hide this PC's screen from the room (blank-gate.js): ON by default, the owner can switch it off
  // session recording (rec-gate.js, recorder.rs): OFF by default, every value comes from Settings
  recEnabled: store.get('rec', false), recFps: store.get('recfps', ZLRec.DEFAULTS.fps), recSegMin: store.get('recseg', ZLRec.DEFAULTS.segmentMin), recCapMb: store.get('reccap', ZLRec.DEFAULTS.capMb),
  // more than one mouse (mv-gate.js): OFF by default, every value comes from Settings
  mvEnabled: store.get('mv', ZLMv.DEFAULTS.enabled) === true, mvMax: ZLMv.limits.max(store.get('mvmax', ZLMv.DEFAULTS.max)), mvPointers: store.get('mvptr', ZLMv.DEFAULTS.pointers) !== false, mvTouch: store.get('mvtouch', ZLMv.DEFAULTS.touch) === true, hostFirst: store.get('hostfirst', true) !== false, hostFirstMs: ZLMv.holdMs(store.get('hostfirstms', ZLMv.HOLD.def)), localLastAt: 0,
  mvMode: ZLMv.normMode(store.get('mvmode', ZLMv.DEFAULTS.mode)), mvLabels: store.get('mvlbl', ZLMv.DEFAULTS.labels) !== false, mvAsks: new Set(), mvHostHeld: false,
  ptrSize: clampPtr(store.get('ptrsize', 0.6)),   // size of the other viewers' pointers, 1 = the old size; Settings, remembered per device
  recOn: false, recSince: 0, recKey: '', recWhy: '', recFailed: false, recErr: '', recLastAt: 0, recPend: null, recTimer: null,
  blankers: new Set(), blankAt: 0,   // the viewers whose black-out is on right now
  returns: new Map(), restartAt: 0,   // viewer id -> { viewer, token, control, files, until } (see ZLReturn)
  unattended: store.get('unattended', false), clipSync: store.get('clipsync', true),
  clipFiles: store.get('clipfiles', false),   // opt-in: every Explorer Ctrl+C would otherwise be offered to the peer
  autoQuality: store.get('autoquality', true),   // a slow line lowers the picture to the "speed" settings for a while (with a notice)
  direct: store.get('direct', false),   // opt-in: peer-to-peer data channel next to the relay (default OFF)
  h264: store.get('h264', false),       // opt-in: H.264 instead of per-frame JPEG when this PC is shared (default OFF)
  ice: [],                              // STUN/TURN list pushed by the relay in `registered` (default none)
  vdecOk: false, h264Sup: null, codecApplied: 0,
  deviceName: 'PC',
  sessions: new Map(),   // peer id -> session (see addSession); every session has its OWN role, so this PC can be
                         // shared with some devices and control others at the same time
  active: null,          // the tab being shown: a viewer session's peer id, or HOST_TAB (this PC is shared)
  // the role of the page on screen (UI only: logic that belongs to the sharing side must ask isHosting() / s.role)
  get role() {
    const tab = this.sessions.get(this.active);
    if (tab?.role === 'viewer') return 'viewer';
    const all = [...this.sessions.values()];
    return all.some((s) => s.role === 'host') ? 'host' : all.length ? 'viewer' : null;
  },
  view: 'home',          // 'home' | 'session'
  room: { chat: [], unread: 0 },   // host: one shared chat room with all viewers
  controller: null, controllerAt: 0, hostMonitor: 0,  // host: who may drive the real mouse/keyboard
  pending: null,         // viewer: { to, nonce, timer, ... } (one handshake at a time)
  hostPending: new Map(),// host: from -> { nonce, timer, authed }
  fails: 0, lockUntil: 0,
  reconnectDelay: 1000, reconnectTimer: null, pingTimer: null, lastPong: 0,
  connTimer: null, attempt: 0, opened: false, connReason: '', regFail: '', regenCount: 0,   // one attempt to reach the relay (link-gate.js)
  linkDown: false, downTimer: null,
  secureArmed: false, secureDesk: false, secureReady: false, sasFrom: null,   // host: secure-desktop helper (lock screen / UAC)
  secureMinutes: 60, secureAsking: false,
  registeredOnce: false,       // false until the relay answered the first `register` of this app instance
  updating: false,             // an update is being installed: this app will exit, so no session may start
  lastBusyAt: Date.now(),      // last time a session or handshake started / ended (an automatic install waits)
  recall: new Map(),           // viewer: id -> { pw, triedAt }, passwords that worked, memory only (automatic reconnect)
  retryTimer: null,
  lastInputAt: 0,              // viewer: last mouse / keyboard event sent (big transfers slow down around it)
  deskLocked: false, capAge: 0, captureRestartAt: 0, captureStartedAt: 0,   // host: lock screen / UAC up, capture health
  serverRtt: null, pingAt: 0,  // time to the relay and back
};

if (!S.id || !S.key) { S.id = randomId(); S.key = hex(rand(16)); store.set('id', S.id); store.set('key', S.key); }
if (!S.pw) { S.pw = randomPassword(); store.set('pw', S.pw); }
if (!ZLAccount.aliasValid(S.alias)) { S.alias = ZLAccount.randomAlias(rand); S.aliasChosen = false; store.set('alias', S.alias); store.set('aliasChosen', false); }

const HOST_TAB = 'host';
const sessionsAs = (role) => [...S.sessions.values()].filter((s) => s.role === role);
const hostSessions = () => sessionsAs('host');       // devices connected to this PC
const viewerSessions = () => sessionsAs('viewer');   // devices this PC is connected to
const isHosting = () => hostSessions().length > 0;
const activeViewer = () => { const a = S.sessions.get(S.active); return a?.role === 'viewer' ? a : null; };
const peerLabel = (s) => { const n = deviceName(s.id, s.name); return fmtId(s.id) + (n ? ` · ${n}` : ''); };

/* ------------------------------------------------------------------ network */
function send(obj) { if (S.ws?.readyState === WebSocket.OPEN) S.ws.send(JSON.stringify(obj)); }
function sendBin(kind, payload, peer) {
  if (S.ws?.readyState !== WebSocket.OPEN) return;
  const out = new Uint8Array(5 + payload.byteLength);
  new DataView(out.buffer).setUint32(0, peer);
  out[4] = kind;
  out.set(payload, 5);
  S.ws.send(out);
}

/* ---- capabilities + direct (P2P) routing ----
 * caps ride as extra fields in accept/hello/caps messages; a 0.4.0 peer ignores them, which is
 * exactly "no h264, no direct". */
const rtcSupported = () => typeof window.ZLDirect === 'function' && window.ZLDirect.supported();
const myCaps = (role = 'host') => ({ v: 2, h264: S.vdecOk, rtc: rtcSupported() && S.direct, echo: true, fa: true, ci: !!window.ZLBulk, aq: S.autoQuality && !!window.ZLAdapt, rec: true, rc: true, ...(role === 'viewer' || S.mvEnabled ? { mv: 1 } : {}) });   // mv: this end understands «take control» / the control state (sent by a host only while the switch is on); rc: this version answers restart / restart_app / blank (an old one ignores them in silence)
const normCaps = (c) => ({ h264: !!c && c.h264 === true, rtc: !!c && c.rtc === true, echo: !!c && c.echo === true, fa: !!c && c.fa === true, ci: !!c && c.ci === true, aq: !!c && c.aq === true, rec: !!c && c.rec === true, rc: !!c && c.rc === true, mv: !!c && c.mv === 1 });
// s.caps stays null ("pending") until the peer's hello/accept/caps says what it can do
function setCaps(s, c) {
  clearTimeout(s.capsTimer); s.capsTimer = null; s.caps = normCaps(c);
  if (s.role === 'host' && s.caps.fa && !s.flow && window.ZLFlow) s.flow = new window.ZLFlow.FrameFlow({ fps: s.cfg?.fps ?? QUALITY.balanced.fps });
  // automatic quality drop: only for a viewer that says it understands the notice (caps.aq) and has flow control
  if (s.role === 'host') { if (s.caps.aq && s.caps.fa && window.ZLAdapt) s.aq ||= new window.ZLAdapt.QualityAdapt(); else s.aq = null; }
  if (s.role === 'host') recSync();   // a viewer that just said whether it can show the "recording" banner
}
const CTL_TYPES = new Set(['input', 'ctrl', 'cursors', 'echo']);
// input / ctrl / cursors take the direct channel when it is open (never both paths); everything else,
// and every fallback, goes over the relay.
function sendTo(s, obj) {
  if (CTL_TYPES.has(obj.t) && s.rtc?.sendCtl(obj)) return;
  send({ ...obj, to: s.id });
}

function connectWs() {
  clearTimeout(S.reconnectTimer);
  if (S.ws) { S.ws.onclose = null; S.ws.close(); }
  clearTimeout(S.connTimer);
  S.attempt++; S.opened = false;
  setWsState('wait');
  let ws;
  try { ws = new WebSocket(S.server); } catch { S.connReason = ZLLink.reasonKey({ stage: 'closed' }); setWsState('off'); scheduleReconnect(); return; }
  ws.binaryType = 'arraybuffer';
  S.ws = ws;
  // an attempt that neither opens nor registers in time is given up (a blocked port or a black hole never says no)
  S.connTimer = setTimeout(() => {
    if (S.ws !== ws || S.wsState === 'on') return;
    logEvent('connect-timeout', `attempt=${S.attempt}`);
    ws.onclose = null; try { ws.close(); } catch { /* already gone */ }
    socketGone(S.regFail || ZLLink.reasonKey({ stage: 'timeout' }));
  }, ZLLink.CONNECT_TIMEOUT_MS);
  ws.onopen = () => { S.opened = true; register(); };
  ws.onmessage = (ev) => {
    if (typeof ev.data === 'string') { try { onText(JSON.parse(ev.data)); } catch (e) { console.error(e); } }
    else onBinary(ev.data);
  };
  ws.onclose = (ev) => {
    logEvent('socket-closed', ev?.code);
    socketGone(S.regFail || ZLLink.reasonKey({ stage: 'closed', opened: S.opened }));
  };
  ws.onerror = () => {};
}
// the socket is gone (closed, or an attempt given up): remember why for the screen, and try again later
function socketGone(reason) {
  clearTimeout(S.connTimer);
  clearInterval(S.pingTimer);
  S.connReason = reason;
  setWsState('off');
  if (S.pending) failPending(t('err_not_connected'));   // a half-done handshake dies with the socket
  cancelAllHostPending();
  // Accepted sessions are NOT ended here: the server keeps them for ~2 minutes
  // and we reconnect in the background (see onLinkDown / onRegistered).
  if (S.sessions.size) onLinkDown();
  scheduleReconnect();
}
// `fresh`: the first registration of this app instance. The relay then drops whatever sessions an earlier
// instance (restarted by an update, or crashed) left open under our number.
const register = () => send({ t: 'register', id: S.id, key: S.key, alias: S.alias, ...(S.registeredOnce ? {} : { fresh: true }) });
function scheduleReconnect() {
  clearTimeout(S.reconnectTimer);
  const jitter = Math.random() * 300;
  S.reconnectTimer = setTimeout(connectWs, S.reconnectDelay + jitter);
  S.reconnectDelay = ZLLink.backoff(S.reconnectDelay, S.sessions.size > 0);
}
function startPing() {
  clearInterval(S.pingTimer);
  S.lastPong = Date.now();
  S.pingTimer = setInterval(() => {
    if (Date.now() - S.lastPong > 60000) { S.ws?.close(); return; } // half-open socket: force a reconnect
    S.pingAt = performance.now();
    send({ t: 'ping' });
  }, 15000);
  S.pingAt = performance.now(); send({ t: 'ping' });
}

/* ---- link state: keep sessions alive across network drops ---- */
function renderLink() {
  const n = $('#link-note');
  const a = activeViewer();
  const msg = S.linkDown ? t('link_down') : a?.peerDown ? t('peer_down') : '';
  n.hidden = !msg; n.textContent = msg;
}
function onLinkDown() {
  if (S.linkDown) return;
  S.linkDown = true;
  failLiveTransfers();
  for (const x of S.sessions.values()) closeDirect(x, false);   // signaling is gone: the next restore starts a fresh attempt
  if (isHosting()) invoke('release_all_input').catch(() => {});
  renderLink();
  clearTimeout(S.downTimer);
  S.downTimer = setTimeout(() => endAll(t('err_conn_lost'), { notify: false, error: true }), 125000);
}
function onLinkRestored() {
  clearTimeout(S.downTimer);
  if (!S.linkDown) return;
  S.linkDown = false;
  for (const x of hostSessions()) if (x.recTold === true) x.recTold = 'stale';   // the viewers are told again (with the time already recorded)
  recSync();
  renderLink();
  toast(t('link_back'));
  refreshStream();
}
function refreshStream() {
  if (isHosting()) { invoke('release_all_input').catch(() => {}); invoke('request_frame').catch(() => {}); broadcastRoster(); for (const s of hostSessions()) sendDeskTo(s.id); }
  if (viewerSessions().length) {
    applyCfgAll();
    for (const s of viewerSessions()) { sendTo(s, { t: 'ctrl', op: 'refresh' }); maybeStartDirect(s); }
  }
}
function onPeerState(m) {
  const s = S.sessions.get(m.from);
  if (!s) return;
  const down = m.state === 'down';
  if (down === s.peerDown) return;
  s.peerDown = down;
  if (s.role === 'host') { hostAudioSync(); applyHostCfg(); if (down) { blankRelease(s.id, 'link lost'); if (s.recTold === true) s.recTold = 'stale'; } recSync(); }
  if (down) {
    s.flow?.flush(); s.unackedSince = 0;
    failLiveTransfers(s.id);
    s.voice?.stop();   // a peer that reconnects starts with voice off: never leave our mic open towards nobody
    if (S.controller === s.id) { S.controller = null; invoke('release_all_input').catch(() => {}); }
    if (s.role === 'host') mvSync();
  }
  renderLink(); renderHostPeers();
  if (!down) {
    if (s.role === 'host') { invoke('request_frame').catch(() => {}); broadcastRoster(); sendDeskTo(s.id); }
    else { sendCfg(s, s.id === S.active && S.view === 'session' ? undefined : BACKGROUND_FPS); sendTo(s, { t: 'ctrl', op: 'refresh' }); }
  }
}
function onRegistered(m) {
  clearTimeout(S.connTimer); S.attempt = 0; S.connReason = ''; S.regFail = ''; S.regenCount = 0;
  S.reconnectDelay = 1000; setWsState('on'); startPing();
  S.ice = Array.isArray(m.ice) ? m.ice.filter((e) => e && typeof e === 'object' && e.urls).slice(0, 4) : [];
  S.registeredOnce = true;
  onAliasAnswer(m);
  logEvent('registered', `relay sessions=${(m.sessions || []).length} local=${S.sessions.size}`);
  const live = new Set(Array.isArray(m.sessions) ? m.sessions : []);
  // The relay still holds sessions this app knows nothing about: it was restarted while they were open.
  // End them, or the other side stares at a frozen picture for ever.
  for (const id of live) if (!S.sessions.has(id)) send({ t: 'bye', to: id, reason: 'restarted' });
  if (S.sessions.size) {
    let first = true;
    for (const id of [...S.sessions.keys()]) {
      if (live.has(id)) continue;
      endSession(id, first ? t('ended_timeout') : null, { notify: false, error: true });
      first = false;
    }
    if (S.sessions.size) onLinkRestored();
  }
}
function setWsState(s) { S.wsState = s; S.online = s === 'on'; renderConn(); }
function renderConn() {
  const el = $('#conn');
  el.dataset.state = S.wsState;
  let txt = t(S.wsState === 'on' ? 'server_on' : S.wsState === 'wait' ? 'server_wait' : 'server_off');
  if (S.wsState === 'wait' && S.attempt > 1) txt += ` (${t('conn_try', { n: S.attempt })})`;
  if (S.wsState === 'off' && S.connReason) txt += ` — ${t(S.connReason)}`;
  $('#conn-text').textContent = txt;
}

/* ------------------------------------------------------------------ dispatch */
function onText(m) {
  switch (m.t) {
    case 'registered': onRegistered(m); break;
    case 'peer': onPeerState(m); break;
    case 'pong': S.pongs = (S.pongs || 0) + 1; S.lastPong = Date.now(); if (S.pingAt) S.serverRtt = Math.round(performance.now() - S.pingAt); S.pingAt = 0; break;
    case 'error': onServerError(m); break;
    case 'offline': if (!retryAuto()) failPending(t('err_offline')); break;
    case 'found': onFound(m); break;
    case 'notfound': onNotFound(m); break;
    case 'alias': onAliasAnswer(m, true); break;
    case 'incoming': onIncoming(m.from); break;
    case 'challenge': onChallenge(m); break;
    case 'auth': onAuth(m); break;
    case 'accept': onAccepted(m); break;
    case 'reject': onRejected(m); break;
    case 'bye': onBye(m); break;
    case 'hello': onHello(m); break;
    case 'roster': onRoster(m); break;
    case 'cursors': onCursors(m); break;
    // ONLY a device connected to this PC may drive it - never one this PC is viewing
    case 'input': { const s = S.sessions.get(m.from); if (s?.role === 'host') onRemoteInput(m, s); break; }
    case 'ctrl': { const s = S.sessions.get(m.from); if (s?.role === 'host') onCtrl(m, s); else if (s?.role === 'viewer') onHostCtrl(m, s); break; }
    case 'desk': onDesk(m); break;
    case 'echo': { const s = S.sessions.get(m.from); if (s?.role === 'viewer') onEcho(m, s); break; }
    case 'aq': { const s = S.sessions.get(m.from); if (s?.role === 'viewer') onAq(m, s); break; }
    case 'rtc': onRtc(m); break;
    case 'caps': onCaps(m); break;
    case 'chat': onChat(m); break;
    case 'clip': onClip(m); break;
    case 'audio': onAudioMsg(m); break;
    case 'voice': onVoiceMsg(m); break;
    case 'file': onFileMsg(m); break;
    case 'blob': onBlobMsg(m); break;
  }
}

function onServerError(m) {
  // the relay answered a user-name lookup with an error (too many lookups): say that, never «old relay»
  if ((m.code === 'rate_limited' || m.code === 'not_registered') && S.lookups.size) {
    for (const w of S.lookups.values()) clearTimeout(w.timer);
    S.lookups.clear(); setConnecting(false);
    return toast(t(m.code === 'rate_limited' ? 'err_rate' : 'err_not_connected'), true);
  }
  if (S.wsState !== 'on' && (m.code === 'id_taken' || m.code === 'bad_register')) {   // the relay refused `register`
    const act = ZLLink.registerError(m.code, S.regenCount);
    logEvent('register-refused', `${m.code} -> ${act}`);
    if (act === 'regenerate') {
      S.regenCount++;
      S.id = randomId(); S.key = hex(rand(16)); store.set('id', S.id); store.set('key', S.key);
      register();
    } else {   // a fresh identity did not help either: stop, say why, and let the slow retry go on
      S.regFail = ZLLink.reasonKey({ stage: 'register', code: m.code });
      clearTimeout(S.connTimer);
      const ws = S.ws; if (ws) { ws.onclose = null; try { ws.close(); } catch { /* gone */ } }
      socketGone(S.regFail);
    }
  } else if (m.code === 'id_taken') {   // (kept) a take-over of a number while connected: take a new one
    S.id = randomId(); S.key = hex(rand(16)); store.set('id', S.id); store.set('key', S.key);
    register();
  } else if (m.code === 'rate_limited') { failPending(t('err_rate')); }
}

function onBinary(buf) {
  if (buf.byteLength < 6) return;
  const from = new DataView(buf).getUint32(0);
  const s = S.sessions.get(from);
  if (!s) return;
  const kind = new Uint8Array(buf)[4];
  if (kind === 1 && s.role === 'viewer') onVideo(s, buf);
  else if (kind === 2) onFileChunk(buf, from);
  else if (kind === 3 && s.role === 'viewer') onAudioPacket(s, buf);
  else if (kind === 5 && s.role === 'viewer') onH264(s, buf);
  else if (kind === 6) onVoicePacket(s, buf);
  else if (kind === 7) s.blobIn?.onChunk(new Uint8Array(buf, 5));
  else if (kind === 4) onClipImage(s, buf).catch(() => {});
}

/* ------------------------------------------------------------------ identity UI */
function renderIdentity() {
  $('#my-id').textContent = fmtId(S.id);
  $('#my-user').textContent = S.alias;
  $('#my-pw').textContent = S.pw;
}
function newPassword() { S.pw = randomPassword(); store.set('pw', S.pw); renderIdentity(); }

/* ------------------------------------------------------------------ viewer: connect */
function startConnect(rawId, opts = {}) {
  // the box takes a number, a user name, or a name + password pasted from somebody's «copy» button (6b)
  const target = ZLAccount.parseTarget(String(rawId));
  if (!target) return toast(t(/^[\d\s]*$/.test(String(rawId)) ? 'err_invalid_id' : 'err_invalid_target'), true);
  if (target.kind === 'creds') { opts = { ...opts, pw: target.password, pasted: true }; }
  if (target.kind === 'alias' || (target.kind === 'creds' && !target.byId)) {
    const alias = target.kind === 'alias' ? target.alias : target.target;
    if (alias === S.alias) return toast(t('err_self'), true);
    if (!S.online) return toast(t('err_not_connected'), true);
    if (S.lookups.has(alias)) return;
    // no answer: ask the relay something every version answers (`ping`). A relay that answers that but not the user name is an OLD one
    // (before user names): say so, instead of blaming the internet.
    const timer = setTimeout(() => {
      S.lookups.delete(alias);
      const before = S.pongs || 0, ws = S.ws;   // only pongs that come after this probe, on this same socket, count
      send({ t: 'ping' });
      setTimeout(() => { if (S.pending || S.lookups.size) return; setConnecting(false); toast(t((S.pongs || 0) > before && S.ws === ws ? 'err_relay_old' : 'err_timeout_lookup'), true); }, 3000);
    }, 8000);
    S.lookups.set(alias, { opts, timer });
    setConnecting(true);
    return send({ t: 'lookup', alias });
  }
  const id = target.kind === 'id' ? target.id : target.target;
  if (id === S.id) return toast(t('err_self'), true);
  if (S.updating) return toast(t('err_updating_self'), true);
  if (!S.online) return toast(t('err_not_connected'), true);
  const have = S.sessions.get(id);
  if (have?.role === 'viewer') { S.active = id; showView('session'); return; }   // already open: just show it
  if (have || S.hostPending.has(id)) return toast(t('err_reverse'), true);      // one session per pair of devices
  if (viewerSessions().length >= MAX_VIEW_SESSIONS) return toast(t('err_max_sessions'), true);
  if (S.pending) return;
  // opts.pw: saved password of a contact -> no password dialog (quick connect)
  if (!opts.auto) clearTimeout(S.retryTimer);   // the person decided something else: stop retrying by ourselves
  S.pending = { to: id, viaAlias: opts.viaAlias || null, nonce: null, pw: opts.pw || null, pwUsed: false, saveAsked: false, savePw: false, typedPw: null,
                pastedPw: opts.pasted && opts.pw ? opts.pw : null, changed: !!opts.changed,
                usedPw: opts.pw || null, fromRecall: !!opts.recall, auto: opts.auto || null, quiet: !!opts.quiet,
                timer: setTimeout(() => { if (!retryAuto()) failPending(t(S.pending && S.pending.nonce ? 'err_timeout_ask' : 'err_timeout_silent')); }, 90000) };
  markBusy();
  setConnecting(true);
  send({ t: 'connect', to: id });
}
// the relay answered «who is this user name?»: go on with the ordinary connect to that number
function onFound(m) {
  const w = S.lookups.get(m.alias); if (!w) return;
  clearTimeout(w.timer); S.lookups.delete(m.alias);
  setConnecting(false);
  if (!Number.isInteger(m.id) || m.id < 100000000 || m.id > 999999999) return toast(t('err_unknown_user'), true);
  if (!m.online) return toast(t('err_offline'), true);
  startConnect(String(m.id), { ...w.opts, viaAlias: m.alias });
}
function onNotFound(m) {
  const key = typeof m.alias === 'string' ? m.alias.trim().toLowerCase() : '';
  const w = S.lookups.get(key); if (!w) return;
  clearTimeout(w.timer); S.lookups.delete(key);
  setConnecting(false);
  toast(t('err_unknown_user'), true);
}
// the relay's word about OUR name (in `registered`, or after we asked to change it)
let aliasAsked = false;   // true while the person's own request to change the name is on its way
function onAliasAnswer(m, answer = false) {
  const asked = answer && aliasAsked; if (answer) aliasAsked = false;
  const had = typeof m.alias === 'string' && m.alias !== '';
  if (had && m.alias !== S.alias) { S.alias = m.alias; store.set('alias', S.alias); }
  const why = m.alias_error || m.error;
  if (why) {
    const chosen = S.aliasChosen || asked;
    if (!had && why === 'taken') {   // the relay holds no name for us and ours was taken: take a fresh generated one, quietly
      S.alias = ZLAccount.randomAlias(rand); S.aliasChosen = false; store.set('alias', S.alias); store.set('aliasChosen', false);
      send({ t: 'alias', alias: S.alias });
    }
    if (chosen) toast(t(why === 'taken' ? 'user_taken' : 'user_bad'), true);
  } else if (asked) toast(t('user_saved'));
  renderIdentity();
}
function changeAlias(raw) {
  const a = ZLAccount.normalizeAlias(raw);
  if (!a) return toast(t('user_bad'), true);
  if (a === S.alias) return;
  if (!S.online) return toast(t('err_not_connected'), true);
  aliasAsked = true; S.aliasChosen = true; S.alias = a; store.set('alias', a); store.set('aliasChosen', true);
  send({ t: 'alias', alias: a });
  renderIdentity();
}
function setConnecting(on) {
  const b = $('#btn-connect');
  b.disabled = on;
  b.textContent = on ? t('connecting') : t('connect');
}
function failPending(msg) {
  if (!S.pending) return;
  clearTimeout(S.pending.timer);
  const to = S.pending.to;
  S.pending = null;
  setConnecting(false);
  if ($('#dlg-password').open) $('#dlg-password').close('cancel-silent');
  send({ t: 'bye', to, reason: 'cancel' });
  toast(msg, true);
}

function onChallenge(m) {
  if (!S.pending || m.from !== S.pending.to || typeof m.nonce !== 'string') return;
  S.pending.nonce = m.nonce;
  // a device that trusts us gave a key: answer with it first, no dialog and no password (a refused key falls back to the password, see
  // onRejected); a key that cannot be read falls back at once
  const known = contacts().find((c) => c.id === m.from);
  if (known?.tte && !S.pending.ttTried) {
    const pend = S.pending; pend.ttTried = true;
    invoke('secret_unprotect', { data: known.tte }).then(async (tok) => {
      if (S.pending !== pend) return;
      if (!ZLTrust.validToken(tok)) return answerWithPassword(m);
      const mac = await hmacHex(ZLTrust.macKey(tok), m.nonce);
      if (S.pending !== pend) return;
      pend.ttUsed = true;   // only now: the key really went out
      send({ t: 'auth', to: pend.to, mac });
      $('#btn-connect').textContent = t('waiting_accept');
    }).catch(() => { if (S.pending === pend) answerWithPassword(m); });
    return;
  }
  answerWithPassword(m);
}
function answerWithPassword(m) {
  if (!S.pending || m.from !== S.pending.to) return;
  if (S.pending.pw) { // saved contact: answer the challenge without asking
    const pend = S.pending; pend.pwUsed = true;
    hmacHex(normPw(pend.pw), m.nonce).then((mac) => {
      if (S.pending !== pend) return;
      send({ t: 'auth', to: pend.to, mac });
      $('#btn-connect').textContent = t('waiting_accept');
    });
    return;
  }
  showPasswordDialog(m);
}
function showPasswordDialog(m) {
  if (!S.pending || m.from !== S.pending.to) return;
  // when the person typed a name, the dialog shows which number it turned out to be: a look-alike name is seen here
  $('#password-body').textContent = S.pending?.changed ? t('password_body_changed', { id: fmtId(m.from) }) : S.pending?.viaAlias ? t('password_body_alias', { name: S.pending.viaAlias, id: fmtId(m.from) }) : t('password_body', { id: fmtId(m.from) });
  const input = $('#pw-input');
  input.value = '';
  const known = contacts().find((c) => c.id === m.from);
  $('#pw-save-pw').checked = !known?.npw;   // kept by default; a device whose password the person said «forget» is not ticked again
  $('#dlg-password').showModal();
}
$('#dlg-password').addEventListener('close', async () => {
  const dlg = $('#dlg-password');
  const rv = dlg.returnValue; dlg.returnValue = '';
  if (!S.pending || !S.pending.nonce) return;
  if (rv === 'connect') {
    const pw = normPw($('#pw-input').value);
    $('#pw-input').value = '';
    S.pending.saveAsked = true;
    S.pending.savePw = $('#pw-save-pw').checked;
    S.pending.typedPw = S.pending.savePw ? pw : null; // kept in memory only until the host accepts
    S.pending.usedPw = pw;
    const mac = await hmacHex(pw, S.pending.nonce);
    send({ t: 'auth', to: S.pending.to, mac });
    setConnecting(true);
    $('#btn-connect').textContent = t('waiting_accept');
  } else if (rv !== 'cancel-silent') {
    const to = S.pending.to;
    clearTimeout(S.pending.timer); S.pending = null; setConnecting(false);
    send({ t: 'bye', to, reason: 'cancel' });
  }
});

function onAccepted(m) {
  if (!S.pending || m.from !== S.pending.to) return;
  clearTimeout(S.pending.timer);
  const pend = S.pending;
  S.pending = null; setConnecting(false);
  const screens = Array.isArray(m.screens) ? m.screens : [];
  const name = String(m.name ?? '').slice(0, 60);
  const s = addSession(m.from, 'viewer', { perms: { control: !!m.perms?.control, files: !!m.perms?.files, secure: !!(m.perms?.control && m.perms?.secure) }, screens, name });
  setCaps(s, m.caps);
  rememberRecent(m.from, name);
  if (m.note === 'no_control' && !pend.quiet) toast(t('host_no_control'), true);
  // EVERY device that was connected to goes into the device book (name, number, time). A password is kept only when the person ticked «keep the
  // password» (or pasted name + password, which is the same wish) and then only protected with Windows DPAPI (this user, this PC), never as plain text.
  const wantPw = pend.saveAsked ? pend.savePw : !!pend.pastedPw && !contactOf(m.from)?.npw;
  const pwToKeep = wantPw ? (pend.saveAsked ? pend.typedPw : pend.pastedPw) : null;
  (pwToKeep ? invoke('secret_protect', { text: pwToKeep }).catch(() => null) : Promise.resolve(undefined))
    .then((pwe) => {
      if (pwToKeep && !pwe) toast(t('ct_pw_fail'), true);   // could not be protected: the device is saved, the password is not
      storeContacts(ZLBook.connected(contacts(), { id: m.from, name, now: Date.now(), pwe: pwe || undefined, npw: pend.saveAsked && !pend.savePw ? true : undefined }));
    });
  if (pend.usedPw) rememberPassword(m.from, pend.usedPw);
  send({ t: 'hello', to: m.from, name: S.deviceName, caps: myCaps('viewer') });
  // a quiet (automatic) reconnect never pulls the person away from the device they are working on
  if (pend.quiet && activeViewer() && S.view === 'session') { renderSessions(); renderActive(); applyCfgAll(); }
  else { S.active = s.id; showView('session'); }
  maybeStartDirect(s);
  hostAudioSync();   // sharing sound while viewing too: our own playback must not leak into it
}
function onRejected(m) {
  const reasons = { bad_password: 'err_bad_password', busy: 'err_busy', locked: 'err_locked', denied: 'err_denied', updating: 'err_updating', host_off: 'err_host_off', no_answer: 'err_no_answer' };
  if (S.pending && m.from === S.pending.to) {
    if (m.reason === 'bad_password') S.recall.delete(m.from);
    if (m.reason === 'bad_password' && S.pending.ttUsed) {   // the key was refused (the other owner took the trust away): forget it, the password is asked next time
      storeContacts(ZLBook.dropTrust(contacts(), m.from));   // only the key goes: the device (and its password) stay in the book
      return failPending(t('err_trust_gone'));
    }
    if (m.reason === 'updating') {
      if (!S.pending.auto) { S.pending.auto = { id: m.from, left: UPDATE_TRIES, quiet: false, upd: true, pw: S.pending.pw }; toast(t('err_updating_wait')); }
      if (retryAuto()) return;
    }
    if (m.reason === 'bad_password' && S.pending.pwUsed && !S.pending.fromRecall) { // the saved password is stale (the other side changed it)
      const quiet = S.pending.quiet || !!S.pending.auto;
      const id = m.from;
      // ONLY the password goes; the device stays in the book. The person is told it changed and asked for the new one (the dialog opens again).
      if (contactOf(id)) storeContacts(ZLBook.forgetPassword(contacts(), id));
      failPending(t('err_saved_pw'));
      if (!quiet) setTimeout(() => startConnect(String(id), { changed: true }), 400);
      return;
    }
    failPending(t(Object.hasOwn(reasons, m.reason) ? reasons[m.reason] : 'err_rejected'));
  }
}

/* ------------------------------------------------------------------ host: incoming */
function onIncoming(from) {
  if (S.updating) return send({ t: 'reject', to: from, reason: 'updating' });   // this app is about to exit
  markBusy();
  const busy = cannotShareWith(from);
  if (busy || Date.now() < S.lockUntil || !S.online) {
    send({ t: 'reject', to: from, reason: busy ? 'busy' : 'locked' });
    return;
  }
  // the relay replaced an old session of this peer: forget our stale copy
  if (S.sessions.has(from)) endSession(from, null, { notify: false });
  const old = S.hostPending.get(from);
  if (old) clearTimeout(old.timer);
  const nonce = hex(rand(16));
  const timer = setTimeout(() => dropHostPending(from, true), 120000);
  S.hostPending.set(from, { nonce, timer, authed: false });
  send({ t: 'challenge', to: from, nonce });
}
// busy only with the same device the other way round (or one we are dialling right now), or when full
const cannotShareWith = (from) => S.pending?.to === from || S.sessions.get(from)?.role === 'viewer'
  || (!ZLMv.canAdmit({ enabled: S.mvEnabled, max: S.mvMax, current: hostSessions().length }) && S.sessions.get(from)?.role !== 'host');
function dropHostPending(from, notify) {
  const p = S.hostPending.get(from);
  if (!p) return;
  clearTimeout(p.timer);
  S.hostPending.delete(from);
  markBusy();
  if (notify) send({ t: 'reject', to: from, reason: 'timeout' });
  if (incomingFrom === from && $('#dlg-incoming').open) $('#dlg-incoming').close('cancel-silent');
}
function cancelAllHostPending() { for (const from of [...S.hostPending.keys()]) dropHostPending(from, false); }

let incomingFrom = null;
async function onAuth(m) {
  const p = S.hostPending.get(m.from);
  if (!p || p.authed || typeof m.mac !== 'string') return;
  if (Date.now() < S.lockUntil) { dropHostPending(m.from, false); return send({ t: 'reject', to: m.from, reason: 'locked' }); }
  if (await tryReturn(m, p)) return;
  if (await tryTrust(m, p)) return;
  const expect = await hmacHex(S.pw, p.nonce);
  // constant-time comparison
  let diff = expect.length ^ m.mac.length;
  for (let i = 0; i < expect.length; i++) diff |= expect.charCodeAt(i) ^ (m.mac.charCodeAt(i) || 0);
  if (diff !== 0) {
    S.fails++;
    if (S.fails >= 5) { S.lockUntil = Date.now() + 60000; S.fails = 0; }
    dropHostPending(m.from, false);
    return send({ t: 'reject', to: m.from, reason: 'bad_password' });
  }
  S.fails = 0;
  p.authed = true;
  if (S.unattended) return acceptIncoming(m.from, { control: true, files: true, secure: false }, 60, { auto: true });
  // ask the user
  if ($('#dlg-incoming').open) return send({ t: 'reject', to: m.from, reason: 'busy' });
  incomingFrom = m.from;
  $('#incoming-body').textContent = t('incoming_body', { id: fmtId(m.from) });
  $('#perm-control').checked = true; $('#perm-files').checked = true;
  $('#perm-secure').checked = false; $('#perm-secure').disabled = false;   // default OFF, every time
  $('#perm-secure-wrap').hidden = true; $('#perm-secure-hint').hidden = true; $('#perm-secure-minutes-wrap').hidden = true;
  try { await appWindow.unminimize(); await appWindow.show(); await appWindow.setFocus(); await appWindow.requestUserAttention(2); } catch { /* ignore */ }
  $('#dlg-incoming').showModal();
  probeSecure(m.from);   // after the dialog is up: it must never be delayed by the helper probe
}
// the "lock screen / UAC" permission is only offered when the opt-in helper is installed, running, in a
// trusted location and compatible; it is OFF by default every time and never granted automatically
function probeSecure(from) {
  invoke('secure_status').then((r) => {
    if (incomingFrom !== from || !$('#dlg-incoming').open || !r) return;
    const hint = $('#perm-secure-hint');
    if (r.ok) {
      $('#perm-secure-wrap').hidden = false;
      $('#perm-secure-minutes-wrap').hidden = false;
      hint.textContent = t(r.unattended ? 'allow_secure_hint_unatt' : 'allow_secure_hint') + (r.sas_ready ? '' : ' ' + t('secure_sas_not_ready'));
      hint.hidden = false;
    } else if (r.installed) {
      hint.textContent = t(r.update_needed ? 'helper_update_needed' : !r.trusted ? 'sec_st_untrusted' : 'sec_st_stopped');
      hint.hidden = false;
    }
  }).catch(() => {});
}
$('#perm-control').addEventListener('change', () => {
  const on = $('#perm-control').checked;
  $('#perm-secure').disabled = !on;
  if (!on) $('#perm-secure').checked = false;   // the secure desktop needs control
});
$('#dlg-incoming').addEventListener('close', () => {
  const dlg = $('#dlg-incoming');
  const rv = dlg.returnValue; dlg.returnValue = '';
  const from = incomingFrom; incomingFrom = null;
  if (from === null || rv === 'cancel-silent') return;
  if (!S.hostPending.has(from)) return;
  if (rv === 'accept') {
    const control = $('#perm-control').checked;
    const secure = control && !$('#perm-secure-wrap').hidden && $('#perm-secure').checked;
    const minutes = [15, 60, 240, 480].includes(Number($('#perm-secure-minutes').value)) ? Number($('#perm-secure-minutes').value) : 60;
    acceptIncoming(from, { control, files: $('#perm-files').checked, secure }, minutes);
  }
  else { dropHostPending(from, false); send({ t: 'reject', to: from, reason: 'denied' }); }
});

async function acceptIncoming(from, perms, secureMinutes = 60, { auto = false } = {}) {
  // the secure grant is NOT part of the accept: it is applied (and announced) only after the arming succeeded
  // (grantSecure), so a viewer never believes it has it early. A person at this PC ticks it (UAC prompt); with no person
  // (unattended mode, or a viewer coming back after a restart) it is asked for by itself, but only when the helper is
  // installed in its unattended mode (then arming needs no prompt) and the owner left "Ctrl+Alt+Del from the phone" on.
  let wantSecure = !!(perms.control && perms.secure);
  const askedByPerson = wantSecure && !auto;   // ticked in the incoming dialog by somebody at this PC: only then may a UAC prompt appear
  if (auto && perms.control && !wantSecure && await autoSecureWanted()) { wantSecure = true; secureMinutes = 240; audit('auto-secure ' + maskId(from)); }
  perms = { control: !!perms.control, files: !!perms.files, secure: false };
  dropHostPending(from, false);
  if (S.updating) return send({ t: 'reject', to: from, reason: 'updating' });
  if (cannotShareWith(from)) return send({ t: 'reject', to: from, reason: 'busy' });
  let screens = [];
  try { screens = await invoke('list_monitors'); } catch (e) { console.error(e); }
  if (cannotShareWith(from)) return send({ t: 'reject', to: from, reason: 'busy' }); // changed while we awaited
  const first = !isHosting();   // decided after the await: two quick accepts must not start capture twice
  const hs = addSession(from, 'host', { perms, screens, name: '' });
  hs.secureWanted = wantSecure;
  send({ t: 'accept', to: from, perms, screens, name: S.deviceName, caps: myCaps() });
  sendDeskTo(from);   // a viewer joining while the lock screen / UAC is up must know
  if (S.h264) probeH264().then(() => applyHostCfg());
  if (first) {
    S.hostMonitor = Math.max(0, screens.findIndex((s) => s.primary));
    await startHostCapture();
    invoke('keep_awake', { on: true }).catch(() => {}); // the host PC must not sleep mid-session
    if (S.view === 'session' && activeViewer()) { toast(t('host_started')); renderSessions(); renderActive(); }   // do not yank the person away from the device they are working on
    else { S.active = HOST_TAB; showView('session'); }
  } else {
    applyHostCfg();                                      // its caps are unknown until its hello: the codec stays as it is
    invoke('request_frame').catch(() => {});             // the newcomer needs a picture right away
    renderSessions(); renderActive();
  }
  broadcastRoster();
  issueReturn(hs);
  if (!auto) issueTrust(hs);
  if (wantSecure) grantSecure([hs], secureMinutes, askedByPerson);
}

/* ---- restart from the phone and coming back (decisions in return-gate.js) ---- */
const audit = (line) => { logEvent('audit', line); invoke('audit_log', { line }).catch(() => {}); };
const returnEnabled = () => S.remoteRestart || S.remoteAppRestart || S.watchdog;
async function autoSecureWanted() {
  if (!S.autoSecure) return false;
  try { const r = await invoke('secure_status'); return !!(r && r.ok && r.unattended); } catch { return false; }
}
// remembered on disk (the token protected with DPAPI), flushed before a restart can happen
async function persistReturns() {
  const now = Date.now();
  for (const [k, r] of S.returns) if (!(r.until > now)) S.returns.delete(k);
  const text = JSON.stringify([...S.returns.values()]);
  const d = await invoke('secret_protect', { text });
  if (typeof d !== 'string') throw new Error('protect');
  await invoke('return_save', { text: JSON.stringify({ v: 1, d }) });
}
async function loadReturns() {
  try {
    const raw = await invoke('return_load');
    if (!raw) return;
    const d = JSON.parse(raw)?.d;
    if (typeof d !== 'string') return;
    const arr = JSON.parse(await invoke('secret_unprotect', { data: d }));
    const now = Date.now();
    for (const r of Array.isArray(arr) ? arr : []) {
      if (r && Number.isInteger(r.viewer) && ZLReturn.validToken(r.token) && r.until > now) S.returns.set(r.viewer, { viewer: r.viewer, token: r.token, control: !!r.control, files: !!r.files, until: Number(r.until) });
    }
  } catch { /* nothing usable: the password is needed again, as before */ }
}
function dropReturn(id) {
  if (S.returns.delete(id)) persistReturns().catch(() => {});
}
function issueReturn(hs) {
  if (!returnEnabled()) return;
  const token = hex(rand(32));
  const rec = ZLReturn.newRecord({ viewer: hs.id, perms: hs.perms, token, now: Date.now(), windowMin: S.returnMin });
  S.returns.set(hs.id, rec);
  persistReturns().catch(() => {});
  sendTo(hs, { t: 'ctrl', op: 'return', token, minutes: ZLReturn.clampWindowMin(S.returnMin) });
  audit('return issued ' + maskId(hs.id));
}
/* ---- «ثق بهالجهاز» (decisions in trust-gate.js): OFF by default; ON = a phone somebody here accepted comes back with no dialog, until revoked ---- */
async function persistTrust() {
  const d = await invoke('secret_protect', { text: JSON.stringify(S.trusted) });
  if (typeof d !== 'string') throw new Error('protect');
  await invoke('trust_save', { text: JSON.stringify({ v: 1, d }) });
}
async function loadTrust() {
  try {
    const raw = await invoke('trust_load');
    if (!raw) return;
    const d = JSON.parse(raw)?.d;
    if (typeof d !== 'string') return;
    S.trusted = ZLTrust.sanitize(JSON.parse(await invoke('secret_unprotect', { data: d })));
  } catch { S.trusted = []; }   // nothing usable: the password and a person at the PC are needed again, as before
}
function issueTrust(hs) {
  if (!ZLTrust.shouldOffer({ on: S.trustOn, auto: false })) return;
  const token = hex(rand(32));
  S.trusted = ZLTrust.put(S.trusted, ZLTrust.newRecord({ viewer: hs.id, perms: hs.perms, token, name: hs.name, now: Date.now() }));
  persistTrust().catch(() => {});
  sendTo(hs, { t: 'ctrl', op: 'trust', token });
  audit('trust issued ' + maskId(hs.id));
  renderTrustList();
}
function revokeTrust(id, why) {
  const before = S.trusted.length;
  S.trusted = ZLTrust.remove(S.trusted, id);
  if (S.trusted.length === before) return;
  persistTrust().catch(() => {});
  audit(`trust revoked (${why}) ${maskId(id)}`);
  renderTrustList();
}
function revokeAllTrust(why) {
  if (!S.trusted.length) return;
  S.trusted = ZLTrust.removeAll();
  persistTrust().catch(() => {});
  audit(`trust revoked all (${why})`);
  renderTrustList();
}
function renderTrustList() {
  const box = $('#trust-list');
  if (!box) return;
  box.textContent = '';
  for (const r of S.trusted) {
    const row = document.createElement('div'); row.className = 'trust-row'; row.dataset.trust = String(r.viewer);
    const label = document.createElement('span'); label.textContent = (r.name ? r.name + ' · ' : '') + fmtId(r.viewer);
    const btn = document.createElement('button'); btn.type = 'button'; btn.className = 'btn'; btn.dataset.revoke = String(r.viewer); btn.textContent = t('trust_revoke');
    btn.addEventListener('click', () => revokeTrust(r.viewer, 'owner'));
    row.append(label, btn); box.append(row);
  }
  $('#trust-empty').hidden = S.trusted.length > 0;
  $('#trust-revoke-all').hidden = S.trusted.length < 2;
}
$('#trust-revoke-all').addEventListener('click', () => revokeAllTrust('owner'));
// a trusted viewer proves it holds its key: in with no dialog, same control / files as when it was accepted, never the secure grant
async function tryTrust(m, p) {
  const rec = S.trusted.find((r) => r.viewer === m.from);
  if (!rec || S.sessions.has(m.from)) return false;
  const rv = await ZLTrust.verifyTrust({ on: S.trustOn, rec, from: m.from, mac: m.mac, nonce: p.nonce, hmac: hmacHex });
  if (S.hostPending.get(m.from) !== p) return true;   // gone while we computed
  if (rv !== 'ok') return false;                      // it may still hold the password
  S.fails = 0; p.authed = true;
  audit('trusted device in ' + maskId(m.from));
  acceptIncoming(m.from, ZLTrust.trustPerms(rec), 240, { auto: true });
  return true;
}
// the window stays open while the session lives
setInterval(() => {
  let any = false;
  for (const s of S.sessions.values()) {
    const rec = s.role === 'host' && S.returns.get(s.id);
    if (rec) { S.returns.set(s.id, ZLReturn.touchRecord(rec, Date.now(), S.returnMin)); any = true; }
  }
  if (any) persistReturns().catch(() => {});
}, 60_000);
// a viewer that proves it holds the return token comes in without anyone at this PC: same control / files as before, once
async function tryReturn(m, p) {
  const rec = S.returns.get(m.from);
  if (!rec || S.sessions.has(m.from) || !returnEnabled()) return false;
  const rv = await ZLReturn.verifyReturn({ rec, from: m.from, mac: m.mac, nonce: p.nonce, now: Date.now(), hmac: hmacHex });
  if (S.hostPending.get(m.from) !== p) return true;   // gone while we computed
  if (rv === 'expired') { dropReturn(m.from); audit('return expired ' + maskId(m.from)); }
  if (rv !== 'ok') return false;                      // 'bad': it may still hold the password
  S.returns.delete(m.from); persistReturns().catch(() => {});
  S.fails = 0; p.authed = true;
  audit('return used ' + maskId(m.from));
  acceptIncoming(m.from, ZLReturn.returnPerms(rec), 240, { auto: true });
  return true;
}
/* ---- hiding this PC's screen from the room (the viewer's picture is unchanged; see blackout.rs) ---- */
async function onBlankOp(m, s) {
  const on = m.on === true;
  const why = ZLBlank.blankDecision({ on, allowed: S.blankAllowed, perms: s.perms, peerDown: s.peerDown, now: Date.now(), lastAt: S.blankAt });
  if (why !== 'ok') { audit(`blackout ${on ? 'on' : 'off'} denied (${why}) ${maskId(s.id)}`); return sendTo(s, { t: 'ctrl', op: 'blank_denied', reason: why }); }
  if (!on) {
    if (S.blankers.delete(s.id)) { audit('blackout off by ' + maskId(s.id)); await blankSync(); }
    return sendTo(s, { t: 'ctrl', op: 'blank_ok', on: false });
  }
  S.blankAt = Date.now();
  if (!S.blankers.size) {
    try { await invoke('blackout_set', { on: true }); }
    catch (e) {
      const reason = ZLBlank.failReason(e);
      audit(`blackout on failed (${reason}) ${maskId(s.id)}`);
      return sendTo(s, { t: 'ctrl', op: 'blank_denied', reason });
    }
  }
  if (S.sessions.get(s.id) !== s || s.peerDown) { if (!S.blankers.size) invoke('blackout_set', { on: false }).catch(() => {}); return; }   // the viewer left while it was being set up
  S.blankers.add(s.id);
  audit('blackout on by ' + maskId(s.id));
  sendTo(s, { t: 'ctrl', op: 'blank_ok', on: true });
}
// the screen is shown again once nobody who asked for the black-out is left
async function blankSync() {
  if (!S.blankers.size) await invoke('blackout_set', { on: false }).catch(() => {});
}
// a viewer went away (session ended, link lost) or the owner took the permission back: its black-out ends at once
function blankRelease(id, why) {
  if (!S.blankers.delete(id)) return;
  audit(`blackout off (${why}) ${maskId(id)}`);
  blankSync();
}
function blankReleaseAll(why, by) {
  const ids = [...S.blankers];
  if (!ids.length) return;
  S.blankers.clear();
  audit('blackout off (' + why + ')');
  invoke('blackout_set', { on: false }).catch(() => {});
  for (const id of ids) { const s = S.sessions.get(id); if (s) sendTo(s, { t: 'ctrl', op: 'blank_state', on: false, by }); }
}
// the person in front of the PC pressed Ctrl+Alt+Shift+B: the screen is back, and the viewers are told
setInterval(async () => {
  if (!S.blankers.size) return;
  const st = await invoke('blackout_status').catch(() => null);
  if (!Array.isArray(st) || !S.blankers.size) return;
  if (st[1] === true || st[0] === false) blankReleaseAll(st[1] === true ? 'hotkey' : 'gone', st[1] === true ? 'local' : 'gone');
}, 1000);

async function onRestartOp(m, s) {
  const app = m.op === 'restart_app', what = app ? 'app' : 'pc';
  const why = ZLReturn.restartDecision({ allowed: app ? S.remoteAppRestart : S.remoteRestart, perms: s.perms, peerDown: s.peerDown, now: Date.now(), lastAt: S.restartAt });
  if (why !== 'ok') { audit(`restart ${what} denied (${why}) ${maskId(s.id)}`); return sendTo(s, { t: 'ctrl', op: 'restart_denied', what, reason: why }); }
  S.restartAt = Date.now();
  const force = !app && m.force === true;
  audit(`restart ${what} force=${force} requested by ${maskId(s.id)}`);
  // the app must come back by itself after a restart of Windows, and the phone must be able to walk back in
  let autostart = true;
  if (!app) {
    try {
      if (!(await invoke('autostart_get')).enabled) { await invoke('autostart_set', { on: true }); audit('autostart switched on for the restart'); }
    } catch { autostart = false; }
  }
  const minutes = ZLReturn.clampWindowMin(Math.max(S.returnMin, app ? 5 : 30));
  const rec = ZLReturn.touchRecord(S.returns.get(s.id), Date.now(), minutes) ?? ZLReturn.newRecord({ viewer: s.id, perms: s.perms, token: hex(rand(32)), now: Date.now(), windowMin: minutes });
  S.returns.set(s.id, rec);
  try { await persistReturns(); } catch { audit('restart aborted: could not save the return'); return sendTo(s, { t: 'ctrl', op: 'restart_failed', what, reason: 'save' }); }
  sendTo(s, { t: 'ctrl', op: 'return', token: rec.token, minutes });
  sendTo(s, { t: 'ctrl', op: 'restart_ok', what, force, minutes, autostart });
  setTimeout(() => {
    audit(`restart ${what} now`);
    invoke(app ? 'app_hard_restart' : 'system_restart', app ? {} : { force }).catch((e) => {
      audit(`restart ${what} failed: ${String(e).slice(0, 80)}`);
      sendTo(s, { t: 'ctrl', op: 'restart_failed', what, reason: 'failed' });
    });
  }, 1500);
}

async function startHostCapture() {
  S.captureStartedAt = Date.now();
  const ch = new Channel();
  ch.onmessage = onHostFrame;
  const q = QUALITY.balanced;
  try {
    S.codecApplied = hostCodec(); S.cfgApplied = false;
    await invoke('start_capture', { cfg: { monitor: S.hostMonitor, fps: q.fps, quality: q.quality, scale: q.scale, codec: S.codecApplied }, onFrame: ch });
  } catch (e) { console.error(e); toast(t('err_capture'), true); }
}

/* ---- the host's own screen: locked / UAC, and a capture that stopped producing ---- */
const CAPTURE_STALL_MS = 5000, CAPTURE_RESTART_GAP_MS = 15_000;
let lockedSeen = 0;
function setDeskLocked(on) {
  if (S.deskLocked === on) return;
  S.deskLocked = on;
  logEvent('desktop', on ? 'locked' : 'normal');
  for (const s of hostSessions()) sendDeskTo(s.id, true);
  renderSecureBanner();
  if (!on) invoke('request_frame').catch(() => {});
}
async function pollDesk() {
  if (!isHosting()) { S.capAge = 0; S.deskLocked = false; lockedSeen = 0; return; }
  const r = await invoke('capture_status').catch(() => null);
  if (!r || !isHosting()) return;
  S.capAge = r.age_ms;
  // two answers in a row: a desktop switch in progress can look locked for a moment
  lockedSeen = r.locked ? lockedSeen + 1 : 0;
  setDeskLocked(lockedSeen >= 2);
  const stalled = !r.locked && !S.secureDesk && (!r.running || r.age_ms > CAPTURE_STALL_MS) && Date.now() - S.captureStartedAt > 4000;
  if (stalled && Date.now() - S.captureRestartAt > CAPTURE_RESTART_GAP_MS) {
    S.captureRestartAt = Date.now();
    logEvent('capture-restart', `running=${r.running} age=${r.age_ms}`);
    await invoke('stop_capture').catch(() => {});
    if (isHosting()) { await startHostCapture(); applyHostCfg(); invoke('request_frame').catch(() => {}); }
  }
}
setInterval(() => pollDesk(), 1000);


/* ---- session recording ----
 * The owner switched it on in Settings AND every connected viewer said (caps.rec) that it shows a permanent
 * "this session is being recorded" banner (rec-gate.js). The picture is the JPEG the app already sends, kept by recorder.rs
 * as an AVI in the user's own folder. The banner message goes out BEFORE the first picture is kept. */
const recCfg = () => ({ fps: ZLRec.limits.fps(S.recFps), seg: ZLRec.limits.segmentMin(S.recSegMin), cap: ZLRec.limits.capMb(S.recCapMb) });
const recLive = () => (isHosting() ? hostSessions().filter((x) => !x.peerDown) : []);
const recDecide = () => ZLRec.recDecision({ enabled: S.recEnabled && !S.recFailed, viewers: recLive(), h264: hostCodec() === 1 });
let recChain = Promise.resolve();
function recSync() { recChain = recChain.then(recSyncNow).catch((e) => console.error('recording', e)); }
async function recSyncNow() {
  if (!recLive().length) S.recFailed = false;   // nobody is connected any more: a new session starts clean
  const d = recDecide();
  S.recWhy = d.reason;
  const c = recCfg(), key = `${c.fps}/${c.seg}/${c.cap}`;
  if (S.recOn && (!d.record || key !== S.recKey)) await recStopNow(d.record ? 'settings changed' : d.reason);
  if (d.record && !S.recOn) await recStartNow(c, key);
  recTell(recLive(), S.recOn);
  renderRec();
}
// tell every viewer that can show it: recording is on / off. Only viewers whose banner we trust (caps.rec) get anything.
function recTell(list, on) {
  for (const s of list) {
    if (s.caps?.rec !== true) continue;
    const was = s.recTold;
    if (on) { if (was === true) continue; }
    else if (was !== true && was !== 'stale') { s.recTold = false; continue; }   // never told it was on: nothing to take back
    s.recTold = on;
    sendTo(s, { t: 'ctrl', op: 'rec', on, since: S.recSince, ago: ZLRec.agoMs(S.recSince, Date.now()) });
  }
}
async function recStartNow(c, key) {
  const live = recLive();
  S.recSince = Date.now();
  recTell(live, true);   // the banner first, the first picture after it
  try {
    await invoke('rec_start', { label: live[0].name || maskId(live[0].id), fps: c.fps, segmentMin: c.seg, maxMb: c.cap });
  } catch (e) {
    S.recFailed = true; S.recErr = String(e).slice(0, 80);
    audit('recording failed to start: ' + S.recErr);
    recTell(live, false);
    toast(t('rec_failed', { err: S.recErr }), true);
    return;
  }
  S.recOn = true; S.recKey = key; S.recLastAt = 0;
  audit(`recording on (${live.map((x) => maskId(x.id)).join(',')}) ${c.fps}fps segment=${c.seg}min cap=${c.cap}MB`);
  toast(t('rec_started'));
}
async function recStopNow(why) {
  S.recOn = false; S.recPend = null; clearTimeout(S.recTimer); S.recTimer = null;
  try { await invoke('rec_stop'); } catch (e) { console.error('rec_stop', e); }
  audit('recording off (' + why + ')');
  recTell(recLive(), false);
  if (why !== 'settings changed') toast(t('rec_stopped'));
}
// one picture of the screen (a frame message: [u32 viewer][u8 kind=1][JPEG]). At most `fps` a second; a picture that comes
// too soon is kept back and written when its slot comes, so the last change before the screen goes still is not lost.
function recFeed(ab) {
  if (recDecide().record !== true) return;   // a viewer without the banner is here, or H.264: nothing is kept (recSync stops it)
  const gap = 1000 / ZLRec.limits.fps(S.recFps), now = performance.now();
  const wait = S.recLastAt + gap - now;
  if (wait > 8) {
    S.recPend = ab;
    if (!S.recTimer) S.recTimer = setTimeout(() => { S.recTimer = null; const p = S.recPend; S.recPend = null; if (p && S.recOn && recDecide().record === true) recWrite(p); }, wait);
    return;
  }
  S.recPend = null;
  recWrite(ab);
}
function recWrite(ab) {
  S.recLastAt = performance.now();
  invoke('rec_frame', new Uint8Array(ab, 5)).catch(() => {});
}
// a write error (disk full, folder gone) ends the recording for good: the owner and the viewers are told
setInterval(async () => {
  if (!S.recOn) return;
  const st = await invoke('rec_status').catch(() => null);
  if (!S.recOn || !Array.isArray(st)) return;
  if (st[0] === false || st[3]) {
    S.recFailed = true; S.recErr = String(st[3] || 'stopped').slice(0, 80);
    toast(t('rec_failed', { err: S.recErr }), true);
    recSync();
  }
}, 4000);
// the viewers' banner survives a lost message: the state is sent again now and then (with the time recorded so far)
setInterval(() => {
  if (!S.recOn) return;
  for (const s of recLive()) if (s.recTold === true) s.recTold = 'stale';
  recSync();
}, 30_000);
const recClock = (ms) => { const s = Math.floor(Math.max(0, ms) / 1000), p = (n) => String(n).padStart(2, '0'); return `${Math.floor(s / 3600)}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}`; };
function renderRec() {
  const chip = $('#rec-chip');
  chip.hidden = !S.recOn;
  if (S.recOn) $('#rec-chip-text').textContent = t('rec_chip', { time: recClock(Date.now() - S.recSince) });
  const note = $('#rec-note');
  const why = S.recFailed ? t('rec_failed', { err: S.recErr }) : S.recEnabled && ['unknown_caps', 'legacy_viewer', 'h264'].includes(S.recWhy) ? t('rec_why_' + S.recWhy) : '';
  note.hidden = !why || !isHosting(); note.textContent = why;
  renderRecViewer();
}
// the viewer's side: the host said it records this session. Persistent; only the host's "off" (or the end of the session) removes it.
// the host's owner trusts this PC and hands it a key (from the device we are in a session with): kept encrypted with the device's
// saved entry; the next connect answers the challenge with it, so no password is asked until that owner takes the trust away
async function onTrustOffer(m, s) {
  if (!ZLTrust.validToken(m.token) || s.trustGot) return;   // one key per session: a host cannot keep rewriting the saved entry
  if (!contactOf(s.id) && contacts().length >= 40) return;   // and cannot push the person's own devices out of the list
  s.trustGot = true;
  const tte = await invoke('secret_protect', { text: m.token }).catch(() => null);
  if (!tte || !S.sessions.has(s.id)) { s.trustGot = false; return; }
  const old = contactOf(s.id);   // read again: the entry may have been saved while the key was being encrypted
  storeContacts(ZLBook.put(contacts(), { ...(old || { id: s.id, at: 0 }), name: old?.name || s.name || '', tte }));
  toast(t('trust_got'));
}
function onHostCtrl(m, s) {
  if (m.op === 'trust') return void onTrustOffer(m, s);
  if (m.op === 'ctl_state') return onCtlState(m, s);
  if (m.op === 'owner_busy') return toast(t('owner_busy'));   // the person at that PC is moving their mouse: this pointer waits until they stop
  if (m.op === 'ctl_denied') { s.mvWaiting = false; renderTakeButton(); return toast(t(m.reason === 'view_only' ? 'mv_denied_view_only' : 'mv_denied_off'), true); }
  if (m.op !== 'rec') return;
  if (m.on === true) { s.recSince = Date.now() - ZLRec.agoMs(0, Math.max(0, Number(m.ago) || 0)); if (!s.recording) logEvent('rec', 'host records this session ' + maskId(s.id)); s.recording = true; }
  else { s.recording = false; s.recSince = 0; }
  renderRecViewer();
}
function renderRecViewer() {
  const a = activeViewer();
  const el = $('#rec-viewer');
  const on = !!(a && a.recording && S.view === 'session');
  el.hidden = !on;
  if (on) $('#rec-viewer-text').textContent = t('rec_viewer', { time: recClock(Date.now() - a.recSince) });
}
setInterval(() => { if (S.recOn || activeViewer()?.recording) renderRec(); }, 1000);
$('#rec-stop').addEventListener('click', () => {
  S.recEnabled = false; store.set('rec', false);   // "stop" is the setting turned off: it does not start again by itself
  audit('recording switched off by the owner (stop button)');
  recSync();
});

let dropped = false;
// frames of the normal capture (everybody) and of the secure desktop (only viewers granted `secure`)
function onHostFrame(ab) { distributeFrame(ab, false); }
function onSecureFrame(ab) { distributeFrame(ab, true); }
function distributeFrame(ab, secureFrame) {
  // Frames are never queued: if the link is down or backed up the frame is dropped
  // (the stream catches up with the newest picture), so memory and lag stay bounded.
  if (!isHosting()) { dropped = true; return; }
  if (secureFrame && !S.secureDesk) return;              // the helper's picture only counts while the secure desktop is up
  if (!(ab instanceof ArrayBuffer)) ab = new Uint8Array(ab).buffer;
  const head = new Uint8Array(ab, 0, Math.min(6, ab.byteLength));
  const kind = head[4];                                  // Rust pre-fills it: 1 = JPEG, 5 = H.264
  const key = kind !== 5 || (head[5] & 1) === 1;         // JPEG frames are all "key frames"
  const relayOk = !S.linkDown && S.ws?.readyState === WebSocket.OPEN && S.ws.bufferedAmount <= 1_000_000 * Math.max(1, hostSessions().length);
  if (S.recOn && kind === 1 && !secureFrame) recFeed(ab);   // the same JPEG the viewers get; never the lock screen / UAC, never H.264
  const direct = [], viaRelay = [];
  const targets = SecureGate.frameRecipients(hostSessions(), secureFrame);   // lock screen / UAC pixels: grant holders only
  for (const s of targets) {
    if (s.peerDown || (kind === 5 && !s.caps?.h264)) continue;
    // too many pictures still on their way to this viewer: skip this one; a fresh frame follows its next ack
    if (kind === 1 && s.flow && !s.flow.canSend()) { s.wantFrame = true; s.aq?.wanted(); continue; }
    // after any drop an H.264 viewer cannot use P-frames until the next IDR: skip them (and ask for one)
    if (s.needKey && !key) { dropped = true; continue; }
    (s.rtc?.state === 'direct' ? direct : viaRelay).push(s);
  }
  const done = (s, ok) => {
    if (ok) {
      if (key) s.needKey = false;
      if (kind === 1 && s.flow) { s.flow.onSent(ab.byteLength); s.aq?.sent(); s.unackedSince ||= Date.now(); }
    } else { dropped = true; if (kind === 5) s.needKey = true; }
  };
  // the peer id lives in the frame header, so every viewer needs its own id in it. A direct send reads
  // the buffer synchronously (whole frame or nothing; never also over the relay: the paths would reorder),
  // so those share the one buffer; only relay targets get a private copy, and only when the relay can take it.
  for (const s of direct) { new DataView(ab).setUint32(0, s.id); done(s, s.rtc.sendMedia(ab)); }
  viaRelay.forEach((s, i) => {
    if (!relayOk) return done(s, false);
    const buf = i === viaRelay.length - 1 ? ab : ab.slice(0);
    new DataView(buf).setUint32(0, s.id);
    S.ws.send(buf);
    done(s, true);
  });
}
const VIEWER_GONE_MS = 45_000;   // pictures sent, not one acknowledged for this long: nobody is watching
setInterval(() => {
  if (dropped && isHosting() && !S.linkDown && S.ws?.bufferedAmount < 200_000) { dropped = false; invoke('request_frame'); }
  for (const s of hostSessions()) {
    if (!s.flow) continue;
    if (s.peerDown || S.linkDown) { s.unackedSince = 0; continue; }
    if (s.aq) adaptQuality(s);
    // a skipped picture whose window opened again without an ack (lost on the way): the screen may be still now
    if (s.wantFrame && s.flow.canSend()) { s.wantFrame = false; invoke('request_frame').catch(() => {}); }
    if (s.unackedSince && Date.now() - s.unackedSince > VIEWER_GONE_MS) endSession(s.id, t('viewer_gone'), { error: true });
  }
}, 300);
function onFrameAck(s, len) {
  if (!s.flow) return;
  s.flow.onAck(num(len, 0, 4_000_000));
  s.unackedSince = s.flow.flight.length ? s.flow.flight[0].t : 0;
  if (s.wantFrame && s.flow.canSend()) { s.wantFrame = false; invoke('request_frame').catch(() => {}); }
}

/* host: remote input, with one "driver" at a time */
function num(v, lo, hi) { v = Number(v); return Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : lo; }

// Windows has ONE real pointer. Every viewer sees everybody else's pointer as a coloured
// ghost, but only the viewer that is currently acting drives the real mouse/keyboard;
// the others take over once it has been idle for CONTROL_IDLE_MS.
function arbitrate(s) {
  const now = Date.now();
  const holder = S.controller;
  if (holder !== null && holder !== s.id && S.sessions.has(holder) && now - S.controllerAt < CONTROL_IDLE_MS) return false;
  if (holder !== s.id) {
    S.controller = s.id;
    invoke('release_all_input').catch(() => {}); // never leave the previous driver's keys held
    renderHostPeers(); scheduleCursors();
  }
  S.controllerAt = now; S.lastDriver = s.id;
  return true;
}
function onRemoteInput(m, s) {
  if (!s.perms.control && !(S.mvEnabled && m.k === 'mm')) return;   // a watcher's pointer is still shown (several viewers on)
  let ev;
  switch (m.k) {
    case 'mm': ev = { k: 'mm', x: num(m.x, 0, 1), y: num(m.y, 0, 1) }; break;
    case 'md': case 'mu': ev = { k: m.k, b: num(m.b, 0, 4) | 0 }; break;
    case 'wh': ev = { k: 'wh', dx: num(m.dx, -2400, 2400) | 0, dy: num(m.dy, -2400, 2400) | 0 }; break;
    case 'kd': case 'ku': if (typeof m.code !== 'string' || m.code.length > 24) return; ev = { k: m.k, code: m.code }; break;
    case 'lang': ev = { k: 'lang' }; break;
    default: return;
  }
  if (ev.k === 'mm') { s.cursor = { x: ev.x, y: ev.y }; scheduleCursors(); }
  // «host first» (OFF by default): the person at this PC moves the real mouse → the pointer from viewers waits until they stop
  if (S.hostFirst) {
    if (ev.k === 'mu' && s.mdDropped) { s.mdDropped = false; return; }   // its press was held back: its release has nothing to release
    if (ZLMv.hostFirstDecision({ enabled: true, idleMs: Date.now() - S.localLastAt, hold: S.hostFirstMs, k: ev.k }) === 'drop') {
      if (ev.k === 'md') s.mdDropped = true;
      // the one whose pointer is held back is told why, now and then (an older viewer ignores the message)
      if (ZLMv.ownerBusyNotice({ dropped: true, last: s.ownerNoteAt, now: Date.now() })) { s.ownerNoteAt = Date.now(); sendTo(s, { t: 'ctrl', op: 'owner_busy' }); }
      return;
    }
  }
  if (S.mvEnabled) {   // several viewers: the real mouse belongs to the one who was given it (never to whoever moves)
    if (ZLMv.inputDecision({ enabled: true, holder: S.controller, id: s.id, control: s.perms.control }) !== 'ok') {
      mvFinger(s, ev);   // «touch mode»: whoever does not hold the mouse acts as a finger (off by default)
      return;
    }
    S.controllerAt = Date.now(); S.lastDriver = s.id;
  } else if (!arbitrate(s)) return;
  // the ONE gate lives in Rust (route.rs): while the lock screen / UAC is up it forwards this event to the
  // helper only if the driving viewer holds the secure grant, and drops it otherwise
  invoke('inject_input', { ev, secureOk: SecureGate.canDriveSecure(s.perms) }).catch(() => {});
}
/* «touch mode» (more than one mouse, OFF by default): a viewer who does not hold the real mouse acts as one FINGER on this PC, so two people can press and
 * drag at the same time in different windows. One finger = one slot 0..9 (Windows takes up to ten contacts). The wheel and the keys stay with the holder.
 * Never while the lock screen / UAC is up (Rust drops it). Not tested on a real touch screen: the first thing to check after installing. */
const MV_TOUCH_SLOTS = 10;
function mvTouchSlot(s) {
  if (s.touchId !== undefined) return s.touchId;
  const used = new Set([...S.sessions.values()].map((x) => x.touchId));
  for (let i = 0; i < MV_TOUCH_SLOTS; i++) if (!used.has(i)) { s.touchId = i; return i; }
  return null;
}
function mvFinger(s, ev) {
  if (!S.mvTouch) return;   // OFF (the default): nothing at all
  const phase = ZLMv.touchDecision({ enabled: S.mvEnabled, touch: S.mvTouch, mode: S.mvMode, holder: S.controller, id: s.id, control: s.perms.control, k: ev.k, b: ev.b });
  if (!phase || (phase === 'move' && !s.touching) || (phase === 'up' && !s.touching)) return;
  const id = mvTouchSlot(s);
  if (id === null) return;
  if (!s.cursor && phase === 'down') return;   // a click before its first pointer move has no place to land
  const c = s.cursor ?? { x: 0, y: 0 };
  if (phase === 'down') { if (!s.touching) audit('touch mode: ' + maskId(s.id) + ' acts as a finger'); s.touching = true; }
  if (phase === 'up') s.touching = false;
  invoke('inject_touch', { id, phase, x: c.x, y: c.y }).catch(() => {});
}
function mvFingerLift(s) {   // this viewer left / lost the control: its finger comes off
  if (s.touching && s.touchId !== undefined) invoke('inject_touch', { id: s.touchId, phase: 'up', x: s.cursor?.x ?? 0, y: s.cursor?.y ?? 0 }).catch(() => {});
  s.touching = false;
}
function onCtrl(m, s) {
  if (m.op === 'cfg') {
    const prevQuality = s.cfg?.quality;
    s.cfg = {
      monitor: m.monitor === undefined ? S.hostMonitor : num(m.monitor, 0, 16) | 0, fps: num(m.fps, 1, 60) | 0,
      quality: num(m.quality, 10, 95) | 0, scale: num(m.scale, 0.25, 1),
    };
    S.hostMonitor = s.cfg.monitor;
    // the person picked another quality themselves: that beats the automatic drop (it stays away for a while)
    if (s.aq && prevQuality !== undefined && prevQuality !== s.cfg.quality && s.aq.reset()) sendTo(s, { t: 'aq', on: false });
    applyHostCfg();
  } else if (m.op === 'audio') { s.audio = !!m.on; hostAudioSync(); }
  else if (m.op === 'echo') sendTo(s, { t: 'echo', ts: num(m.ts, 0, 1e13), cap: S.capAge ?? 0 });
  else if (m.op === 'fa') onFrameAck(s, m.l);
  else if (m.op === 'refresh') {
    // pictures stuck on the way for long are written off; asking for a fresh one must never reset the window
    if (s.flow?.flight.length && Date.now() - s.flow.flight[0].t > 2000) { s.flow.flush(); s.unackedSince = 0; }
    invoke('request_frame');
  }
  else if (m.op === 'ctl_take') mvTake(s);
  else if (m.op === 'ctl_release') mvRelease(s);
  else if (m.op === 'release') { if (S.controller === null || S.controller === s.id) invoke('release_all_input'); }
  else if (m.op === 'lock') {
    // A viewer that is ending its session asks for a Windows lock. Only when the person at THIS PC allowed it (Settings,
    // off by default) and this viewer has control (see lock-gate.js). Anything else is ignored without an answer.
    const why = ZLLock.lockDecision({ allowed: S.remoteLock, perms: s.perms, peerDown: s.peerDown, now: Date.now(), lastAt: S.lockedAt });
    if (why !== 'ok') return void console.info('remote lock ignored: ' + why);
    S.lockedAt = Date.now();
    invoke('lock_workstation').then(() => toast(t('remote_locked'))).catch((e) => console.error('lock_workstation failed', e));
  }
  else if (m.op === 'restart' || m.op === 'restart_app') onRestartOp(m, s);
  else if (m.op === 'blank') onBlankOp(m, s);
  else if (m.op === 'sas') {
    // Ctrl+Alt+Del: needs control AND the explicit secure grant, a CONNECTED helper, and the input turn.
    // Every failure is reported back to the viewer: it is never silently lost.
    if (!SecureGate.hasSecure(s.perms)) return sendSasResult(s.id, false, 'denied');
    if (!SecureGate.canSendSas(s.perms, S.secureReady)) return sendSasResult(s.id, false, 'unavailable');
    if (!arbitrate(s)) return sendSasResult(s.id, false, 'denied');
    S.sasFrom = s.id;
    clearTimeout(S.sasTimer);
    S.sasTimer = setTimeout(() => sendSasResult(s.id, false, 'service'), 8000);   // no answer at all is a failure too
    invoke('secure_sas').catch((e) => { clearTimeout(S.sasTimer); sendSasResult(s.id, false, String(e || 'unavailable')); });   // queued: the real result arrives via onSecureMsg
  }
}

/* host: secure-desktop helper (lock screen / UAC / Ctrl+Alt+Del).
 * The helper is DISARMED by default. A viewer gets the `secure` grant only after the person at this PC
 * consented through a UAC prompt (grantSecure); the grant ends with the arming (expiry, disconnect, logoff,
 * a dead helper), and the viewer is told. The Rust side drops everything when it is disarmed. */
function wantsSecure() {
  for (const s of S.sessions.values()) if (s.role === 'host' && SecureGate.hasSecure(s.perms)) return true;
  return false;
}
function syncSecureArm() {
  const want = wantsSecure();
  if (want !== S.secureArmed) {
    S.secureArmed = want; S.secureReady = false;
    if (want) {
      const st = new Channel(); st.onmessage = onSecureMsg;
      const fr = new Channel(); fr.onmessage = onSecureFrame;
      invoke('secure_arm', { on: true, onState: st, onFrame: fr }).catch(() => secureDown('unavailable'));
    } else {
      invoke('secure_arm', { on: false, onState: new Channel(), onFrame: new Channel() }).catch(() => {});
      setSecureDesk(false);
    }
  }
  renderSecureBanner();
}
const SECURE_DENY_TEXT = { declined: 'secure_declined_host', unavailable: 'secure_unavailable_host', refused: 'secure_refused_host', failed: 'secure_failed_host' };
// ask the PC's user for the consent (UAC), then grant `secure` to these sessions
async function grantSecure(list, minutes, interactive = false) {
  if (S.secureAsking) return;
  S.secureAsking = true; S.secureMinutes = minutes;
  renderSecureBanner();
  toast(t('secure_uac_wait'));
  try { await appWindow.setFocus(); } catch { /* ignore */ }
  let r = 'failed';
  try { r = await invoke('secure_request_arm', { minutes, interactive: !!interactive }); } catch { r = 'failed'; }
  S.secureAsking = false;
  const live = list.filter((s) => S.sessions.get(s.id) === s && s.perms.control && !s.peerDown);
  if (r !== 'armed') {
    toast(t(SECURE_DENY_TEXT[r] ?? 'secure_failed_host'), true);
    for (const s of live) send({ t: 'desk', to: s.id, state: 'secure_denied' });
    renderSecureBanner();
    return;
  }
  if (!live.length) return;   // the viewer left while the prompt was up: the arming ends by itself (nobody connects)
  toast(t('secure_armed_host'));
  for (const s of live) { s.perms.secure = true; send({ t: 'desk', to: s.id, state: 'secure_granted' }); }
  syncSecureArm();
  for (const s of live) sendDeskTo(s.id, true);
  renderHostPeers();
}
// the helper is gone (expired, disconnected, stale, never reachable): nobody can drive or see the lock
// screen / UAC any more, and everybody who thought they could is told
function secureDown(code) {
  const lost = [];
  for (const s of S.sessions.values()) if (s.role === 'host' && s.perms.secure) { s.perms.secure = false; lost.push(s); }
  const msg = { unavailable: 'secure_unavailable_host', handshake: 'secure_unavailable_host', update_needed: 'helper_update_needed', rejected: 'secure_rejected', stale: 'secure_stale', lost: 'secure_lost' }[code] ?? 'secure_lost';
  if (lost.length || code === 'unavailable' || code === 'handshake') toast(t(msg), true);
  syncSecureArm();                       // disarms the Rust side, clears the banner, announces the normal desktop
  for (const s of lost) send({ t: 'desk', to: s.id, state: 'helper_down' });
  S.secureReady = false;
  renderSecureBanner(); renderHostPeers();
}
function sendSasResult(id, ok, code) {
  const s = S.sessions.get(id);
  if (!s || s.role !== 'host' || s.peerDown) return;
  send({ t: 'desk', to: id, state: ok ? 'sas_ok' : 'sas_fail', code: String(code || '').slice(0, 16) });
}
function sasFailText(code) {
  const k = 'sas_fail_' + String(code || '');
  return t(I18N.ar[k] ? k : 'sas_unavailable');
}
function onSecureMsg(m) {
  if (!m || !S.secureArmed) return;
  if (m.desk) setSecureDesk(m.desk === 'secure');
  else if (m.ready) { S.secureReady = true; renderSecureBanner(); }
  else if (m.sas) {
    clearTimeout(S.sasTimer);
    if (S.sasFrom !== null) sendSasResult(S.sasFrom, !!m.sas.ok, m.sas.code);
    if (!m.sas.ok) toast(sasFailText(m.sas.code), true);
  }
  else if (['unavailable', 'handshake', 'update_needed', 'rejected', 'stale', 'lost'].includes(m.err)) secureDown(m.err);
  else if (m.err) toast(t('secure_failed_host'), true);
}
function setSecureDesk(on) {
  if (S.secureDesk === on) return;
  S.secureDesk = on;
  for (const s of S.sessions.values()) if (s.role === 'host') sendDeskTo(s.id, true);
  renderSecureBanner();
}
// tell a viewer which desktop the host is on, as THEY may see it: 'secure' only with the grant,
// otherwise 'protected' (`announceUser`: also say "back to the normal desktop")
function sendDeskTo(id, announceUser = false) {
  const s = S.sessions.get(id);
  if (!s || s.role !== 'host' || s.peerDown) return;
  const state = SecureGate.deskStateFor(s.perms, S.secureDesk || S.deskLocked);   // locked without a grant: 'protected'
  if (state !== 'user' || announceUser) send({ t: 'desk', to: id, state });
}
function renderSecureBanner() {
  $('#lock-banner').hidden = !(S.deskLocked && !S.secureDesk && isHosting());
  const el = $('#secure-host-banner');
  const on = S.secureArmed || S.secureAsking;
  el.hidden = !on;
  const rn = $('#secure-renew');
  const wanting = [...S.sessions.values()].filter((s) => s.role === 'host' && s.secureWanted && s.perms.control && !s.perms.secure && !s.peerDown);
  rn.hidden = S.secureAsking || S.secureArmed || !wanting.length;
  if (!on) return;
  el.textContent = S.secureAsking ? t('secure_uac_wait')
    : t('secure_banner_host') + (S.secureReady ? '' : ' — ' + t('secure_connecting')) + (S.secureDesk ? ' — ' + t('desk_secure') : '');
}
$('#secure-renew').addEventListener('click', () => {
  const list = [...S.sessions.values()].filter((s) => s.role === 'host' && s.secureWanted && s.perms.control && !s.perms.secure && !s.peerDown);
  if (list.length) grantSecure(list, S.secureMinutes, true);
});
// viewer: the host's input desktop changed, a grant arrived/ended, or a Ctrl+Alt+Del request finished
function onDesk(m) {
  const a = S.sessions.get(m.from);
  if (!a || a.role !== 'viewer') return;
  const st = String(m.state);
  if (st === 'sas_ok') return toast(t('sas_done'));
  if (st === 'sas_fail') return toast(sasFailText(m.code), true);
  if (st === 'sas_unavailable') return toast(t('sas_unavailable'), true);   // an older host
  if (st === 'secure_granted') { a.perms.secure = !!a.perms.control; toast(t('secure_granted_viewer')); if (a.id === S.active) renderActive(); return; }
  if (st === 'secure_denied') return toast(t('secure_denied_viewer'), true);
  if (st === 'helper_down') {
    a.perms.secure = false; a.deskState = 'user';
    toast(t('secure_down_viewer'), true);
    if (a.id === S.active) renderActive();
    send({ t: 'ctrl', to: a.id, op: 'refresh' });
    return;
  }
  if (st !== 'secure' && st !== 'user' && st !== 'protected') return;
  a.deskState = st;
  if (a.id === S.active) renderActive();
  send({ t: 'ctrl', to: a.id, op: 'refresh' });   // a fresh picture of the new desktop
}
// one capture serves everybody: use the best settings any viewer asked for
// H.264 only when the host turned it on, this PC can encode it, and EVERY live viewer can decode it.
function hostCodec() {
  if (!S.h264 || S.h264Sup !== true || !isHosting()) return 0;
  const live = hostSessions().filter((x) => !x.peerDown);
  // a viewer whose hello has not arrived yet has unknown caps (null, not "no H.264"): change nothing
  // until it says what it can decode, so a joiner never makes the existing H.264 viewers rebuild the encoder
  if (live.some((x) => !x.caps)) return S.codecApplied;
  return live.length && live.every((x) => x.caps?.h264) ? 1 : 0;
}
async function probeH264() {
  if (S.h264Sup === null) { try { S.h264Sup = !!(await invoke('h264_supported')); } catch { S.h264Sup = false; } }
  return S.h264Sup;
}
// what a viewer is served: what it asked for, or the "speed" settings while the automatic drop is on for it
const servedCfg = (x) => (x.aq?.active && x.cfg ? window.ZLAdapt.lowered(x.cfg, QUALITY.speed) : x.cfg);
function adaptQuality(s) {
  s.aq.eligible = window.ZLAdapt.canLower(s.cfg, QUALITY.speed);
  const ev = s.aq.tick(s.flow.w);
  if (!ev) return;
  logEvent('quality', `auto drop ${ev} viewer=${s.id}`);
  sendTo(s, { t: 'aq', on: ev === 'on' });
  applyHostCfg();
}
function applyHostCfg() {
  if (!isHosting()) return;
  const codec = hostCodec();
  let fps = 1, quality = 10, scale = 0.25, any = false;
  for (const x of hostSessions()) {
    const c = servedCfg(x);
    if (!c) continue;
    any = true;
    fps = Math.max(fps, c.fps); quality = Math.max(quality, c.quality); scale = Math.max(scale, c.scale);
  }
  if (!any) {
    // nobody has asked for anything (yet, or any more): go back to the defaults only if a viewer had changed them
    if (!S.cfgApplied && codec === S.codecApplied) return;
    S.cfgApplied = false; S.codecApplied = codec;
    const q = QUALITY.balanced;
    return void invoke('set_capture', { cfg: { monitor: S.hostMonitor, fps: q.fps, quality: q.quality, scale: q.scale, codec } }).catch(() => {});
  }
  S.cfgApplied = true; S.codecApplied = codec;
  for (const x of hostSessions()) x.flow?.setFps(servedCfg(x)?.fps ?? fps);
  invoke('set_capture', { cfg: { monitor: S.hostMonitor, fps, quality, scale, codec } }).catch(() => {});
}

/* host <-> viewers: who is here, where everybody points */
function onHello(m) {
  const s = S.sessions.get(m.from);
  if (s?.role !== 'host') return;
  s.name = String(m.name ?? '').slice(0, 60);
  { const tr = S.trusted.find((r) => r.viewer === m.from); if (tr && s.name && tr.name !== s.name.slice(0, ZLTrust.NAME_MAX)) { tr.name = s.name.slice(0, ZLTrust.NAME_MAX); persistTrust().catch(() => {}); renderTrustList(); } }   // the list shows the phone's name
  setCaps(s, m.caps);
  renderHostPeers(); renderSessionBar(); broadcastRoster(); mvSync();
  applyHostCfg();
  // the newcomer was left out of the H.264 stream until now: it needs an IDR to start
  if (S.codecApplied === 1 && s.caps.h264) { s.needKey = true; invoke('request_frame').catch(() => {}); }
}
/* ---- more than one mouse (mv-gate.js): who holds the real mouse, and the messages about it ----
 * Everything here does nothing while the switch is off. Viewers that do not know the new messages (caps.mv missing) are never sent
 * any; they keep working, and the host gives them the control from the peers list. */
function mvState(s) { return { t: 'ctrl', op: 'ctl_state', holder: S.controller, host: S.mvHostHeld && S.controller === null, mode: S.mvMode, control: !!s.perms.control, ...(S.mvAsks.has(s.id) ? { asked: true } : {}) }; }
function broadcastCtlState() {
  if (!S.mvEnabled) return;
  for (const s of hostSessions()) if (s.caps?.mv && !s.peerDown) sendTo(s, mvState(s));
}
function mvSync() {   // after anybody joined / left / went away: the control must still belong to someone who is here
  if (!S.mvEnabled) return;
  const ss = hostSessions();
  if (S.controller !== null && !ss.some((x) => x.id === S.controller)) S.controller = null;
  for (const id of [...S.mvAsks]) if (!ss.some((x) => x.id === id)) S.mvAsks.delete(id);
  if (!ss.length) S.mvHostHeld = false;
  if (S.controller === null && !S.mvHostHeld) {
    const one = ss.length === 1 ? ss[0] : null;
    if (one && ZLMv.autoHolder({ enabled: true, holder: null, count: 1, id: one.id, control: one.perms.control }) === one.id) { S.controller = one.id; S.controllerAt = Date.now(); }
  }
  renderHostPeers(); scheduleCursors(); broadcastCtlState();
}
function mvSetHolder(id) {
  if (S.controller === id) return;
  S.controller = id; S.controllerAt = Date.now(); S.mvHostHeld = id === null; S.mvAsks.delete(id);
  for (const x of S.sessions.values()) x.touching = false;   // Rust lifts every finger below
  invoke('release_all_input').catch(() => {});   // never leave the previous holder's keys held
  audit('control handed over: ' + (id === null ? 'this PC' : maskId(id)));
  renderHostPeers(); scheduleCursors(); broadcastCtlState();
}
function mvTake(s) {
  const d = ZLMv.takeDecision({ enabled: S.mvEnabled, mode: S.mvMode, control: s.perms.control, holder: S.controller, id: s.id });
  if (d.act === 'grant') mvSetHolder(s.id);
  else if (d.act === 'ask') { S.mvAsks.add(s.id); renderHostPeers(); broadcastCtlState(); toast(t('mv_asked', { name: peerLabel(s) })); }
  else if (d.act === 'same') sendTo(s, mvState(s));
  else sendTo(s, { t: 'ctrl', op: 'ctl_denied', reason: d.reason });
}
function mvRelease(s) {
  if (!S.mvEnabled || !ZLMv.mayRelease({ holder: S.controller, id: s.id })) return;
  mvSetHolder(null);
}
const mvAsked = () => [...S.mvAsks];
function mvGive(id) { const s = S.sessions.get(id); if (S.mvEnabled && s?.role === 'host' && s.perms.control) mvSetHolder(id); }
function mvHostTake() { if (!S.mvEnabled) return; S.mvHostHeld = true; S.mvAsks.clear(); S.controller === null ? (renderHostPeers(), broadcastCtlState()) : mvSetHolder(null); }
function mvSetControl(id, on) {
  const s = S.sessions.get(id);
  if (!S.mvEnabled || s?.role !== 'host') return;
  s.perms.control = !!on;
  if (!on) mvFingerLift(s);
  if (!on && S.controller === id) { mvSetHolder(null); return; }
  renderHostPeers(); if (s.caps?.mv) sendTo(s, mvState(s));
}
// «host first»: ask Rust now and then how long ago the person at this PC moved the mouse (only while the switch is on and somebody is connected)
let hostFirstTimer = null;
let localWatching = false;   // Rust's own thread is looking at the cursor (it keeps looking when this page's timers are slowed down)
function localWatchSet(on) {
  if (localWatching === on) return;
  localWatching = on;
  invoke('local_watch', { on }).catch(() => {});
}
function hostFirstSync() {
  const want = S.hostFirst;
  if (want && !hostFirstTimer) {
    hostFirstTimer = setInterval(() => {
      if (!isHosting()) { S.localLastAt = 0; localWatchSet(false); return; }
      localWatchSet(true);
      invoke('local_idle_ms').then((ms) => { S.localLastAt = ms >= 1e12 ? 0 : Date.now() - ms; }).catch(() => {});
    }, 100);
  } else if (!want && hostFirstTimer) { clearInterval(hostFirstTimer); hostFirstTimer = null; S.localLastAt = 0; localWatchSet(false); }
}
function pushTouchMode() { invoke('set_touch_mode', { on: S.mvEnabled && S.mvTouch }).catch(() => {}); }
// the switch / mode / labels were changed in Settings: everybody learns the new state; turning it off puts everything back as it was
function mvApply(was) {
  pushTouchMode();
  if (S.mvEnabled) { mvSync(); broadcastRoster(); }
  else {
    if (was) {
      for (const s of hostSessions()) if (s.caps?.mv && !s.peerDown) sendTo(s, { t: 'ctrl', op: 'ctl_state', off: true });
      S.controller = null; S.mvHostHeld = false; S.mvAsks.clear(); invoke('release_all_input').catch(() => {}); overlaySync([]);
      broadcastRoster();
    }
    renderHostPeers();
  }
}
// the pointers of the viewers on THIS PC's own screen: a transparent click-through window (Windows only; a no-op elsewhere)
let overlayKey = '';
function overlaySync(shared) {
  const list = S.mvEnabled && S.mvPointers ? shared.filter((x) => x.cursor && !x.peerDown).map((x) => ({ id: x.id, x: x.cursor.x, y: x.cursor.y, color: x.color, name: S.mvLabels ? x.name || peerLabel(x) : '' })) : [];
  const key = JSON.stringify(list);
  if (key === overlayKey) return;
  overlayKey = key;
  invoke('overlay_pointers', { list }).catch(() => {});
}
function broadcastRoster() {
  const shared = hostSessions();
  const list = shared.map((s) => ({ id: s.id, name: s.name, color: s.color }));
  for (const s of shared) send({ t: 'roster', to: s.id, list, ...ZLMv.extras({ enabled: S.mvEnabled, labels: S.mvLabels }) });
}
function onRoster(m) {
  const s = S.sessions.get(m.from);
  if (!s || s.role !== 'viewer' || !Array.isArray(m.list)) return;
  s.noLabels = m.lbl === false;
  s.roster = new Map(m.list.slice(0, 16).map((r) => [Number(r.id), { name: String(r.name ?? '').slice(0, 40), color: /^#[0-9a-f]{6}$/i.test(r.color) ? r.color : '#888888' }]));
  renderCtlNote(s);
}
let cursorTimer = null;
function scheduleCursors() {
  if (cursorTimer || hostSessions().length < (S.mvEnabled ? 1 : 2)) return;
  cursorTimer = setTimeout(() => { cursorTimer = null; broadcastCursors(); }, 80);
}
function broadcastCursors() {
  const shared = hostSessions();
  if (S.mvEnabled) overlaySync(shared);
  if (shared.length < 2) return;
  if (S.mvEnabled && !S.mvPointers) return;   // «show others' pointers» is off: nobody gets a pointer message
  const withCursor = shared.filter((x) => x.cursor && !x.peerDown);
  for (const s of shared) {
    const others = withCursor.filter((o) => o.id !== s.id).map((o) => ({ id: o.id, x: o.cursor.x, y: o.cursor.y }));
    sendTo(s, { t: 'cursors', ctl: S.controller, list: others, ...ZLMv.extras({ enabled: S.mvEnabled, labels: S.mvLabels }) });
  }
}
setInterval(() => { // the driver went idle: free the mouse
  if (isHosting() && !S.mvEnabled && S.controller !== null && Date.now() - S.controllerAt > CONTROL_IDLE_MS * 2) {
    S.controller = null; renderHostPeers(); scheduleCursors();
  }
}, 700);

function onCursors(m) {
  const s = S.sessions.get(m.from);
  if (!s || s.role !== 'viewer' || !Array.isArray(m.list)) return;
  s.ctl = m.ctl ?? null;
  s.noLabels = m.lbl === false;
  s.lastCursors = m.list.slice(0, 16);
  if (s.id === S.active && S.view === 'session') renderGhosts(s);
  renderCtlNote(s);
}
function renderCtlNote(s) {
  if (s.id !== S.active) return;
  renderSessionBar();
  renderTakeButton();
}
/* «take the control» (more than one mouse, viewer side): the host sends ctl_state while its switch is on; a host without it sends nothing,
 * so nothing changes for it. The button is shown only while the host says the switch is on and this viewer may control. */
function onCtlState(m, s) {
  if (m.off === true) { s.mv = undefined; s.mvWaiting = false; if (s.ctl !== undefined) s.ctl = null; }
  else { s.mv = { holder: m.holder ?? null, host: m.host === true, mode: m.mode === 'host' ? 'host' : 'ask', control: m.control !== false }; s.ctl = s.mv.holder; s.mvWaiting = m.asked === true; }
  if (s.id === S.active) { renderSessionBar(); renderTakeButton(); }
}
function takeMode(s) {
  const v = s?.mv;
  if (!v || !v.control) return null;
  if (v.holder === S.id) return 'release';
  return s.mvWaiting ? 'waiting' : 'take';
}
function renderTakeButton() {
  const b = $('#btn-take');
  const a = activeViewer();
  const mode = S.role === 'viewer' && a ? takeMode(a) : null;
  b.hidden = !mode;
  if (!mode) return;
  b.dataset.mode = mode; b.disabled = mode === 'waiting';
  b.textContent = t(mode === 'release' ? 'mv_release' : mode === 'waiting' ? 'mv_waiting' : 'mv_take');
}
$('#btn-take').addEventListener('click', () => {
  const a = activeViewer();
  const mode = a ? takeMode(a) : null;
  if (mode === 'take') { a.mvWaiting = a.mv.mode === 'host'; sendTo(a, { t: 'ctrl', op: 'ctl_take' }); }
  else if (mode === 'release') sendTo(a, { t: 'ctrl', op: 'ctl_release' });
  renderTakeButton();
});
// the pointers of the other viewers: a multiple of the old size, 0.2 .. 2, default 0.6 (it was 1 and was too big)
function clampPtr(v) { v = Number(v); return Number.isFinite(v) ? Math.min(2, Math.max(0.2, Math.round(v * 20) / 20)) : 0.6; }
function sizeGhost(el) {   // attributes, not CSS: the size must not depend on a stylesheet
  const k = S.ptrSize, svg = el.querySelector('svg');
  svg.setAttribute('width', String(+(16 * k).toFixed(1))); svg.setAttribute('height', String(+(22 * k).toFixed(1)));
  el.lastChild.style.marginBlockStart = `${+(14 * k).toFixed(1)}px`;
}
function applyPtrSize() { for (const el of document.querySelectorAll('.ghost')) sizeGhost(el); }
function makeGhost() {
  const el = document.createElement('div');
  el.className = 'ghost';
  el.innerHTML = '<svg viewBox="0 0 16 22" width="16" height="22" aria-hidden="true"><path d="M1 1l0 17 4.6-4.2 3 6.8 2.8-1.2-3-6.7 6.4 0z" fill="currentColor" stroke="#fff" stroke-width="1.2" stroke-linejoin="round"/></svg><span></span>';
  sizeGhost(el);
  return el;
}
// where the remote picture really is inside its (letterboxed) canvas element
function imageRect(cv) {
  const r = cv.getBoundingClientRect();
  if (!cv.width || !cv.height || !r.width || !r.height) return r;
  const k = Math.min(r.width / cv.width, r.height / cv.height);
  const w = cv.width * k, h = cv.height * k;
  return { left: r.left + (r.width - w) / 2, top: r.top + (r.height - h) / 2, width: w, height: h };
}
function renderGhosts(s) {
  const st = $('#stage').getBoundingClientRect();
  const r = imageRect(s.canvas);
  const seen = new Set();
  for (const c of s.lastCursors ?? []) {
    const id = Number(c.id);
    seen.add(id);
    let el = s.ghosts.get(id);
    if (!el) { el = makeGhost(); s.layer.append(el); s.ghosts.set(id, el); }
    const info = s.roster.get(id) ?? { name: fmtId(id), color: '#888888' };
    el.style.setProperty('--c', info.color);
    el.lastChild.textContent = s.noLabels ? '' : info.name || fmtId(id);
    el.style.left = `${r.left - st.left + num(c.x, 0, 1) * r.width}px`;
    el.style.top = `${r.top - st.top + num(c.y, 0, 1) * r.height}px`;
  }
  for (const [id, el] of s.ghosts) if (!seen.has(id)) { el.remove(); s.ghosts.delete(id); }
}

/* ------------------------------------------------------------------ direct (P2P) */
// One RTCPeerConnection per session, opt-in on BOTH sides (Settings), negotiated through the relay.
// Anything that goes wrong silently leaves the session on the relay.
function makeDirect(s, role) {
  return new window.ZLDirect({
    role,
    iceServers: S.ice,
    signal: (o) => send({ t: 'rtc', to: s.id, ...o }),
    onCtlMessage: (m) => onPeerCtl(s, m),
    onMediaMessage: (buf) => onPeerMedia(s, buf),
    onState: (st, prev) => onRouteChange(s, st, prev),
    onMediaIdle: role !== 'viewer' ? undefined : () => {
      if (s.peerDown || S.linkDown || s.deskState === 'protected') return false;   // no picture is expected right now
      sendTo(s, { t: 'ctrl', op: 'refresh' });
      return true;
    },
    canRetry: () => S.direct && S.sessions.get(s.id) === s && !S.linkDown && S.ws?.readyState === WebSocket.OPEN,
  });
}
function maybeStartDirect(s) {
  if (!s || s.role !== 'viewer' || s.rtc || !S.direct || !rtcSupported() || !s.caps?.rtc || S.linkDown || S.sessions.get(s.id) !== s) return;
  s.rtc = makeDirect(s, 'viewer');
  s.rtc.start();
}
function closeDirect(s, notify) {
  const d = s.rtc;
  if (!d) return;
  s.rtc = null;
  s.rtcClosing = true;   // teardown's own final 'relay' state change must not release keys or send anything
  try { d.teardown({ notify }); } catch { /* already closed */ }
  s.rtcClosing = false;
}
// relay: the peer's signaling
function onRtc(m) {
  const s = S.sessions.get(m.from);
  if (!s || !S.direct || !rtcSupported() || !s.caps?.rtc) return;
  if (!s.rtc) {
    if (s.role !== 'host' || m.op !== 'offer') return;   // only the host answers, and only to an offer
    s.rtc = makeDirect(s, 'host');
  }
  s.rtc.handleSignal(m);
}
// a peer changed its capabilities (a toggle in its settings)
function onCaps(m) {
  const s = S.sessions.get(m.from);
  if (!s) return;
  const hadRtc = !!s.caps?.rtc;
  setCaps(s, m.caps);
  if (!s.caps.rtc) closeDirect(s, false);
  else if (!s.rtc) maybeStartDirect(s);
  else if (!hadRtc) s.rtc.retryNow();   // the peer just enabled direct: an exhausted viewer starts over now instead of waiting out its cool-down
  if (s.role === 'host') applyHostCfg();
}
window.addEventListener('online', () => { for (const s of S.sessions.values()) s.rtc?.retryNow(); });   // a different network may allow what the last one did not
function broadcastCaps() {
  for (const s of S.sessions.values()) send({ t: 'caps', to: s.id, caps: myCaps(s.role === 'host' ? 'host' : 'viewer') });
}
// JSON that came over the direct channel. `from` is OUR knowledge of who is on the other end, never a claim of the sender.
function onPeerCtl(s, m) {
  if (S.sessions.get(s.id) !== s || !m || typeof m.t !== 'string') return;
  m.from = s.id;
  if (m.t === 'input') { if (s.role === 'host') onRemoteInput(m, s); }
  else if (m.t === 'ctrl') { if (s.role === 'host') onCtrl(m, s); else onHostCtrl(m, s); }
  else if (m.t === 'cursors') onCursors(m);
  else if (m.t === 'echo') { if (s.role === 'viewer') onEcho(m, s); }
}
// a media frame that came over the direct channel: video/audio for a viewer only (files and clipboard stay on the relay)
function onPeerMedia(s, buf) {
  if (S.sessions.get(s.id) !== s || s.role !== 'viewer' || buf.byteLength < 6) return;
  const kind = new Uint8Array(buf)[4];
  if (kind !== 1 && kind !== 3 && kind !== 5) return;
  new DataView(buf).setUint32(0, s.id);
  onBinary(buf);
}
function onRouteChange(s, st, prev) {
  if (S.sessions.get(s.id) !== s) return;
  // only a real flip of a live session counts: not the teardown of one that is being closed / dropped
  if (st !== prev) logEvent('route', `${maskId(s.id)} ${prev} -> ${st}`);
  if (!s.rtcClosing && !s.peerDown && (st === 'direct') !== (prev === 'direct')) {
    // the path changed under the stream: the picture must restart cleanly...
    if (s.role === 'host') {
      s.needKey = true; s.flow?.flush(); s.unackedSince = 0;
      // ...and what THIS viewer holds must not stay held. Windows has one keyboard/pointer shared by every viewer,
      // so nothing is released unless this session is the one driving it right now.
      if (S.controller === s.id) invoke('release_all_input').catch(() => {});
      invoke('request_frame').catch(() => {});
    } else if (!S.linkDown) { sendTo(s, { t: 'ctrl', op: 'release' }); sendTo(s, { t: 'ctrl', op: 'refresh' }); }
  }
  renderHostPeers(); renderRoute();
}

/* ------------------------------------------------------------------ sessions */
function addSession(id, role, init) {
  const old = S.sessions.get(id);
  if (old) disposeSession(old);
  const used = new Set([...S.sessions.values()].map((x) => x.color));
  const s = {
    id, role, perms: init.perms, screens: init.screens ?? [], name: init.name ?? '', peerDown: false,
    caps: null, capsTimer: null, rtc: null, rtcClosing: false, needKey: false,
    chat: [], unread: 0,
    color: PALETTE.find((c) => !used.has(c)) ?? PALETTE[S.sessions.size % PALETTE.length],
  };
  if (role === 'viewer') {
    const prim = s.screens.findIndex((x) => x.primary);
    Object.assign(s, {
      lastFrameAt: performance.now(), echoAt: performance.now(), rtt: null, probes: 0, probeAt: 0, stalled: false, received: 0, shown: 0,
      quality: 'balanced', monitor: Math.max(0, prim), viewonly: false, waiting: true, waitLong: false, bornAt: performance.now(),
      latest: null, decoding: false, frames: 0, bytes: 0, lastStat: performance.now(), statsText: '', vdec: null, lastKind: 1,
      roster: new Map(), ghosts: new Map(), lastCursors: [], ctl: null,
    });
    createViewerDom(s);
  } else {
    s.cursor = null; s.cfg = null;
    // a peer that never sends its hello (a very old build) counts as "no extra caps" after a few seconds
    s.capsTimer = setTimeout(() => { s.capsTimer = null; if (!s.caps && S.sessions.get(id) === s) { s.caps = normCaps(null); applyHostCfg(); recSync(); } }, 5000);
  }
  S.sessions.set(id, s);
  if (role === 'host') recSync();   // unknown caps until its hello: recording pauses at once
  markBusy();
  logEvent('session-start', `${role} ${maskId(id)}`);
  return s;
}
function disposeSession(s) {
  mvFingerLift(s);
  s.voice?.dispose(); VOICE.eng?.dropRx(s.id);
  clearTimeout(s.capsTimer); s.capsTimer = null;
  closeDirect(s, true);
  s.blobOut?.cancel(false); s.blobOut = null; s.blobIn?.drop(); s.blobIn = null;
  if (s.role === 'viewer') { try { s.vdec?.close(); } catch { /* closed */ } s.vdec = null; }
  if (s.role === 'viewer') { try { s.dec?.close(); } catch { /* closed */ } s.dec = null; s.latest = null; s.canvas?.remove(); s.layer?.remove(); s.canvas = null; s.layer = null; }
}
function createViewerDom(s) {
  const cv = document.createElement('canvas');
  cv.className = 'screen'; cv.tabIndex = 0; cv.hidden = true;
  cv.setAttribute('aria-label', t('remote_screen'));
  const layer = document.createElement('div');
  layer.className = 'cursors'; layer.hidden = true;
  $('#stage').prepend(cv, layer);   // before the overlays, so they stay on top
  s.canvas = cv; s.layer = layer; s.ctx = cv.getContext('2d', { alpha: false });
  wireCanvas(s);
}

function endSession(id, msg, { notify = true, error = false } = {}) {
  const s = S.sessions.get(id);
  if (!s) return;
  if (notify) send({ t: 'bye', to: id, reason: 'closed' });
  failLiveTransfers(id);
  closeDirect(s, false);   // the peer learns the session is over from `bye`, no separate rtc end needed
  disposeSession(s);
  S.sessions.delete(id);
  markBusy();
  logEvent('session-end', `${s.role} ${maskId(id)} ${msg || ''} ${notify ? '' : '(by peer/relay)'}`);
  voiceSync();
  const wasHost = s.role === 'host';
  if (wasHost && notify) dropReturn(id);   // this PC ended it on purpose: that viewer does not walk back in
  if (wasHost) { blankRelease(id, 'session ended'); recSync(); }
  hostAudioSync();
  if (wasHost) syncSecureArm();
  if (S.controller === id) { S.controller = null; if (wasHost) invoke('release_all_input').catch(() => {}); }
  if (S.lastDriver === id) S.lastDriver = null;
  if (wasHost && !isHosting()) {   // the sharing is over (viewing other devices may well go on)
    S.controller = null; S.lastDriver = null; S.cfgApplied = false; S.codecApplied = 0;
    S.room = { chat: [], unread: 0 };
    invoke('stop_capture').catch(() => {}); invoke('keep_awake', { on: false }).catch(() => {});
    if (S.rotate && !S.unattended) newPassword();
  }
  if (S.sessions.size === 0) {
    clearTimeout(S.downTimer); S.linkDown = false; S.active = null;
    appWindow.setFullscreen(false).catch(() => {});
    $('#chat-log').replaceChildren(); $('#transfers').replaceChildren();
    showView('home');
    setTimeout(checkUpdate, 5000);   // the sessions are over: a good moment to look for an update
  } else {
    // the tab on screen is gone: move to the nearest one of the same kind, else to whatever is left
    if (S.active === id || (S.active === HOST_TAB && !isHosting())) {
      const other = viewerSessions().at(-1)?.id ?? null;
      S.active = isHosting() && (wasHost || other === null) ? HOST_TAB : other;
    }
    if (isHosting()) { broadcastRoster(); scheduleCursors(); applyHostCfg(); mvSync(); }
    renderSessions(); renderActive();
    if (viewerSessions().length) applyCfgAll();
  }
  if (msg) toast(msg, error);
}
function endAll(msg, opts = {}) {
  let first = true;
  for (const id of [...S.sessions.keys()]) { endSession(id, first ? msg : null, opts); first = false; }
}
// stop sharing this PC; the devices this PC is viewing stay connected
function endHosting(msg) {
  let first = true;
  for (const s of hostSessions()) { endSession(s.id, first ? msg : null); first = false; }
}
function onBye(m) {
  if (S.pending && m.from === S.pending.to) return failPending(t('err_rejected'));
  if (S.hostPending.has(m.from)) return dropHostPending(m.from, false);
  const s = S.sessions.get(m.from);
  if (s) {
    const restarted = m.reason === 'restarted';
    const msg = restarted ? t('ended_restarted') : m.reason === 'replaced' ? t('ended_replaced') : m.reason === 'timeout' ? t('ended_timeout') : t('ended_peer');
    if (s.role === 'host' && m.reason === 'closed' && Date.now() - S.restartAt > 120_000) dropReturn(m.from);   // it left on purpose
    const again = restarted && s.role === 'viewer', quiet = !(S.view === 'session' && S.active === s.id);
    endSession(m.from, msg, { notify: false });
    if (again) autoReconnect(m.from, quiet);   // the other app came back (usually after an update): join it again
  }
}

/* ------------------------------------------------------------------ keeping a session alive (viewer side) */
const STALL_ECHO_MS = 12_000;     // a host that answers pings has been silent this long
const PROBE_EVERY_MS = 8_000;     // an old host (no ping): no picture for this long -> ask for one
const STALL_PROBE_MS = 25_000;    // ...and still nothing after several requests
const RECONNECT_GAP_MS = 120_000; // at most one automatic reconnect per device in this time
const AUTO_TRIES = 6;             // after "the other side restarted": attempts, 10 s apart
let AUTO_RETRY_MS = 10_000;       // the gap between those attempts (a variable only so the tests can shorten it)
let UPDATE_TRIES = 12;            // the other app is installing an update: attempts, AUTO_RETRY_MS apart (about 2 minutes)

function markBusy() { S.lastBusyAt = Date.now(); }
function rememberPassword(id, pw) {
  const old = S.recall.get(id); S.recall.delete(id);
  S.recall.set(id, { pw, triedAt: old?.triedAt ?? 0 });
  while (S.recall.size > 20) S.recall.delete(S.recall.keys().next().value);
}
function dropPending() {
  if (!S.pending) return;
  clearTimeout(S.pending.timer);
  const to = S.pending.to; S.pending = null; setConnecting(false);
  if ($('#dlg-password').open) $('#dlg-password').close('cancel-silent');
  send({ t: 'bye', to, reason: 'cancel' });
}
function connectAgain(id, left, quiet) {
  const r = S.recall.get(id);
  if (!r || S.sessions.has(id) || S.pending) return;   // connected already, or busy with something else
  if (!S.online) { if (left > 0) S.retryTimer = setTimeout(() => connectAgain(id, left - 1, quiet), AUTO_RETRY_MS); return; }
  startConnect(String(id), { pw: r.pw, recall: true, quiet, auto: { id, left, quiet } });
}
function autoReconnect(id, quiet) {
  if (!S.recall.has(id)) return;
  clearTimeout(S.retryTimer);
  S.retryTimer = setTimeout(() => connectAgain(id, AUTO_TRIES - 1, quiet), 1500);
}
// a reconnect attempt that found the other side not there yet: try again later (true = handled)
function retryAuto() {
  const a = S.pending?.auto;
  if (!a || a.left <= 0) return false;
  dropPending();
  clearTimeout(S.retryTimer);
  S.retryTimer = setTimeout(() => (a.upd ? connectAfterUpdate({ ...a, left: a.left - 1 }) : connectAgain(a.id, a.left - 1, a.quiet)), AUTO_RETRY_MS);
  return true;
}
// a connect the person started was refused because the other app is installing an update (it is back in a minute or two):
// keep trying by ourselves. The password is the saved one if there was one; otherwise it is asked for when the other side answers.
function connectAfterUpdate(a) {
  if (S.sessions.has(a.id) || S.pending) return;   // connected meanwhile, or busy with something else
  if (!S.online) { if (a.left > 0) S.retryTimer = setTimeout(() => connectAfterUpdate({ ...a, left: a.left - 1 }), AUTO_RETRY_MS); return; }
  startConnect(String(a.id), { pw: a.pw, auto: a });
}
function reconnectSession(s, byHand = false) {
  logEvent('stall', `${maskId(s.id)} echo=${Math.round(performance.now() - s.echoAt)}ms frame=${Math.round(performance.now() - s.lastFrameAt)}ms byHand=${byHand}`);
  const r = S.recall.get(s.id);
  const now = Date.now();
  if (!r || (!byHand && now - r.triedAt < RECONNECT_GAP_MS)) {
    s.stalled = true; if (s.id === S.active) renderActive();
    return false;
  }
  r.triedAt = now;
  const quiet = !(S.view === 'session' && S.active === s.id), id = s.id;
  toast(t('stall_reconnecting'));
  endSession(id, null);   // our bye also ends the dead session on the relay and at the other side
  clearTimeout(S.retryTimer);
  S.retryTimer = setTimeout(() => connectAgain(id, 1, quiet), 800);
  return true;
}
function onEcho(m, s) {
  const now = performance.now(), rtt = now - Number(m.ts);
  if (!(rtt >= 0 && rtt < 600_000)) return;
  s.rtt = s.rtt === null ? rtt : s.rtt * 0.7 + rtt * 0.3;
  s.echoAt = now; s.hostCapAge = Number(m.cap) || 0;
}
// is this viewer session still alive? A still screen sends no picture, so silence alone proves nothing.
function watchViewer(s, now) {
  const myLineDead = Date.now() - S.lastPong > 35_000;   // no pong for two rounds (sleep, half-open socket): our silence, not theirs
  if (S.linkDown || myLineDead || s.peerDown || s.deskState === 'protected') { s.lastFrameAt = s.echoAt = now; s.probes = 0; s.bornAt = now; return; }   // nothing can be expected now
  // no picture at all after a few seconds (and the line is fine): say what usually causes it, instead of a black rectangle
  if (s.waiting && !s.waitLong && now - s.bornAt > 6000) { s.waitLong = true; logEvent('no-picture', maskId(s.id)); if (s.id === S.active) renderActive(); }
  if (s.stalled) return;
  if (s.caps?.echo) {
    sendTo(s, { t: 'ctrl', op: 'echo', ts: now });
    if (now - s.echoAt > STALL_ECHO_MS) reconnectSession(s);
    return;
  }
  // an older host: ask for a picture, which a living host always answers with a frame
  if (now - s.lastFrameAt < PROBE_EVERY_MS) { s.probes = 0; return; }
  if (s.probes >= 3 && now - s.lastFrameAt > STALL_PROBE_MS) return void reconnectSession(s);
  if (now - s.probeAt >= PROBE_EVERY_MS) { s.probeAt = now; s.probes++; sendTo(s, { t: 'ctrl', op: 'refresh' }); }
}
setInterval(() => { const now = performance.now(); for (const s of viewerSessions()) watchViewer(s, now); }, 2000);
function frameArrived(s) {
  s.lastFrameAt = performance.now(); s.probes = 0;
  if (s.stalled) { s.stalled = false; if (s.id === S.active) renderActive(); }
}

/* ---- views + tabs ---- */
function showView(v) {
  S.view = v;
  $('#home').hidden = v !== 'home';
  $('#session').hidden = v !== 'session';
  renderSessions(); renderActive();
  if (viewerSessions().length) applyCfgAll();
  if (v === 'session') activeViewer()?.canvas?.focus();
}
function tabButton(label, selected, onSelect, onClose) {
  const wrap = document.createElement('span');
  wrap.className = 'stab' + (selected ? ' on' : '');
  const b = document.createElement('button');
  b.type = 'button'; b.role = 'tab'; b.textContent = label; b.setAttribute('aria-selected', String(selected));
  b.onclick = onSelect;
  wrap.append(b);
  if (onClose) {
    const x = document.createElement('button');
    x.type = 'button'; x.className = 'stab-x'; x.textContent = '✕';
    x.title = t('close_session'); x.setAttribute('aria-label', t('close_session'));
    x.onclick = onClose;
    wrap.append(x);
  }
  return wrap;
}
function renderSessions() {
  renderUpdate();
  const bar = $('#sessbar');
  bar.hidden = S.sessions.size === 0;
  if (bar.hidden) { bar.replaceChildren(); return; }
  const items = [tabButton(t('tab_home'), S.view === 'home', () => showView('home'))];
  if (isHosting()) {
    items.push(tabButton(t('host_tab', { n: hostSessions().length }), S.view === 'session' && S.role === 'host',
      () => { S.active = HOST_TAB; showView('session'); }));
  }
  for (const s of viewerSessions()) {
    items.push(tabButton(deviceName(s.id, s.name) || fmtId(s.id), S.view === 'session' && s.id === S.active,
      () => { S.active = s.id; showView('session'); }, () => endSession(s.id, t('ended'))));
  }
  bar.replaceChildren(...items);
}

function renderActive() {
  const viewer = S.role === 'viewer';
  const a = activeViewer();
  for (const s of S.sessions.values()) {
    if (s.role !== 'viewer') continue;
    const on = s === a && S.view === 'session';
    s.canvas.hidden = !on; s.layer.hidden = !on;
  }
  $('#host-view').hidden = S.role !== 'host';
  $('#waiting').hidden = !(viewer && a && a.waiting);
  $('#waiting').textContent = t(a?.waitLong ? 'waiting_screen_long' : 'waiting_screen');
  $('#stall').hidden = !(viewer && a?.stalled);
  $('#monitor-wrap').hidden = !a || a.screens.length < 2;
  $('#quality-wrap').hidden = !viewer;
  $('#viewonly-wrap').hidden = !a || !a.perms.control;
  $('#btn-full').hidden = !viewer;
  $('#btn-lang').hidden = !a || !a.perms.control;
  $('#btn-sas').hidden = !a || !a.perms.control || !a.perms.secure;
  const badge = $('#desk-badge');
  const ds = viewer && a ? a.deskState : null;
  badge.hidden = !(ds === 'secure' || ds === 'protected');
  badge.textContent = t(ds === 'protected' ? 'desk_protected' : 'desk_secure');
  if (viewer && a) a.canvas.classList.toggle('protected', ds === 'protected');   // never show a stale picture behind the notice
  renderSecureBanner();
  renderRecViewer();
  $('#btn-shot').hidden = !viewer || !a;
  $('#btn-sound').hidden = !a || !audioSupported();
  $('#btn-sound').setAttribute('aria-pressed', String(!!a?.audioOn));
  renderVoice();
  $('#btn-sendfile').disabled = viewer ? !a?.perms.files : !hostSessions().some((s) => s.perms.files);
  if (a) {
    const sel = $('#monitor');
    sel.replaceChildren(...a.screens.map((s, i) => new Option(`${i + 1}: ${s.width}×${s.height}${s.primary ? ' ★' : ''}`, i)));
    sel.value = String(a.monitor);
    $('#quality').value = a.quality;
    $('#viewonly').checked = a.viewonly;
  }
  $('#stats').textContent = a && !a.waiting ? a.statsText : '';
  renderRoute();
  renderSessionBar(); renderChat(); applyTransferFilter(); renderHostPeers(); renderLink();
  if (a && S.view === 'session') renderGhosts(a);
}
function renderCtl(a) {
  if (!a || a.ctl == null) return '';
  if (a.ctl === S.id) return t('ctl_you');
  const who = a.roster.get(a.ctl)?.name || fmtId(a.ctl);
  return t('ctl_other', { name: who });
}
function renderSessionBar() {
  if (S.role === null) return;
  const viewer = S.role === 'viewer';
  const a = activeViewer();
  const badge = $('#role-badge');
  badge.textContent = t(viewer ? 'role_viewer' : 'role_host');
  badge.classList.toggle('host', !viewer);
  $('#peer-label').textContent = viewer ? (a ? peerLabel(a) : '') : t('host_count', { n: hostSessions().length });
  $('#perm-note').textContent = viewer && a ? (!a.perms.control ? t('view_only_note') : renderCtl(a)) : '';
  $('#host-msg').textContent = t('host_msg_multi');
  $('#host-title').textContent = t('viewers_now');
  renderTakeButton();
}
// «give the control» / «take it back» / «watch only ⇄ control» per person (only while several viewers is on)
function mvButtons(s, chip) {
  if (!S.mvEnabled) return [];
  const btn = (text, fn) => { const b = document.createElement('button'); b.type = 'button'; b.className = 'btn small'; b.textContent = text; b.onclick = fn; return b; };
  const out = [];
  if (S.mvAsks.has(s.id)) { chip.textContent = t('mv_asks'); chip.classList.add('on'); }
  if (s.caps && !s.caps.mv) chip.textContent += ` · ${t('mv_no_handover')}`;
  if (S.controller === s.id) out.push(btn(t('mv_take_back'), () => mvHostTake()));
  else if (s.perms.control) out.push(btn(t('mv_give'), () => mvGive(s.id)));
  out.push(btn(s.perms.control ? t('mv_make_watch') : t('mv_make_control'), () => mvSetControl(s.id, !s.perms.control)));
  return out;
}
function renderHostPeers() {
  const ul = $('#host-peers');
  ul.replaceChildren(...hostSessions().map((s) => {
    const li = document.createElement('li');
    const dot = document.createElement('i'); dot.className = 'dot'; dot.style.background = s.color;
    const nm = document.createElement('span'); nm.className = 'who'; nm.dir = 'ltr'; nm.textContent = peerLabel(s);
    const chip = document.createElement('span'); chip.className = 'chip2';
    chip.textContent = S.controller === s.id ? t('controlling_now') : s.perms.control ? t('chip_control') : t('chip_view');
    if (S.controller === s.id) chip.classList.add('on');
    if (s.rtc?.state === 'direct') chip.textContent += ` · ${t('route_direct')}`;
    if (s.peerDown) chip.textContent = t('peer_down');
    const kick = document.createElement('button');
    kick.type = 'button'; kick.className = 'btn danger small'; kick.textContent = t('kick');
    kick.onclick = () => endSession(s.id, t('ended'));
    const vb = hostVoiceBtn(s);
    const mvb = mvButtons(s, chip);
    li.append(dot, nm, chip, ...mvb, ...(vb ? [vb] : []), kick);
    return li;
  }));
}

/* ------------------------------------------------------------------ viewer: video + input */
function onVideo(s, buf) {
  frameArrived(s);
  s.received++; s.bytes += buf.byteLength;   // what ARRIVED (frames counts what was drawn)
  if (s.caps?.fa) sendTo(s, { t: 'ctrl', op: 'fa', l: buf.byteLength });
  s.latest = buf;
  if (!s.decoding) pump(s);
}
function onH264(s, buf) {
  if (!window.ZLVideoDecoder || !s.ctx) return;
  frameArrived(s);
  if (!s.vdec) {
    s.vdec = new window.ZLVideoDecoder(s.ctx, {
      onNeedKey: () => { if (S.sessions.has(s.id)) sendTo(s, { t: 'ctrl', op: 'refresh' }); },
      onFrame: () => {
        s.frames++; s.lastKind = 5;
        if (s.waiting) { s.waiting = false; s.waitLong = false; if (s.id === S.active) renderActive(); }
      },
    });
  }
  s.bytes += buf.byteLength;
  s.vdec.push(buf);
}
// a decode that never settles must not stop the picture for good
const DECODE_TIMEOUT_MS = 4000;
function decodeFrame(blob) {
  return new Promise((resolve, reject) => {
    let late = false;
    const h = setTimeout(() => { late = true; reject(new Error('decode timeout')); }, DECODE_TIMEOUT_MS);
    createImageBitmap(blob).then((b) => { if (late) b.close(); else { clearTimeout(h); resolve(b); } }, (e) => { clearTimeout(h); reject(e); });
  });
}
async function pump(s) {
  s.decoding = true;
  while (s.latest) {
    const buf = s.latest; s.latest = null;
    try {
      const bmp = await decodeFrame(new Blob([new Uint8Array(buf, 5)], { type: 'image/jpeg' }));
      if (!s.canvas || !S.sessions.has(s.id)) { bmp.close(); break; }
      if (s.canvas.width !== bmp.width || s.canvas.height !== bmp.height) { s.canvas.width = bmp.width; s.canvas.height = bmp.height; }
      s.ctx.drawImage(bmp, 0, 0);
      bmp.close();
      s.frames++; s.shown++; s.lastKind = 1;
      if (s.waiting) { s.waiting = false; s.waitLong = false; if (s.id === S.active) renderActive(); }
    } catch { /* corrupt frame: skip */ }
  }
  s.decoding = false;
}
setInterval(() => { // per-session throughput, shown for the tab you are looking at
  const now = performance.now();
  for (const s of S.sessions.values()) {
    if (s.role !== 'viewer') continue;
    const dt = Math.max(0.5, (now - s.lastStat) / 1000); s.lastStat = now;
    s.statsText = `${Math.round(s.frames / dt)} ${t('fps_unit')} · ${Math.round(s.bytes / 1024 / dt)} ${t('kbs_unit')} · ${t(s.lastKind === 5 ? 'codec_h264' : 'codec_jpeg')}`;
    s.frames = 0; s.bytes = 0;
  }
  const a = activeViewer();
  $('#stats').textContent = a && !a.waiting ? a.statsText : '';
  renderRoute();
}, 1000);
// the host lowered (or restored) the picture because the line is slow: say so, and keep saying so while it lasts
function onAq(m, s) {
  s.aq = m.on === true;
  toast(t(s.aq ? 'aq_on' : 'aq_off'));
  renderRoute();
}
function renderRoute() {
  const a = activeViewer();
  const b = $('#route-badge');
  b.hidden = !a || a.waiting;
  if (!b.hidden) { b.textContent = t(a.rtc?.state === 'direct' ? 'route_direct' : 'route_relay'); b.classList.toggle('direct', a.rtc?.state === 'direct'); }
  const q = $('#aq-badge');
  q.hidden = !a || a.waiting || !a.aq;
  const l = $('#lat-badge');
  l.hidden = !a || a.waiting || a.rtt === null;
  if (!l.hidden) {
    const ms = Math.round(a.rtt);
    l.textContent = t('lat_label', { ms });
    l.dataset.level = ms < 150 ? 'good' : ms < 350 ? 'mid' : 'bad';
    l.title = ms < 350 ? '' : t('lat_hint');
  }
}
$('#stall-retry').addEventListener('click', () => {
  const a = activeViewer(); if (!a) return;
  if (!reconnectSession(a, true)) { const id = a.id; endSession(id, null); $('#remote-id').value = fmtId(id); startConnect(String(id)); }
});
$('#stall-end').addEventListener('click', () => { const a = activeViewer(); if (a) endSession(a.id, t('ended')); });

function sendCfg(s, fps) {
  const q = QUALITY[s.quality] ?? QUALITY.balanced;
  sendTo(s, { t: 'ctrl', op: 'cfg', monitor: s.monitor, fps: fps ?? q.fps, quality: q.quality, scale: q.scale });
}
// the tab you look at streams at full rate, the others only trickle (saves CPU, RAM and bandwidth)
function applyCfgAll() {
  for (const s of S.sessions.values()) {
    if (s.role !== 'viewer') continue;
    const on = s.id === S.active && S.view === 'session';
    sendCfg(s, on ? undefined : BACKGROUND_FPS);
    sendAudioFlag(s);
    if (on) sendTo(s, { t: 'ctrl', op: 'refresh' });
  }
}
$('#quality').addEventListener('change', () => { const a = activeViewer(); if (!a) return; a.quality = $('#quality').value; a.aq = false; sendCfg(a); renderRoute(); });
$('#monitor').addEventListener('change', () => { const a = activeViewer(); if (!a) return; a.monitor = Number($('#monitor').value) || 0; a.waiting = true; a.waitLong = false; a.bornAt = performance.now(); renderActive(); sendCfg(a); });

/* ---- screenshots of the screen being looked at: save to the Downloads folder, copy to the clipboard (PNG of what is on the canvas now) ---- */
const shotBlob = (s) => new Promise((res) => {
  const cv = s?.canvas;
  if (!cv || !(cv.width > 1) || s.waiting || s.deskState === 'protected') return res(null);   // nothing to take, or a screen that must not be copied
  cv.toBlob((b) => res(b), 'image/png');
});
const shotStamp = () => { const d = new Date(), p = (n) => String(n).padStart(2, '0'); return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`; };
async function saveShot(s, blob) {
  const buf = new Uint8Array(await blob.arrayBuffer());
  const id = (0xF0000000 + Math.floor(Math.random() * 0x0fffffff)) >>> 0;   // a transfer slot of its own (random, from the top of the range)
  const name = `ZakiLink-${String(s.id)}-${shotStamp()}.png`;
  try {
    await invoke('file_open_write', { id, name, size: buf.length });
    await invoke('file_write_chunk', buf, { headers: { 'x-id': String(id) } });
    const path = await invoke('file_close', { id, complete: true });
    toast(t('shot_saved', { name: String(path || name).split(/[\\/]/).pop() }));
    return true;
  } catch { invoke('file_close', { id, complete: false }).catch(() => {}); toast(t('shot_fail'), true); return false; }
}
async function copyShot(blob) {
  try {
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
    // noted as ours: the clipboard sync must not send this picture of the other screen back to that screen
    try { clip.seq = await invoke('clip_seq'); clip.last = ''; } catch { /* the sync will see it as a change: it is only a picture of that screen */ }
    toast(t('shot_copied'));
    return true;
  }
  catch { toast(t('shot_copy_fail'), true); return false; }
}
async function takeShot(s, what) {
  const blob = await shotBlob(s);
  if (!blob) return toast(t('shot_none'), true);
  // copy first: the browser lets a page write the clipboard only shortly after the click, and saving to disk can take a moment
  if (what === 'copy' || what === 'both') await copyShot(blob);
  if (what === 'save' || what === 'both') await saveShot(s, blob);
}
let shotFor = null;
function closeShotMenu() { $('#shot-menu').hidden = true; shotFor = null; }
function openShotMenu(s, x, y) {
  const m = $('#shot-menu');
  shotFor = s;
  m.hidden = false;
  m.style.left = Math.max(4, Math.min(x, innerWidth - m.offsetWidth - 4)) + 'px';
  m.style.top = Math.max(4, Math.min(y, innerHeight - m.offsetHeight - 4)) + 'px';
  $('#shot-save').focus();
}
$('#shot-save').addEventListener('click', () => { const s = shotFor; closeShotMenu(); if (s) takeShot(s, 'save'); });
$('#shot-copy').addEventListener('click', () => { const s = shotFor; closeShotMenu(); if (s) takeShot(s, 'copy'); });
document.addEventListener('pointerdown', (e) => { if (!$('#shot-menu').hidden && !e.target.closest('#shot-menu')) closeShotMenu(); }, true);
document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !$('#shot-menu').hidden) closeShotMenu(); });
$('#btn-shot').addEventListener('click', () => { const a = activeViewer(); if (a) takeShot(a, 'both'); });   // the toolbar button: saved AND copied

function wireCanvas(s) {
  const cv = s.canvas;
  const can = () => s.perms.control && !s.viewonly;
  const sendIn = (o) => { if (can()) { S.lastInputAt = Date.now(); sendTo(s, { t: 'input', ...o }); } };
  s.sendIn = sendIn;
  const norm = (e) => {
    const r = imageRect(cv);
    return { x: Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)), y: Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)) };
  };
  let pendingMove = null;
  cv.addEventListener('pointermove', (e) => {
    if (!can()) return;
    const first = pendingMove === null;
    pendingMove = norm(e);
    if (first) requestAnimationFrame(() => { if (pendingMove) sendIn({ k: 'mm', ...pendingMove }); pendingMove = null; });
  });
  let swallowedRight = false;   // this right press was the screenshot menu's (decided at the press, so its release follows it)
  cv.addEventListener('pointerdown', (e) => {
    cv.focus();
    swallowedRight = false;
    if (!can()) return;
    if (e.button === 2 && e.shiftKey) { swallowedRight = true; return; }   // Shift + right-click is the screenshot menu, not a click on the other screen
    e.preventDefault();
    cv.setPointerCapture(e.pointerId);
    sendIn({ k: 'mm', ...norm(e) });
    sendIn({ k: 'md', b: e.button });
  });
  cv.addEventListener('pointerup', (e) => {
    if (e.button === 2 && swallowedRight) { swallowedRight = false; return; }
    if (!can()) return;
    sendIn({ k: 'mm', ...norm(e) });
    sendIn({ k: 'mu', b: e.button });
  });
  // right-click: a menu «save / copy a screenshot» when nothing can be sent to the other screen (view only), or with Shift held
  // (then the click is not sent either); otherwise the click belongs to the remote screen
  cv.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    if (!can() || e.shiftKey) openShotMenu(s, e.clientX, e.clientY);
  });
  cv.addEventListener('wheel', (e) => {
    if (!can()) return;
    e.preventDefault();
    const k = e.deltaMode === 0 ? 1.2 : e.deltaMode === 1 ? 40 : 360;
    sendIn({ k: 'wh', dx: Math.round(e.deltaX * k), dy: Math.round(-e.deltaY * k) });
  }, { passive: false });
  cv.addEventListener('keydown', (e) => {
    if (!can()) return;
    e.preventDefault();
    sendIn({ k: 'kd', code: e.code });
  });
  cv.addEventListener('keyup', (e) => {
    if (!can()) return;
    e.preventDefault();
    sendIn({ k: 'ku', code: e.code });
  });
  cv.addEventListener('blur', () => { if (S.sessions.has(s.id)) sendTo(s, { t: 'ctrl', op: 'release' }); });
}
$('#btn-sound').addEventListener('click', () => {
  const a = activeViewer(); if (!a) return;
  a.audioOn = !a.audioOn;
  if (a.audioOn) ensureAudio();
  sendAudioFlag(a);
  $('#btn-sound').setAttribute('aria-pressed', String(a.audioOn));
  toast(t(a.audioOn ? 'audio_on' : 'audio_off'));
});
$('#btn-lang').addEventListener('click', () => { const a = activeViewer(); if (!a) return; a.sendIn({ k: 'lang' }); a.canvas.focus(); toast(t('lang_sent')); });
// Ctrl+Alt+Del is a dedicated request: the viewer's own OS would swallow the key combination, and the
// host only honours it for a viewer that was granted control AND the secure-desktop permission.
$('#btn-sas').addEventListener('click', () => {
  const a = activeViewer();
  if (!a || !a.perms.control || !a.perms.secure) return;
  send({ t: 'ctrl', to: a.id, op: 'sas' });
  a.canvas.focus();
  toast(t('sas_requested'));   // the host answers with the real result (done / why it failed)
});
$('#viewonly').addEventListener('change', () => {
  const a = activeViewer(); if (!a) return;
  a.viewonly = $('#viewonly').checked;
  sendTo(a, { t: 'ctrl', op: 'release' });
});

/* ------------------------------------------------------------------ chat */
// viewer: one conversation per session. host: one room shared with every viewer
// (the host relays what one viewer writes to the others).
const chatOwner = () => (S.role === 'host' ? S.room : activeViewer());
function chatItem(c) {
  const li = document.createElement('li');
  const msg = document.createElement('span'); msg.className = 'msg'; msg.dir = 'auto';
  msg.textContent = c.who ? `${c.who}: ${c.text}` : c.text;
  const copy = document.createElement('button');
  copy.type = 'button'; copy.className = 'msg-copy'; copy.title = t('copy'); copy.setAttribute('aria-label', t('copy'));
  copy.innerHTML = '<svg aria-hidden="true"><use href="#i-copy"/></svg>';
  copy.onclick = async () => {   // the message text only, without the sender's name
    try { await navigator.clipboard.writeText(c.text); toast(t('copied')); } catch { toast(t('copy_fail'), true); }
  };
  li.append(msg, copy);
  if (c.mine) li.className = 'me';
  return li;
}
function renderChat() {
  const o = chatOwner();
  const log = $('#chat-log');
  log.replaceChildren(...(o?.chat ?? []).map(chatItem));
  log.scrollTop = log.scrollHeight;
  if (o && chatVisible()) o.unread = 0;
  renderUnread();
}
const chatVisible = () => !$('#side').hidden && !$('#pane-chat').hidden && S.view === 'session';
function addChatTo(owner, text, mine, who) {
  if (!text || !owner) return;
  const c = { text, mine, who };
  owner.chat.push(c);
  if (owner.chat.length > 300) owner.chat.shift();   // bounded history
  if (owner === chatOwner()) {
    const log = $('#chat-log');
    log.append(chatItem(c));
    while (log.children.length > 300) log.firstElementChild.remove();
    log.scrollTop = log.scrollHeight;
  }
  if (!mine && !(owner === chatOwner() && chatVisible())) owner.unread++;
  renderUnread();
}
function renderUnread() {
  const u = $('#unread');
  const n = chatOwner()?.unread ?? 0;
  u.hidden = n === 0; u.textContent = n > 9 ? '9+' : String(n);
}
function onChat(m) {
  const s = S.sessions.get(m.from);
  if (!s) return;
  const text = String(m.text ?? '').slice(0, 2000);
  if (s.role === 'viewer') return addChatTo(s, text, false, m.who ? String(m.who).slice(0, 40) : '');
  const who = s.name || fmtId(s.id);
  addChatTo(S.room, text, false, who);
  for (const o of hostSessions()) if (o.id !== s.id) send({ t: 'chat', to: o.id, text, who });
}
$('#chat-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const input = $('#chat-input');
  const text = input.value.trim();
  if (!text || !S.role) return;
  if (S.role === 'viewer') {
    const a = activeViewer(); if (!a) return;
    send({ t: 'chat', to: a.id, text });
    addChatTo(a, text, true);
  } else {
    for (const s of hostSessions()) send({ t: 'chat', to: s.id, text, who: S.deviceName });
    addChatTo(S.room, text, true);
  }
  input.value = '';
});
function showSide(on) {
  $('#side').hidden = !on;
  $('#btn-side').setAttribute('aria-pressed', String(on));
  if (on) { const o = chatOwner(); if (o) o.unread = 0; renderUnread(); }
}
$('#btn-side').addEventListener('click', () => { showSide($('#side').hidden); if (!$('#side').hidden) selectTab('chat'); });
function selectTab(which) {
  for (const n of ['chat', 'files']) {
    $('#tab-' + n).setAttribute('aria-selected', String(n === which));
    $('#pane-' + n).hidden = n !== which;
  }
  if (which === 'chat') { const o = chatOwner(); if (o) o.unread = 0; renderUnread(); }
}
$('#tab-chat').addEventListener('click', () => selectTab('chat'));
$('#tab-files').addEventListener('click', () => selectTab('files'));

/* ------------------------------------------------------------------ file transfer */
// transfers: tid -> { tid, peer, dir:'in'|'out', name, size, done, state, li, file?, savedPath?, queue? }
const transfers = new Map();
const newTid = () => new DataView(rand(4).buffer).getUint32(0) >>> 0;

function transferItem(tr) {
  const li = document.createElement('li');
  li.dataset.peer = String(tr.peer);
  li.innerHTML = '<div class="name"></div><progress max="100" value="0"></progress><div class="row"><span class="st"></span><span class="act"></span></div>';
  const s = S.sessions.get(tr.peer);
  const who = s?.role === 'host' ? ` · ${s.name || fmtId(s.id)}` : '';
  li.querySelector('.name').textContent = `${tr.name} (${fmtSize(tr.size)})${who}`;
  if (tr.preview) {   // an incoming copied-files offer: what is in it, and a warning if it can run programs
    const names = document.createElement('div');
    names.className = 'cf-names';
    names.dir = 'auto';
    names.textContent = tr.preview.names.join(' ، ') + (tr.preview.more > 0 ? ' ' + t('cf_more', { n: tr.preview.more }) : '');
    li.querySelector('.name').after(names);
    if (tr.preview.danger) {
      const warn = document.createElement('div');
      warn.className = 'cf-warn';
      warn.setAttribute('role', 'alert');
      warn.textContent = t('cf_danger');
      names.after(warn);
    }
  }
  const list = $('#transfers');
  list.prepend(li);
  while (list.children.length > 40) list.lastElementChild.remove(); // bounded history
  tr.li = li;
  applyTransferFilter();
}
function applyTransferFilter() { // a viewer tab shows its own transfers; the sharing tab shows those of the connected devices
  const viewer = S.role === 'viewer';
  for (const li of $('#transfers').children) li.hidden = viewer ? li.dataset.peer !== String(S.active) : S.sessions.get(Number(li.dataset.peer))?.role === 'viewer';
}
function setTransferState(tr, stateKey, extra) {
  tr.state = stateKey; tr.extra = extra;
  const li = tr.li;
  li.querySelector('.st').textContent = t(stateKey);
  li.querySelector('progress').value = tr.size ? Math.min(100, (tr.done / tr.size) * 100) : 100;
  const act = li.querySelector('.act');
  act.replaceChildren();
  const mk = (label, fn, cls = '') => { const b = document.createElement('button'); b.type = 'button'; b.className = 'btn ' + cls; b.textContent = label; b.onclick = fn; act.append(b); };
  if (extra?.offer) {
    mk(t('file_accept'), () => acceptFile(tr), 'primary');
    mk(t('file_decline'), () => cancelTransfer(tr, true));
  } else if (['file_sending', 'file_receiving', 'file_waiting'].includes(stateKey)) {
    mk(t('file_cancel'), () => cancelTransfer(tr, true));
  } else if (extra?.path) {
    mk(t('file_show'), () => invoke('reveal_download', { path: extra.path }).catch(() => {}));
  }
  if (tr.image && !extra?.offer) mk(t('image_copy'), () => copyTransferImage(tr));
}
function updateProgress(tr) { tr.li.querySelector('progress').value = tr.size ? (tr.done / tr.size) * 100 : 100; }

function offerFiles(fileList) {
  if (!S.role) return;
  // viewer: to the tab on screen; host: to every viewer that may receive files
  const targets = S.role === 'viewer' ? [activeViewer()].filter(Boolean) : hostSessions();
  const allowed = targets.filter((s) => s.perms.files);
  if (!allowed.length) { toast(t('files_disabled'), true); return; }
  showSide(true); selectTab('files');
  for (const file of fileList) {
    if (file.size > MAX_FILE) { toast(`${file.name}: ${t('file_too_big')}`, true); continue; }
    for (const s of allowed) {
      const tr = { tid: newTid(), peer: s.id, dir: 'out', name: file.name, size: file.size, done: 0, file, cancelled: false };
      if (IMAGE_NAME.test(file.name) && file.size <= IMG_KEEP_BYTES) tr.image = file;   // a reference to the file on disk, not a copy
      transfers.set(tr.tid, tr);
      transferItem(tr);
      setTransferState(tr, 'file_waiting');
      send({ t: 'file', to: s.id, op: 'offer', tid: tr.tid, name: file.name, size: file.size });
    }
  }
}
$('#btn-sendfile').addEventListener('click', () => $('#file-input').click());
$('#file-input').addEventListener('change', (e) => { offerFiles([...e.target.files]); e.target.value = ''; });

// drag & drop onto the session view
let dragDepth = 0;
const inSession = () => S.role && S.view === 'session';
window.addEventListener('dragenter', (e) => { if (inSession() && e.dataTransfer?.types?.includes('Files')) { dragDepth++; $('#drop').hidden = false; e.preventDefault(); } });
window.addEventListener('dragover', (e) => { if (inSession()) e.preventDefault(); });
window.addEventListener('dragleave', () => { if (inSession() && --dragDepth <= 0) { dragDepth = 0; $('#drop').hidden = true; } });
window.addEventListener('drop', (e) => {
  e.preventDefault(); dragDepth = 0; $('#drop').hidden = true;
  if (inSession() && e.dataTransfer?.files?.length) offerFiles([...e.dataTransfer.files]);
});

function onFileMsg(m) {
  const peer = m.from;
  const s = S.sessions.get(peer);
  if (!s) return;
  const tid = Number(m.tid) >>> 0;
  if (m.op === 'offer') {
    if (!s.perms.files) return send({ t: 'file', to: peer, op: 'cancel', tid });
    const size = Number(m.size);
    const name = String(m.name ?? '').slice(0, 255);
    if (!name || !Number.isInteger(size) || size < 0 || size > MAX_FILE || transfers.has(tid)) return send({ t: 'file', to: peer, op: 'cancel', tid });
    if (m.set !== undefined) return onSetOffer(s, tid, size, m);
    const tr = { tid, peer, dir: 'in', name, size, done: 0, queue: Promise.resolve() };
    transfers.set(tid, tr);
    transferItem(tr);
    setTransferState(tr, 'file_waiting', { offer: true });
    toast(`${s.name || fmtId(peer)} ${t('file_offer')}: ${name}`);
    if ($('#side').hidden || $('#pane-files').hidden) { showSide(true); selectTab('files'); }
    return;
  }
  const tr = transfers.get(tid);
  if (!tr || tr.peer !== peer) return;   // one peer must never steer another peer's transfer
  if (m.op === 'accept' && tr.dir === 'out') {
    if (tr.set && Number(m.set) !== 2) {   // an old client would write the whole stream into one file
      cancelTransfer(tr, true);   // also releases the native snapshot
      return toast(t('cf_peer_old'), true);
    }
    return streamFile(tr);
  }
  if (m.op === 'ack' && tr.dir === 'out') { tr.acked = Math.max(tr.acked ?? 0, Number(m.done) || 0); return; }
  if (m.op === 'cancel') return cancelTransfer(tr, false);
  if (m.op === 'done' && tr.dir === 'in') return finishIncoming(tr);
}

// A set of files copied in Explorer arrives as one transfer with a manifest (items: [{p, s, d}]).
// The receiver's Rust code validates every path again; this only checks the shape and the sizes.
function cleanSetItems(items, size) {
  if (!Array.isArray(items) || !items.length || items.length > SET_MAX_ENTRIES) return null;
  let sum = 0;
  const out = [];
  for (const it of items) {
    if (!it || typeof it.p !== 'string' || !it.p || it.p.length > 400 || !Number.isInteger(it.s) || it.s < 0 || it.s > MAX_FILE) return null;
    sum += it.s;
    out.push({ p: it.p, s: it.s, d: it.d === true });
  }
  return sum === size && sum <= MAX_FILE ? out : null;
}
const DANGEROUS_EXT = new Set(['exe', 'scr', 'lnk', 'scf', 'library-ms', 'bat', 'cmd', 'ps1', 'vbs', 'js', 'msi', 'com', 'hta', 'reg', 'url',
  'jse', 'vbe', 'wsf', 'wsh', 'jar', 'pif', 'cpl']);
const BIDI_CTRL = /[‎‏؜‪-‮⁦-⁩]/g;   // direction overrides can disguise an extension
function dangerousName(p) {
  const base = p.split(/[\\/]/).pop().replace(/[. ]+$/, '').toLowerCase();   // Windows ignores trailing dots and spaces
  const dot = base.lastIndexOf('.');
  return dot >= 0 && DANGEROUS_EXT.has(base.slice(dot + 1));
}
// up to 5 top-level names for the accept card, and whether any entry (at any depth) can run programs
function previewSet(items) {
  const top = [];
  let danger = false;
  for (const it of items) {
    if (!it.d && dangerousName(it.p)) danger = true;
    if (!/[\\/]/.test(it.p)) top.push(it.p.replace(BIDI_CTRL, '').slice(0, 60));
  }
  return { names: top.slice(0, 5), more: top.length - 5, danger };
}
// Unanswered incoming set offers each hold a manifest (up to 2000 entries): few per peer, and a global cap
const PENDING_SET_PER_PEER = 3, PENDING_SET_TOTAL = 6, PENDING_SET_ITEMS = 4000;
function trimPendingSets(peer, incoming) {
  const pending = () => [...transfers.values()].filter((x) => x.set && x.dir === 'in' && !x.accepting && !x.accepted && !x.finished);
  for (;;) {
    const all = pending();
    const mine = all.filter((x) => x.peer === peer);
    const items = all.reduce((n, x) => n + (x.items?.length ?? 0), incoming);
    const victim = mine.length >= PENDING_SET_PER_PEER ? mine[0]
      : (all.length >= PENDING_SET_TOTAL || items > PENDING_SET_ITEMS) ? all[0] : null;
    if (!victim) return;
    cancelTransfer(victim, true);   // the oldest unanswered offer is dropped (the sender is told)
  }
}
function onSetOffer(s, tid, size, m) {
  const peer = s.id;
  const refuse = () => send({ t: 'file', to: peer, op: 'cancel', tid });
  const items = m.set === 2 ? cleanSetItems(m.items, size) : null;
  // same gates as the clipboard text/image sync: switched on here and the peer is the one I share the clipboard with
  if (!items || !S.clipSync || !S.clipFiles || clipPeer()?.id !== peer) return refuse();
  trimPendingSets(peer, items.length);
  const name = t('cf_name', { n: items.length });
  const tr = { tid, peer, dir: 'in', name, size, done: 0, queue: Promise.resolve(), set: true, items, preview: previewSet(items) };
  transfers.set(tid, tr);
  transferItem(tr);
  setTransferState(tr, 'file_waiting', { offer: true });
  toast(`${s.name || fmtId(peer)} ${t('file_offer')}: ${name}`);
}

// closes a half-received incoming transfer and removes what it wrote
function discardIncoming(tr) {
  if (tr.dir !== 'in' || !tr.accepted) return;
  const job = tr.set ? invoke('fileset_cancel', { id: tr.tid }) : invoke('file_close', { id: tr.tid, complete: false });
  job.catch(() => {});
}

async function acceptFile(tr) {
  if (tr.accepting || tr.accepted || tr.finished) return;   // a double click must not open the same set twice
  tr.accepting = true;
  for (const b of tr.li?.querySelectorAll('.act .primary') ?? []) b.disabled = true;
  let opened = false;
  try {
    if (tr.set) {
      tr.savedPath = await invoke('fileset_open', { id: tr.tid, items: tr.items });
      opened = true;
      // the clipboard is only overwritten at the end if the native sequence number is still this one
      tr.clipSeq = await invoke('clip_seq');
    } else {
      tr.savedPath = await invoke('file_open_write', { id: tr.tid, name: tr.name, size: tr.size });
      opened = true;
    }
  } catch (e) {
    if (opened) await closeOpened(tr);
    if (!tr.finished) {
      tr.finished = true; transfers.delete(tr.tid); tr.items = null; tr.queue = null;
      setTransferState(tr, 'file_failed');
      send({ t: 'file', to: tr.peer, op: 'cancel', tid: tr.tid });
      toast(String(e) === 'space' ? t('cf_no_space') : t(tr.set ? 'cf_failed' : 'file_failed'), true);
    }
    return;
  }
  tr.items = null;   // the manifest is not needed any more
  if (tr.finished || transfers.get(tr.tid) !== tr) {   // cancelled while the set was being opened: nothing stays behind
    await closeOpened(tr);
    return;
  }
  tr.accepted = true;
  if (!tr.set && IMAGE_NAME.test(tr.name) && tr.size <= IMG_KEEP_BYTES) tr.parts = [];
  setTransferState(tr, 'file_receiving');
  send(tr.set ? { t: 'file', to: tr.peer, op: 'accept', tid: tr.tid, set: 2 } : { t: 'file', to: tr.peer, op: 'accept', tid: tr.tid });
}
// closes and deletes what acceptFile opened (the transfer ended before it could start)
function closeOpened(tr) {
  return (tr.set ? invoke('fileset_cancel', { id: tr.tid }) : invoke('file_close', { id: tr.tid, complete: false })).catch(() => {});
}
function onFileChunk(buf, from) {
  if (buf.byteLength < 9) return;
  const tid = new DataView(buf).getUint32(5) >>> 0;
  const tr = transfers.get(tid);
  if (!tr || tr.peer !== from || tr.dir !== 'in' || !tr.accepted || tr.finished) return;
  const chunk = new Uint8Array(buf, 9);
  tr.parts?.push(chunk.slice());
  tr.queue = tr.queue.then(() => invoke(tr.set ? 'fileset_write' : 'file_write_chunk', chunk, { headers: { 'x-id': String(tid) } }))
    .then(() => {
      tr.done += chunk.byteLength; updateProgress(tr);
      // acknowledge every ~128 KB: the sender keeps at most WINDOW bytes in flight,
      // so neither the relay nor this machine ever buffers a whole file in RAM
      if (!tr.finished && tr.done - (tr.ackedSent ?? 0) >= 128 * 1024) { tr.ackedSent = tr.done; send({ t: 'file', to: tr.peer, op: 'ack', tid, done: tr.done }); }
    })
    .catch(() => { if (!tr.finished) { tr.finished = true; transfers.delete(tid); discardIncoming(tr); setTransferState(tr, 'file_failed'); send({ t: 'file', to: tr.peer, op: 'cancel', tid }); } });
}
// All files of a copied set arrived: put them on the clipboard (CF_HDROP) so Explorer's paste works.
async function finishSet(tr) {
  try {
    if (tr.done !== tr.size) throw new Error('incomplete');
    // never overwrite what the user copied meanwhile (the native side compares the live clipboard sequence
    // number with the one noted at accept time), nor hand the clipboard to a peer I no longer share it with
    const setClip = S.clipSync && S.clipFiles && clipPeer()?.id === tr.peer && Number.isInteger(tr.clipSeq);
    const r = await invoke('fileset_finish', { id: tr.tid, expectSeq: setClip ? tr.clipSeq : null });
    tr.done = tr.size;
    if (r.seq) { clip.seq = r.seq; clip.last = ''; setTransferState(tr, 'cf_clip_ready', { path: r.path }); toast(t('cf_clip_ready')); }
    else {
      setTransferState(tr, 'cf_saved_noclip', { path: r.path });
      toast(t(setClip ? 'cf_saved_clipchanged' : 'cf_saved_noclip'));   // setClip but no seq: the user copied something since
    }
  } catch {
    invoke('fileset_cancel', { id: tr.tid }).catch(() => {});
    setTransferState(tr, 'file_failed');
    toast(t('cf_failed'), true);
  }
}
async function finishIncoming(tr) {
  if (!tr.accepted || tr.finished) return;
  await tr.queue;
  if (tr.finished) return;
  tr.finished = true;
  transfers.delete(tr.tid);
  if (tr.set) { await finishSet(tr); tr.queue = null; return; }
  const path = await invoke('file_close', { id: tr.tid, complete: tr.done === tr.size });
  if (path) { tr.done = tr.size; if (tr.parts) keepReceivedImage(tr); setTransferState(tr, 'file_saved', { path }); toast(`${tr.name}: ${t('file_saved')}`); }
  else { tr.parts = null; setTransferState(tr, 'file_failed'); }
  tr.queue = null;
}

const WINDOW = 1024 * 1024;            // max un-acknowledged bytes in flight (a receiver acknowledges every 128 KB; older ones every 512 KB)
const FILE_SOCKET_MAX = 128 * 1024;    // keep the shared socket short so mouse and keyboard pass quickly
async function streamFile(tr) {
  setTransferState(tr, 'file_sending');
  tr.acked = 0;
  try {
    for (let off = 0; off < tr.size && !tr.cancelled; off += CHUNK) {
      while ((S.ws?.bufferedAmount > FILE_SOCKET_MAX || off - tr.acked > WINDOW) && !tr.cancelled) { await sleep(8); }
      if (recentInput()) await sleep(20);   // the person is moving the mouse: leave room for it
      if (tr.cancelled || !S.sessions.has(tr.peer)) return;
      let data;
      if (tr.set) {   // the native side streams the copied files back-to-back
        const want = Math.min(CHUNK, tr.size - off);
        data = new Uint8Array(await invoke('fileset_read', { id: tr.tid, len: want }));
        if (data.length !== want) throw new Error('short read');
      } else {
        data = new Uint8Array(await tr.file.slice(off, Math.min(off + CHUNK, tr.size)).arrayBuffer());
      }
      const payload = new Uint8Array(4 + data.length);
      new DataView(payload.buffer).setUint32(0, tr.tid);
      payload.set(data, 4);
      if (tr.cancelled || !S.sessions.has(tr.peer)) return;
      sendBin(2, payload, tr.peer);
      tr.done = off + data.length;
      updateProgress(tr);
    }
    if (tr.cancelled) return;
    send({ t: 'file', to: tr.peer, op: 'done', tid: tr.tid });
    tr.done = tr.size; tr.finished = true;
    setTransferState(tr, 'file_done');
  } catch {
    if (tr.set && !tr.cancelled && S.sessions.has(tr.peer)) send({ t: 'file', to: tr.peer, op: 'cancel', tid: tr.tid });
    if (!tr.cancelled) setTransferState(tr, 'file_failed');
  } finally {
    if (tr.set) invoke('fileset_release', { id: tr.tid }).catch(() => {});
  }
  transfers.delete(tr.tid);
  tr.file = null; // release the File reference
}

function cancelTransfer(tr, notify) {
  if (tr.finished && tr.state !== 'file_waiting') return;
  tr.cancelled = true; tr.finished = true;
  if (notify && S.sessions.has(tr.peer)) send({ t: 'file', to: tr.peer, op: 'cancel', tid: tr.tid });
  discardIncoming(tr);
  if (tr.dir === 'out' && tr.set) invoke('fileset_release', { id: tr.tid }).catch(() => {});
  setTransferState(tr, 'file_canceled');
  transfers.delete(tr.tid);
  tr.file = null; tr.queue = null; tr.items = null; tr.parts = null;
}
// A dropped link may have lost chunks: unfinished transfers are failed (and partial files removed).
// With a peer id only that peer's transfers are failed (its session ended or its link dropped).
function failLiveTransfers(peer) {
  for (const tr of [...transfers.values()]) {
    if (peer !== undefined && tr.peer !== peer) continue;
    transfers.delete(tr.tid);
    if (tr.finished) continue;
    tr.cancelled = true; tr.finished = true;
    discardIncoming(tr);
    if (tr.dir === 'out' && tr.set) invoke('fileset_release', { id: tr.tid }).catch(() => {});
    if (tr.li?.isConnected) setTransferState(tr, 'file_failed');
    tr.file = null; tr.queue = null; tr.items = null;
  }
}

/* ------------------------------------------------------------------ recent list */
function rememberRecent(id, name) {
  const list = store.get('recent', []).filter((r) => r.id !== id);
  list.unshift({ id, name, ts: Date.now() });
  store.set('recent', list.slice(0, 8));
  renderRecent();
}
function renderRecent() {
  const ul = $('#recent');
  if (!ul) return;   // the device book above replaced this list
  const list = store.get('recent', []);
  if (!list.length) { const li = document.createElement('li'); li.className = 'empty'; li.textContent = t('no_recent'); ul.replaceChildren(li); return; }
  ul.replaceChildren(...list.map((r) => {
    const li = document.createElement('li'); li.className = 'contact-row';
    const b = document.createElement('button');
    b.type = 'button';
    b.append(...deviceRow(r.id, r.name));
    b.onclick = () => { $('#remote-id').value = fmtId(r.id); $('#remote-id').focus(); };
    li.append(b, editButton(r.id));
    return li;
  }));
}

/* ------------------------------------------------------------------ saved contacts (quick connect) */
/* The DEVICE BOOK (book-gate.js): every device this PC connected to stays here, with the person's own name / note / pin and, only if they chose it,
 * the password, PROTECTED with Windows DPAPI (this user, this PC: never plain text, never in a log, never sent anywhere). It is kept in two places:
 * the page's storage and a file Rust writes whole and flushes at every change (devices.json), because the page's storage is not safe against a
 * killed app (the restart / update / watcher) or a wiped profile. At start `restoreBook` decides which copy is newer. */
const contacts = () => ZLBook.normalize(store.get('contacts', []));
let bookAt = store.get('contacts_at', 0);
let bookFileFailed = false;
let bookSave = Promise.resolve();
function persistBook(list) {
  const at = Math.max(Date.now(), bookAt + 1); bookAt = at;
  store.set('contacts', list); store.set('contacts_at', at);
  const text = ZLBook.serialize(list, at);
  bookSave = bookSave.then(() => invoke('devices_save', { text })).then(() => { bookFileFailed = false; }).catch(() => { if (!bookFileFailed) { bookFileFailed = true; audit('device book file not saved'); } });
  return bookSave;
}
// older versions kept saved passwords as plain text: encrypt them once (and drop them if that is impossible)
async function migrateContacts() {
  const raw = store.get('contacts', []);
  if (!Array.isArray(raw) || !raw.some((c) => c && typeof c.pw === 'string')) return;
  const out = [];
  for (const c of raw) {
    if (!c || typeof c !== 'object') continue;
    const { pw, ...rest } = c;
    if (typeof pw === 'string' && pw) { try { const pwe = await invoke('secret_protect', { text: pw }); if (pwe) rest.pwe = pwe; } catch { /* dropped */ } }
    out.push(rest);
  }
  store.set('contacts', out);   // the file (below) is written by restoreBook from this
}
// at start: the page's copy and the file's copy are compared, the newer one is believed, and the other one is brought up to date
async function restoreBook() {
  let file = null;
  try { file = ZLBook.parseFile(await invoke('devices_load')); } catch { /* no file yet */ }
  const local = store.get('contacts', null);
  const r = ZLBook.reconcile({ file, local: Array.isArray(local) ? local : null, localAt: store.get('contacts_at', 0) });
  const at = r.at || Date.now();
  bookAt = at;
  if (r.toLocal || (r.toFile && !store.get('contacts_at', 0))) { store.set('contacts', r.list); store.set('contacts_at', at); }
  if (r.toFile) bookSave = bookSave.then(() => invoke('devices_save', { text: ZLBook.serialize(r.list, at) })).catch(() => { bookFileFailed = true; audit('device book file not saved'); });
  renderContacts(); renderRecent();
}
const contactOf = (id) => contacts().find((c) => c.id === id);
// what to call a device: the name the user gave it, otherwise the name the device reports
const deviceName = (id, reported) => contactOf(id)?.label || reported || '';
function storeContacts(list) {
  persistBook(ZLBook.normalize(list));
  renderContacts(); renderRecent(); renderSessions(); renderActive();
}
function removeContact(id) { storeContacts(ZLBook.remove(contacts(), id)); }

/* ---- edit a device: the user's name for it, its number, a note, the saved password ---- */
let editingContact = null;
function openContactEditor(id) {
  const c = contactOf(id);
  const reported = c?.name || store.get('recent', []).find((r) => r.id === id)?.name || '';
  editingContact = id;
  $('#ct-label').value = c?.label ?? '';
  $('#ct-label').placeholder = reported;
  $('#ct-id').value = fmtId(id);
  $('#ct-note').value = c?.note ?? '';
  $('#ct-pw').value = '';
  $('#ct-pw').placeholder = t(c?.pwe ? 'ct_pw_keep' : 'ct_pw_none');
  $('#ct-pw-del').checked = false;
  $('#ct-pw-del-wrap').hidden = !c?.pwe;
  $('#ct-pw-forget').hidden = !c?.pwe;
  $('#ct-tt-del').checked = false;
  $('#ct-tt-del-wrap').hidden = !c?.tte;
  $('#dlg-contact').showModal();
}
async function submitContactEditor() {
  const from = editingContact;
  const id = Number($('#ct-id').value.replace(/\D/g, ''));
  if (!/^\d{9}$/.test(String(id))) return toast(t('err_invalid_id'), true);
  if (id !== from && contactOf(id)) return toast(t('ct_dup'), true);
  const old = contactOf(from);
  const same = id === from;
  const reported = same ? old?.name || store.get('recent', []).find((r) => r.id === id)?.name : '';
  // a saved password belongs to the old number: never carry it to a different device
  const pwDel = $('#ct-pw-del').checked;
  let pwe = same && !pwDel ? old?.pwe ?? null : null;
  const pw = normPw($('#ct-pw').value);
  if (pw) {
    pwe = await invoke('secret_protect', { text: pw }).catch(() => null);
    if (!pwe) return toast(t('ct_pw_fail'), true);
  }
  // a trust key belongs to the device it came from, and goes when the person ticks «forget the trust»
  const tte = same && !$('#ct-tt-del').checked ? old?.tte ?? null : null;
  // the rest of what the book knows (last connection, pin) stays with the device when only its name / note changed
  const keep = same ? { at: old?.at ?? 0, ...(old?.pin ? { pin: true } : {}) } : { at: 0 };
  const entry = { id, name: reported, label: $('#ct-label').value.trim().slice(0, 60), note: $('#ct-note').value.trim().slice(0, 200), ...(pwe ? { pwe } : {}), ...(tte ? { tte } : {}), ...(!pwe && (pwDel || old?.npw) ? { npw: true } : {}), ...keep };
  storeContacts(ZLBook.put(contacts().filter((c) => c.id !== from || id === from), entry));
  $('#ct-pw').value = '';
  $('#dlg-contact').close();
  toast(t('ct_saved'));
}
$('#contact-form').addEventListener('submit', (e) => {
  if (e.submitter?.value !== 'save') return;   // cancel: the dialog closes by itself
  e.preventDefault();
  submitContactEditor();
});
$('#ct-id').addEventListener('input', (e) => { e.target.value = fmtId(e.target.value.replace(/\D/g, '').slice(0, 9)); });
function editButton(id) {
  const b = document.createElement('button');
  b.type = 'button'; b.className = 'contact-edit'; b.textContent = '✎';
  b.title = t('ct_edit'); b.setAttribute('aria-label', `${t('ct_edit')} ${fmtId(id)}`);
  b.onclick = () => openContactEditor(id);
  return b;
}
// number on one side; the name (the user's own, otherwise the device's) with details under it on the other
function deviceRow(id, reported, { star = false, note = '', when = '' } = {}) {
  const a = document.createElement('span'); a.dir = 'ltr'; a.textContent = fmtId(id);
  const col = document.createElement('span'); col.className = 'who-col';
  const label = contactOf(id)?.label;
  const main = document.createElement('span'); main.className = label ? 'who-name' : 'muted'; main.dir = 'auto';
  main.textContent = (star ? '⚡ ' : '') + (label || reported || '');
  col.append(main);
  const extra = [label ? reported : '', note].filter(Boolean).join(' · ');
  if (extra) { const s = document.createElement('small'); s.className = 'muted'; s.dir = 'auto'; s.textContent = extra; col.append(s); }
  if (when) { const s = document.createElement('small'); s.className = 'muted when'; s.dir = 'auto'; s.textContent = when; col.append(s); }
  return [a, col];
}
// «last connected: 5 minutes ago» (the time we last connected; an older entry without a time says so)
function whenText(at) {
  const a = ZLBook.ago(at, Date.now());
  return t('ago_' + a.key, { n: a.n });
}
function pinButton(c) {
  const b = document.createElement('button');
  b.type = 'button'; b.className = 'contact-pin'; b.textContent = '📌';
  b.setAttribute('aria-pressed', c.pin ? 'true' : 'false');
  b.title = t(c.pin ? 'contact_unpin' : 'contact_pin'); b.setAttribute('aria-label', `${b.title} ${fmtId(c.id)}`);
  b.onclick = () => storeContacts(ZLBook.setPin(contacts(), c.id, !c.pin));
  return b;
}
// one click: a device with a kept password connects at once, with nothing typed; otherwise the box gets its number and the dialog asks
function quickConnect(c) {
  $('#remote-id').value = fmtId(c.id);
  if (!c.pwe) return startConnect(String(c.id));
  invoke('secret_unprotect', { data: c.pwe }).then((pw) => {
    if (pw) return startConnect(String(c.id), { pw });
    throw new Error('unreadable');
  }).catch(() => {
    // the kept password cannot be opened (another Windows user, a copied profile): it is forgotten, the device stays, and the person is asked
    storeContacts(ZLBook.forgetPassword(contacts(), c.id));
    toast(t('pw_unreadable'), true);
    startConnect(String(c.id));
  });
}
function renderContacts() {
  const ul = $('#contacts');
  const list = contacts();
  $('#contacts-clear').hidden = !list.length;
  if (!list.length) { const li = document.createElement('li'); li.className = 'empty'; li.textContent = t('no_contacts'); ul.replaceChildren(li); return; }
  ul.replaceChildren(...list.map((c) => {
    const li = document.createElement('li'); li.className = 'contact-row';
    const b = document.createElement('button');
    b.type = 'button'; b.title = t('contact_quick');
    b.append(...deviceRow(c.id, c.name, { star: !!c.pwe || !!c.tte, note: c.note, when: whenText(c.at) }));
    b.onclick = () => quickConnect(c);
    const d = document.createElement('button');
    d.type = 'button'; d.className = 'contact-del'; d.textContent = '✕';
    d.title = t('contact_remove'); d.setAttribute('aria-label', t('contact_remove'));
    d.onclick = () => removeContact(c.id);
    li.append(b, pinButton(c), editButton(c.id), d);
    return li;
  }));
}
setInterval(() => { if (S.view === 'home' || !S.view) renderContacts(); }, 60_000);   // «5 minutes ago» moves on

// «forget the saved password» inside the editor: now, without pressing Save (the device, its names and its trust key stay)
$('#ct-pw-forget').addEventListener('click', () => {
  const id = editingContact;
  if (id === null || !contactOf(id)) return;
  storeContacts(ZLBook.forgetPassword(contacts(), id));
  $('#ct-pw-forget').hidden = true; $('#ct-pw-del-wrap').hidden = true; $('#ct-pw').placeholder = t('ct_pw_none');
  toast(t('ct_pw_forgot'));
});
// «clear all»: every device, its names, the kept passwords and trust keys of this PC, after a confirmation
$('#contacts-clear').addEventListener('click', () => $('#dlg-clear').showModal());
$('#dlg-clear').addEventListener('close', () => {
  const dlg = $('#dlg-clear');
  const rv = dlg.returnValue; dlg.returnValue = '';
  if (rv !== 'clear') return;
  S.recall.clear();
  store.set('recent', []);
  storeContacts([]);
  toast(t('clear_done'));
});

/* ------------------------------------------------------------------ wiring */
let pastedCred = null;   // a name + password pasted from somebody's «copy» button: { shown, password }
$('#connect-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const v = $('#remote-id').value;
  const pw = pastedCred && pastedCred.shown === v ? pastedCred.password : null;
  pastedCred = null;
  startConnect(v, pw ? { pw } : {});
});
$('#remote-id').addEventListener('input', (e) => {
  // a number is shown in groups of three; a user name is left exactly as typed
  const v = e.target.value;
  if (/^[\d\s]*$/.test(v)) e.target.value = fmtId(v.replace(/\D/g, '').slice(0, 9));
  if (pastedCred && pastedCred.shown !== e.target.value) pastedCred = null;
});
$('#remote-id').addEventListener('paste', (e) => {
  const c = ZLAccount.parseCredentials(e.clipboardData?.getData('text') || '');
  if (!c) return;   // an ordinary number or name: the browser pastes it
  e.preventDefault();
  const shown = /^\d{9}$/.test(c.target) ? fmtId(c.target) : c.target;
  $('#remote-id').value = shown;
  pastedCred = { shown, password: c.password };
  toast(t('cred_pasted'));
});
// the user name: edit it in place; «copy both» puts the name and the password on the clipboard together
$('#btn-edit-user').addEventListener('click', () => {
  $('#user-form').hidden = false; $('#user-input').value = S.alias; $('#user-input').focus(); $('#user-input').select();
});
$('#user-cancel').addEventListener('click', () => { $('#user-form').hidden = true; });
$('#user-form').addEventListener('submit', (e) => { e.preventDefault(); changeAlias($('#user-input').value); $('#user-form').hidden = true; });
$('#btn-copy-cred').addEventListener('click', async () => {
  try { await navigator.clipboard.writeText(ZLAccount.copyText(S.alias, S.pw)); toast(t('cred_copied')); } catch { toast(t('copy_fail'), true); }
});
$('#btn-newpw').addEventListener('click', () => { newPassword(); toast(t('new_password')); });
for (const b of document.querySelectorAll('[data-copy]')) {
  b.addEventListener('click', async () => {
    const v = $('#' + b.dataset.copy).textContent.replace(/\s/g, '');
    try { await navigator.clipboard.writeText(v); toast(t('copied')); } catch { /* ignore */ }
  });
}
// viewer: closes the tab on screen; host: ends the sharing for everybody
$('#btn-end').addEventListener('click', () => {
  if (S.role === 'host') endHosting(t('ended'));
  else { const a = activeViewer(); if (a) endSession(a.id, t('ended')); }
});
let full = false;
$('#btn-full').addEventListener('click', async () => { full = !full; try { await appWindow.setFullscreen(full); } catch { full = !full; } $('#btn-full').setAttribute('aria-pressed', String(full)); });

// «اتصال مباشر» and «ضغط H.264»: both opt-in. Toggling re-evaluates the live sessions right away.
function applyExperimental(direct, h264) {
  const dChanged = direct !== S.direct, hChanged = h264 !== S.h264;
  S.direct = direct; store.set('direct', direct);
  S.h264 = h264; store.set('h264', h264);
  if (dChanged) {
    if (!direct) for (const s of S.sessions.values()) closeDirect(s, true);
    broadcastCaps();
    if (direct) for (const s of S.sessions.values()) maybeStartDirect(s);
  }
  if (hChanged && isHosting()) { if (h264) probeH264().then(() => { applyHostCfg(); recSync(); }); else { applyHostCfg(); recSync(); } }
}

/* ---- settings: the folder received files go to. Rust opens the system folder picker and stores the choice;
 * the page never sends a path, it only asks for the picker / for the default and shows what Rust reports. ---- */
function showRecvDir(r) {
  $('#recv-dir-path').textContent = r ? r.path : '';
  $('#recv-dir-reset').hidden = !(r && (r.custom || r.fallback));
  $('#recv-dir-fallback').hidden = !(r && r.fallback);
}
async function refreshRecvDir() {
  try { showRecvDir(await invoke('recv_dir_get')); } catch { showRecvDir(null); }
}
let recvDirBusy = false;
$('#recv-dir-pick').addEventListener('click', async () => {
  if (recvDirBusy) return;
  recvDirBusy = true; $('#recv-dir-pick').disabled = true;
  try {
    const r = await invoke('recv_dir_pick');   // null = the person closed the picker
    if (r) { showRecvDir(r); toast(t('recv_dir_changed', { path: r.path })); }
  } catch (e) {
    const code = String(e);
    toast(t(code === 'long' ? 'recv_dir_long' : code === 'busy' ? 'recv_dir_busy' : code === 'unusable' ? 'recv_dir_bad' : 'recv_dir_err'), true);
  } finally { recvDirBusy = false; $('#recv-dir-pick').disabled = false; }
});
$('#recv-dir-reset').addEventListener('click', async () => {
  try { showRecvDir(await invoke('recv_dir_reset')); toast(t('recv_dir_back')); } catch { toast(t('recv_dir_err'), true); }
});

let lowMemInitial = false;
let autostartInitial = false;
$('#btn-settings').addEventListener('click', async () => {
  try { lowMemInitial = await invoke('get_low_memory'); } catch { lowMemInitial = false; }
  refreshRecvDir();
  $('#set-lowmem').checked = lowMemInitial;
  try { autostartInitial = !!(await invoke('autostart_get')).enabled; $('#set-autostart').disabled = false; }
  catch { autostartInitial = false; $('#set-autostart').disabled = true; }   // not Windows / no registry: the switch is off and locked
  $('#set-autostart').checked = autostartInitial;
  $('#set-server').value = S.server;
  try { $('#app-version').textContent = 'Zaki Link v' + await window.__TAURI__.app.getVersion(); } catch { /* ignore */ }
  $('#set-rotate').checked = S.rotate; $('#set-unattended').checked = S.unattended; $('#set-clip').checked = S.clipSync;
  $('#set-clipfiles').checked = S.clipFiles;
  $('#set-remotelock').checked = S.remoteLock === true;
  $('#set-blankout').checked = S.blankAllowed;
  $('#set-rec').checked = S.recEnabled;
  $('#set-mv').checked = S.mvEnabled; $('#set-mvmax').value = String(S.mvMax); $('#set-mvptr').checked = S.mvPointers; $('#set-mvmode').value = S.mvMode; $('#set-mvlbl').checked = S.mvLabels; $('#set-mvtouch').checked = S.mvTouch; $('#set-hostfirst').checked = S.hostFirst; $('#set-hostfirstms').value = String(S.hostFirstMs);
  $('#set-ptrsize').value = String(Math.round(S.ptrSize * 100)); $('#set-ptrsize-out').textContent = `${Math.round(S.ptrSize * 100)}%`;
  { const c = recCfg(); $('#set-rec-fps').value = String(c.fps); $('#set-rec-seg').value = String(c.seg); $('#set-rec-cap').value = String(c.cap); }
  $('#set-remoterestart').checked = S.remoteRestart; $('#set-remoteapprestart').checked = S.remoteAppRestart;
  $('#set-autosecure').checked = S.autoSecure; $('#set-watchdog').checked = S.watchdog;
  $('#set-trust').checked = S.trustOn; renderTrustList();
  $('#set-returnmin').value = String(ZLReturn.clampWindowMin(S.returnMin) <= 5 ? 5 : ZLReturn.clampWindowMin(S.returnMin) <= 15 ? 15 : ZLReturn.clampWindowMin(S.returnMin) <= 60 ? 60 : 120);
  $('#set-autoupdate').checked = upd.auto;
  $('#set-autoquality').checked = S.autoQuality;
  $('#set-direct').checked = S.direct; $('#set-h264').checked = S.h264;
  $('#set-direct').disabled = !rtcSupported();
  // H.264 needs an encoder on this PC (Windows N without the Media Feature Pack has none) and, to watch it, WebCodecs H.264
  const h264Ok = await probeH264();
  $('#set-h264').disabled = !h264Ok;
  if (!h264Ok) $('#set-h264').checked = false;
  const note = $('#h264-note');
  note.hidden = h264Ok && S.vdecOk;
  note.textContent = !h264Ok ? t('h264_unsupported') : t('h264_no_decode');
  refreshSecureSettings();   // not awaited: the dialog opens at once, the status fills in
  $('#dlg-settings').showModal();
});
$('#set-ptrsize').addEventListener('input', () => { $('#set-ptrsize-out').textContent = `${$('#set-ptrsize').value}%`; });
$('#set-rec-open').addEventListener('click', () => { invoke('rec_open_folder').catch(() => toast(t('rec_open_err'), true)); });
$('#dlg-settings').addEventListener('close', () => {
  const dlg = $('#dlg-settings');
  const rv = dlg.returnValue; dlg.returnValue = '';
  if (rv !== 'save') return;
  const server = $('#set-server').value.trim() || DEFAULT_SERVER;
  const changed = server !== S.server;
  S.server = server; store.set('server', server);
  S.rotate = $('#set-rotate').checked; store.set('rotate', S.rotate);
  S.unattended = $('#set-unattended').checked; store.set('unattended', S.unattended);
  S.clipSync = $('#set-clip').checked; store.set('clipsync', S.clipSync);
  S.clipFiles = $('#set-clipfiles').checked; store.set('clipfiles', S.clipFiles);
  S.remoteLock = $('#set-remotelock').checked; store.set('remotelock', S.remoteLock);
  S.blankAllowed = $('#set-blankout').checked; store.set('blankout', S.blankAllowed);
  if (!S.blankAllowed) blankReleaseAll('switched off in Settings', 'owner');
  {
    const was = S.recEnabled;
    S.recEnabled = $('#set-rec').checked; store.set('rec', S.recEnabled);
    S.recFps = ZLRec.limits.fps($('#set-rec-fps').value); store.set('recfps', S.recFps);
    S.recSegMin = ZLRec.limits.segmentMin($('#set-rec-seg').value); store.set('recseg', S.recSegMin);
    S.recCapMb = ZLRec.limits.capMb($('#set-rec-cap').value); store.set('reccap', S.recCapMb);
    if (was !== S.recEnabled) audit('recording setting ' + (S.recEnabled ? 'on' : 'off'));
    S.recFailed = false;   // saving the settings is a fresh start after a disk error
    recSync();
  }
  {
    const was = S.mvEnabled;
    S.mvEnabled = $('#set-mv').checked; store.set('mv', S.mvEnabled);
    S.mvMax = ZLMv.limits.max($('#set-mvmax').value); store.set('mvmax', S.mvMax);
    S.mvPointers = $('#set-mvptr').checked; store.set('mvptr', S.mvPointers);
    S.mvMode = ZLMv.normMode($('#set-mvmode').value); store.set('mvmode', S.mvMode);
    S.mvLabels = $('#set-mvlbl').checked; store.set('mvlbl', S.mvLabels);
    S.hostFirst = $('#set-hostfirst').checked; store.set('hostfirst', S.hostFirst);
    S.hostFirstMs = ZLMv.holdMs($('#set-hostfirstms').value); store.set('hostfirstms', S.hostFirstMs);
    hostFirstSync();
    const wasTouch = S.mvTouch && was;
    S.mvTouch = $('#set-mvtouch').checked; store.set('mvtouch', S.mvTouch);
    if (wasTouch && !(S.mvTouch && $('#set-mv').checked)) { for (const x of S.sessions.values()) x.touching = false; invoke('release_all_input').catch(() => {}); }   // fingers off when the mode goes off (and only then)
    if (was !== S.mvEnabled) audit('several viewers ' + (S.mvEnabled ? 'on' : 'off'));
    mvApply(was);
    if (was !== S.mvEnabled) broadcastCaps();
  }
  S.ptrSize = clampPtr(Number($('#set-ptrsize').value) / 100); store.set('ptrsize', S.ptrSize); applyPtrSize();
  S.remoteRestart = $('#set-remoterestart').checked; store.set('remoterestart', S.remoteRestart);
  S.remoteAppRestart = $('#set-remoteapprestart').checked; store.set('remoteapprestart', S.remoteAppRestart);
  S.autoSecure = $('#set-autosecure').checked; store.set('autosecure', S.autoSecure);
  const wdWas = S.watchdog;
  S.watchdog = $('#set-watchdog').checked; store.set('watchdog', S.watchdog);
  S.returnMin = ZLReturn.clampWindowMin(Number($('#set-returnmin').value)); store.set('returnmin', S.returnMin);
  { const was = S.trustOn; S.trustOn = $('#set-trust').checked; store.set('trust', S.trustOn); if (was !== S.trustOn) audit('trust ' + (S.trustOn ? 'on' : 'off')); if (!S.trustOn) revokeAllTrust('switched off'); }
  if (wdWas !== S.watchdog) { audit('watchdog ' + (S.watchdog ? 'on' : 'off')); watchdogSync(); }
  if (!returnEnabled()) { S.returns.clear(); persistReturns().catch(() => {}); }
  upd.auto = $('#set-autoupdate').checked; store.set('autoupdate2', upd.auto);
  const aqNow = $('#set-autoquality').checked;
  if (aqNow !== S.autoQuality) { S.autoQuality = aqNow; store.set('autoquality', aqNow); broadcastCaps(); }
  if (!upd.auto) { clearTimeout(upd.timer); upd.timer = null; }
  applyExperimental($('#set-direct').checked, $('#set-h264').checked);
  if (changed) {
    if (S.sessions.size) endAll(t('ended'));
    S.reconnectDelay = 1000; connectWs();
  }
  const autostart = $('#set-autostart').checked;
  if (!$('#set-autostart').disabled && autostart !== autostartInitial) {
    invoke('autostart_set', { on: autostart }).catch(() => toast(t('autostart_err'), true));
  }
  const lowMem = $('#set-lowmem').checked;
  if (lowMem !== lowMemInitial) {
    invoke('set_low_memory', { on: lowMem }).then(() => {
      if (S.sessions.size) return toast(t('restart_later'));      // never restart in the middle of a session
      toast(t('restarting'));
      setTimeout(() => invoke('restart_app'), 900);
    }).catch(() => {});
  }
});

/* ---- settings: lock screen / UAC helper (install / uninstall / status). Every change goes through a UAC
 * prompt started by the helper itself; this app never writes system state. ---- */
let secBusy = false;
function secStatusText(r) {
  if (!r || !r.installed) return t('sec_st_none');
  const parts = [];
  if (r.update_needed) parts.push(t('sec_st_old'));
  else if (!r.running) parts.push(t('sec_st_stopped'));
  else if (!r.trusted) parts.push(t('sec_st_untrusted'));
  else parts.push(r.armed ? t('sec_st_armed', { m: Math.max(1, Math.ceil((r.remaining_s || 0) / 60)) }) : t('sec_st_ready'));
  parts.push(t(r.unattended ? 'sec_mode_unattended' : 'sec_mode_attended'));
  parts.push(t(r.sas_ready ? 'sec_sas_yes' : 'sec_sas_no'));
  return parts.join(' ');
}
async function refreshSecureSettings() {
  const el = $('#sec-status');
  el.textContent = t('sec_checking');
  let r = null;
  try { r = await invoke('secure_status'); } catch { r = null; }
  el.textContent = secStatusText(r);
  $('#sec-install').textContent = t(r && r.installed ? 'sec_reinstall' : 'sec_install');
  // no install button when this build does not ship the helper; no uninstall button when nothing is installed
  $('#sec-install').hidden = !r || !r.bundled;
  $('#sec-uninstall').hidden = !r || !r.installed;
  $('#sec-install').disabled = secBusy;
  $('#sec-uninstall').disabled = secBusy;
  $('#sec-mode').checked = !!(r && r.installed && r.unattended);   // service mode = the service is there in its unattended mode
  $('#sec-mode').disabled = secBusy || !r || (!r.bundled && !r.installed);
  $('#sec-mode-row').hidden = !r || (!r.bundled && !r.installed);
  $('#sec-nobundle').hidden = !r || r.bundled;
  // «allow before sign-in»: only where it can work (service mode + a helper with the bridge + the net process installed beside it)
  const pl = !!(r && r.bridge_ready);
  if (!(pl && r.prelogin)) preloginPw = '';
  for (const id of ['sec-prelogin-row', 'sec-prelogin-hint']) $('#' + id).hidden = !pl;
  $('#sec-prelogin').checked = pl && !!r.prelogin;
  $('#sec-prelogin').disabled = secBusy;
  $('#sec-prelogin-status').hidden = !(pl && r.prelogin);
  $('#sec-prelogin-status').textContent = pl && r.prelogin ? t('prelogin_net_' + (['off', 'connecting', 'online', 'refused', 'offline', 'yielded'].includes(r.net) ? r.net : 'off')) : '';
  $('#sec-prelogin-pw').hidden = !(pl && r.prelogin && preloginPw);
  $('#sec-prelogin-pw').textContent = preloginPw ? t('prelogin_pw_note', { pw: groupPw(preloginPw) }) : '';
}
// «allow before sign-in» (OFF by default): its own password (not the app's, which changes), shown ONCE and kept only in this page's memory
const PRELOGIN_ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';   // 32 letters and digits without look-alikes: a random byte & 31 has no bias
let preloginPw = '';
const newPreloginPassword = () => Array.from(crypto.getRandomValues(new Uint8Array(12)), (x) => PRELOGIN_ALPHABET[x & 31]).join('');
const groupPw = (p) => p.replace(/(.{4})(?=.)/g, '$1 ');
$('#sec-prelogin').addEventListener('change', async () => {
  if (secBusy) return refreshSecureSettings();
  const on = $('#sec-prelogin').checked;
  let pw = '';
  if (on) {
    pw = newPreloginPassword();
    let ok = false;
    try { ok = window.confirm(t('prelogin_confirm', { pw: groupPw(pw), risk: t('prelogin_risk_marker') })); } catch { ok = false; }
    if (!ok) return refreshSecureSettings();
  }
  secBusy = true; $('#sec-prelogin').disabled = true; $('#sec-mode').disabled = true; $('#sec-install').disabled = true; $('#sec-uninstall').disabled = true;
  toast(t('sec_uac_wait'));
  let r = 'failed';
  try {
    r = on ? await invoke('secure_prelogin_set', { relay: S.server, id: S.id, key: S.key, password: pw, name: S.deviceName || '' }) : await invoke('secure_prelogin_clear');
  } catch { r = 'failed'; }
  secBusy = false;
  if (r === 'done') preloginPw = on ? pw : '';
  pw = '';
  const key = r === 'done' ? (on ? 'prelogin_done_on' : 'prelogin_done_off') : { declined: 'sec_declined', missing: 'sec_no_bundle', untrusted: 'sec_st_untrusted' }[r] ?? 'sec_failed';
  toast(t(key), r !== 'done');
  refreshSecureSettings();
});
async function secRun(kind) {
  if (secBusy) return;
  const mode = kind === 'mode-on';   // the «service mode» switch: install with the two options a service mode needs, one question, one UAC
  if (kind === 'mode-off') kind = 'uninstall';
  if (mode) kind = 'install';
  const unattended = mode ? true : $('#sec-unattended').checked;
  const sasPolicy = mode ? true : $('#sec-sas').checked;
  let info = null;
  if (kind === 'install') {
    // the bundled helper sits in a user-writable folder: show WHAT will be run as administrator (path +
    // SHA-256) and let the person confirm it; the elevated process then verifies the same digest
    try { info = await invoke('secure_helper_info'); } catch { info = null; }
    if (!info) return toast(t('sec_no_bundle'), true);
    let ok = false;
    try { ok = window.confirm(mode ? t('sec_mode_confirm', { path: info.path, sha: info.sha256, risk: t('sec_mode_tradeoff_marker') }) : t('sec_install_confirm', { path: info.path, sha: info.sha256 })); } catch { ok = false; }
    if (!ok) return;
    if (unattended && !mode) {
      ok = false;
      try { ok = window.confirm(t('sec_unattended_confirm')); } catch { ok = false; }
      if (!ok) return;
    }
  }
  secBusy = true; $('#sec-install').disabled = true; $('#sec-uninstall').disabled = true; $('#sec-mode').disabled = true;
  toast(t('sec_uac_wait'));
  let r = 'failed';
  try {
    r = kind === 'install'
      ? await invoke('secure_install', { unattended, sasPolicy, expectSha256: info.sha256 })
      : await invoke('secure_uninstall');
  } catch { r = 'failed'; }
  secBusy = false;
  const key = r === 'done' ? (kind === 'install' ? 'sec_done_install' : 'sec_done_uninstall')
    : { declined: 'sec_declined', missing: 'sec_no_bundle', untrusted: 'sec_st_untrusted', changed: 'sec_changed' }[r] ?? 'sec_failed';
  toast(t(key), r !== 'done');
  refreshSecureSettings();
}
$('#sec-install').addEventListener('click', () => secRun('install'));
// «service mode» (OFF by default): ON = install with unattended + the Ctrl+Alt+Del policy, OFF = remove. The switch always ends up showing
// what is really installed (a declined UAC window or a cancelled question puts it back).
$('#sec-mode').addEventListener('change', async () => {
  const on = $('#sec-mode').checked;
  await secRun(on ? 'mode-on' : 'mode-off');
  refreshSecureSettings();
});
$('#sec-uninstall').addEventListener('click', () => secRun('uninstall'));
$('#sec-refresh').addEventListener('click', () => refreshSecureSettings());

// ---- clipboard sync (plain text, only with peers that hold the control permission) ----
const CLIP_MAX = 200000;
const clip = { seq: 0, live: false, busy: false, last: '' };   // last = the text most recently sent or received (breaks echo loops)
// Windows has one clipboard: on a host only the viewer that is driving (or the sole viewer)
// shares it, so a viewer that merely watches can neither read what the host copies nor overwrite it.
const CLIP_DRIVER_MS = 10_000;
function hostClipPeer() {
  const live = (id) => { const x = S.sessions.get(id); return x && x.role === 'host' && x.perms.control && !x.peerDown ? x : null; };
  const shared = hostSessions();
  return (S.controller !== null && live(S.controller)) || (S.lastDriver != null && live(S.lastDriver))
    || (shared.length === 1 ? live(shared[0].id) : null) || null;
}
// When this PC is shared AND controlling another one, there is still a single clipboard and a single peer for it:
// whoever drove this PC in the last seconds, otherwise the device on screen.
function clipPeer() {
  const a = activeViewer();
  const viewing = a && S.view === 'session' && a.perms.control && !a.peerDown ? a : null;
  if (!isHosting()) return viewing;
  const driver = hostClipPeer();
  if (!viewerSessions().length) return driver;
  return (driver && driver.id === S.lastDriver && Date.now() - S.controllerAt < CLIP_DRIVER_MS ? driver : null) || viewing || driver;
}
function clipTargets() { const p = clipPeer(); return p ? [p] : []; }
async function clipTick() {
  if (clip.busy) return;
  if (!S.clipSync || !S.sessions.size) { clip.live = false; clip.last = ''; return; }
  clip.busy = true;
  try {
    const r = await invoke('clip_poll', { last: clip.seq });
    const first = !clip.live;
    clip.live = true;
    if (r.seq === clip.seq) return;
    clip.seq = r.seq;
    if (first) { clip.last = typeof r.text === 'string' ? r.text : ''; return; }   // what was already copied before the session stays private
    if (r.files) {   // files copied in Explorer: offered to the peer (it still has to accept); never blocks the text sync
      if (S.clipFiles && clipTargets().length) { clip.last = ''; clipSendFiles(); }
      return;
    }
    if (typeof r.text !== 'string' || !r.text) {
      if (r.image && clipTargets().length) { clip.last = ''; await clipSendImage(); }
      return;
    }
    if (r.text === clip.last) return;
    clip.last = r.text;
    for (const s of clipTargets()) send({ t: 'clip', to: s.id, text: r.text });
  } catch { /* clipboard busy or unavailable: try again next tick */ }
  finally { clip.busy = false; }
}
setInterval(clipTick, 700);
// ---- files copied in Explorer: one offer (with a manifest) -> the peer accepts -> bytes stream through the file-transfer code ----
let clipFilesBusy = false, clipFilesAgain = false;
const CF_SNAPSHOT_TIMEOUT = 5000;
const TIMED_OUT = Symbol('timeout');
function withTimeout(promise, ms) {
  return new Promise((resolve, reject) => {
    const h = setTimeout(() => reject(TIMED_OUT), ms);
    promise.then((v) => { clearTimeout(h); resolve(v); }, (e) => { clearTimeout(h); reject(e); });
  });
}
const CF_ERRORS = { big: 'cf_too_big', many: 'cf_too_many', long: 'cf_path_long', busy: 'cf_busy' };   // 'none' = nothing usable: silent
async function clipSendFiles() {
  if (clipFilesBusy) { clipFilesAgain = true; return; }   // a second copy while the first is being read: handled right after
  clipFilesBusy = true;
  let tid = 0, snap = null, offered = false;
  try {
    const peer = clipPeer();
    if (!peer || !peer.perms.files || S.linkDown || S.ws?.readyState !== WebSocket.OPEN) return;
    tid = newTid();
    // the native walk can hang on a dead network share: give up after a hard limit so this never stays busy forever
    const job = invoke('fileset_snapshot', { id: tid });
    try { snap = await withTimeout(job, CF_SNAPSHOT_TIMEOUT); }
    catch (e) {
      if (e === TIMED_OUT) { toast(t('cf_busy'), true); job.then(() => invoke('fileset_release', { id: tid })).catch(() => {}); }   // free the set if it finishes later
      else { const k = CF_ERRORS[String(e)]; if (k) toast(t(k), true); }
      return;
    }
    if (snap.skipped > 0) toast(t('cf_skipped', { n: snap.skipped }));
    const live = clipPeer();
    if (!live || live.id !== peer.id || S.linkDown || S.ws?.readyState !== WebSocket.OPEN) return;
    if (new TextEncoder().encode(JSON.stringify(snap.items)).length > 1_500_000) { toast(t('cf_too_many'), true); return; }
    // only now (the new copy was read successfully) the older offer nobody has answered yet is replaced
    for (const old of [...transfers.values()]) {
      if (old.set && old.dir === 'out' && old.peer === peer.id && old.state === 'file_waiting') cancelTransfer(old, true);
    }
    const tr = { tid, peer: peer.id, dir: 'out', set: true, name: t('cf_name', { n: snap.items.length }), size: snap.total, done: 0, cancelled: false };
    transfers.set(tid, tr);
    transferItem(tr);
    setTransferState(tr, 'file_waiting');
    offered = true;
    send({ t: 'file', to: peer.id, op: 'offer', tid, name: tr.name, size: snap.total, set: 2, items: snap.items });
  } catch { /* clipboard busy or unavailable */ }
  finally {
    if (snap && !offered) invoke('fileset_release', { id: tid }).catch(() => {});
    clipFilesBusy = false;
    if (clipFilesAgain) { clipFilesAgain = false; clipSendFiles(); }
  }
}
async function onClip(m) {
  const s = S.sessions.get(m.from);
  if (!s || !S.clipSync || !s.perms.control || typeof m.text !== 'string' || !m.text || m.text.length > CLIP_MAX) return;
  if (clipPeer()?.id !== s.id) return;                         // only the peer I currently share the clipboard with
  clip.last = m.text;
  try { clip.seq = await invoke('clip_set', { text: m.text }); } catch { /* ignore */ }
}

// ---- clipboard images: host/viewer copy a picture -> BMP (native) -> PNG/JPEG <= 1.5 MB -> relay kind 4 -> DIB (native) ----
const CLIP_IMG_MAX = 1_500_000;            // the relay caps a frame at 2 MB
const CLIP_IMG_PIXELS = 12_000_000;        // keeps the DIB under the 48 MB native cap
const CLIP_IMG_LEGACY = 400_000;           // to a peer without chunked transfer: one message, so keep it small
async function clipEncodeImage(bmp, max = CLIP_IMG_MAX) {
  const bitmap = await createImageBitmap(new Blob([bmp], { type: 'image/bmp' }));
  try {
    let w = bitmap.width, h = bitmap.height;
    while (w * h > CLIP_IMG_PIXELS) { w = Math.round(w * 0.8); h = Math.round(h * 0.8); }
    for (let step = 0; step < 5; step++) {
      const cv = new OffscreenCanvas(w, h);
      const g = cv.getContext('2d');
      g.fillStyle = '#fff'; g.fillRect(0, 0, w, h);          // a clipboard bitmap has no meaningful alpha
      g.drawImage(bitmap, 0, 0, w, h);
      let b = await cv.convertToBlob({ type: 'image/png' });
      if (b.size <= max) return b;
      b = await cv.convertToBlob({ type: 'image/jpeg', quality: 0.85 });
      if (b.size <= max) return b;
      w = Math.max(1, Math.round(w * 0.7)); h = Math.max(1, Math.round(h * 0.7));
    }
    return null;
  } finally { bitmap.close(); }
}
async function clipSendImage() {
  const targets = clipTargets();
  if (!targets.length || S.linkDown || S.ws?.readyState !== WebSocket.OPEN) return;
  const bmp = await invoke('clip_get_image');
  for (const s of targets) {
    const chunked = !!s.caps?.ci && !!window.ZLBulk;
    const blob = await clipEncodeImage(bmp, chunked ? CLIP_IMG_MAX : CLIP_IMG_LEGACY);
    if (!blob) continue;
    const body = new Uint8Array(await blob.arrayBuffer());
    if (S.sessions.get(s.id) !== s) continue;
    if (chunked) { bulkSendBytes(s, body, 'clipimg'); continue; }
    const buf = new Uint8Array(5 + body.length);
    new DataView(buf.buffer).setUint32(0, s.id); buf[4] = 4;
    buf.set(body, 5);
    S.ws.send(buf);
  }
}

/* ---- big data in small acknowledged pieces (bulk.js), always over the relay socket ---- */
const BULK_SOCKET_MAX = 64 * 1024;         // do not add to a socket that still holds more than this
const INPUT_RECENT_MS = 120;
const recentInput = () => Date.now() - S.lastInputAt < INPUT_RECENT_MS;
function bulkSendBytes(s, bytes, kind) {
  s.blobOut?.cancel(true);
  const sender = new window.ZLBulk.Sender({
    sendJson: (m) => send({ ...m, to: s.id }),
    sendChunk: (msg) => sendBin(7, msg, s.id),
    blocked: () => S.linkDown || S.ws?.readyState !== WebSocket.OPEN || S.ws.bufferedAmount > BULK_SOCKET_MAX,
    recentInput,
  }, newTid(), bytes, kind, () => { if (s.blobOut === sender) s.blobOut = null; });
  s.blobOut = sender.done ? null : sender;
  return sender;
}
function onBlobMsg(m) {
  const s = S.sessions.get(m.from);
  if (!s || !window.ZLBulk) return;
  if (m.op === 'ack') { if (s.blobOut?.x === m.x) s.blobOut.onAck(m.got); return; }
  if (m.op === 'cancel' && s.blobOut?.x === m.x) return s.blobOut.cancel(false);
  s.blobIn ||= new window.ZLBulk.Receiver({
    sendJson: (x) => send({ ...x, to: s.id }),
    // same gate as a clipboard picture: sync on, control allowed, and the peer I currently share the clipboard with
    accept: () => S.clipSync && s.perms.control && clipPeer()?.id === s.id,
    deliver: (kind, bytes) => { if (kind === 'clipimg' && S.clipSync && clipPeer()?.id === s.id) imageToClipboard(new Blob([bytes]), false).catch(() => {}); },
  }, { clipimg: CLIP_IMG_MAX });
  s.blobIn.onMessage(m);
}
async function onClipImage(s, buf) {
  if (!S.clipSync || !s.perms.control || clipPeer()?.id !== s.id || buf.byteLength < 16 || buf.byteLength > CLIP_IMG_MAX + 8) return;
  await imageToClipboard(new Blob([new Uint8Array(buf, 5)]), false);
}
// a PNG/JPEG/... blob -> this PC's clipboard as a bitmap. `shrink`: scale a huge picture down instead of refusing it
async function imageToClipboard(blob, shrink) {
  const bitmap = await createImageBitmap(blob);
  try {
    let w = bitmap.width, h = bitmap.height;
    if (shrink) while (w * h > CLIP_IMG_PIXELS) { w = Math.round(w * 0.8); h = Math.round(h * 0.8); }
    if (!w || !h || w * h > CLIP_IMG_PIXELS) return false;
    const cv = new OffscreenCanvas(w, h);
    const g = cv.getContext('2d', { willReadFrequently: true });
    g.fillStyle = '#fff'; g.fillRect(0, 0, w, h);
    g.drawImage(bitmap, 0, 0, w, h);
    const px = g.getImageData(0, 0, w, h).data;
    const dib = new Uint8Array(40 + w * h * 4);
    const dv = new DataView(dib.buffer);
    dv.setUint32(0, 40, true); dv.setInt32(4, w, true); dv.setInt32(8, h, true);
    dv.setUint16(12, 1, true); dv.setUint16(14, 32, true); dv.setUint32(20, w * h * 4, true);
    for (let y = 0; y < h; y++) {                              // DIB rows run bottom-up, pixels are BGRA
      let o = 40 + (h - 1 - y) * w * 4, i = y * w * 4;
      for (let x = 0; x < w; x++, o += 4, i += 4) { dib[o] = px[i + 2]; dib[o + 1] = px[i + 1]; dib[o + 2] = px[i]; dib[o + 3] = 255; }
    }
    clip.last = '';
    clip.seq = await invoke('clip_set_image', dib);   // noted as ours: the clipboard sync does not send it back
    return true;
  } finally { bitmap.close(); }
}

/* ---- «copy image» on a picture that was sent or received as a file ---- */
const IMAGE_NAME = /\.(png|jpe?g|gif|bmp|webp)$/i;
const IMG_KEEP_BYTES = 25 * 1024 * 1024, IMG_KEEP_COUNT = 6;   // bounded: only the latest few received pictures stay in memory
const receivedImages = [];
function keepReceivedImage(tr) {
  tr.image = new Blob(tr.parts); tr.parts = null;
  receivedImages.push(tr);
  while (receivedImages.length > IMG_KEEP_COUNT) {
    const old = receivedImages.shift();
    old.image = null;
    setTransferState(old, old.state, old.extra);   // its copy button goes away with the bytes
  }
}
async function copyTransferImage(tr) {
  let ok = false;
  try { ok = !!tr.image && await imageToClipboard(tr.image, true); } catch { ok = false; }
  toast(t(ok ? 'image_copied' : 'copy_fail'), !ok);
}

/* ------------------------------------------------------------------ audio */
// Host: WASAPI loopback (native) -> 20 ms PCM -> Opus (WebCodecs) -> relay kind 3, only to viewers that switched sound on.
// Viewer: relay kind 3 -> Opus decoder -> small jitter buffer -> speakers. Sound is off until the viewer asks for it.
const AUDIO = { enc: null, on: false, busy: false, again: false, ts: 0, excl: false };
const A = { ctx: null, gain: null, next: 0, played: 0 };
const audioSupported = () => typeof AudioEncoder !== 'undefined' && typeof AudioDecoder !== 'undefined' && typeof AudioContext !== 'undefined';

function stopHostAudio() {
  invoke('audio_stop').catch(() => {});
  try { AUDIO.enc?.close(); } catch { /* closed */ }
  AUDIO.enc = null; AUDIO.on = false;
}
async function hostAudioSync() {
  if (AUDIO.busy) { AUDIO.again = true; return; }
  const want = audioSupported() && hostSessions().some((s) => s.audio && !s.peerDown);
  // while a voice chat is open the capture must leave this app's own sound out, or the other side would hear
  // their own voice come back inside the PC's audio: that needs a restart of the capture when it changes
  const excl = want && (voiceLive() || viewerSessions().length > 0);   // ...nor may another device's sound that we are playing
  if (want === AUDIO.on && (!want || excl === AUDIO.excl)) return;
  AUDIO.busy = true;
  try {
    if (want) {
      if (AUDIO.on) stopHostAudio();
      const enc = new AudioEncoder({ output: onOpusChunk, error: () => stopHostAudio() });
      enc.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2, bitrate: 64000 });
      const ch = new Channel();
      ch.onmessage = (ab) => encodePcm(enc, ab);
      const isolated = await invoke('audio_start', { onPcm: ch, excludeSelf: excl });
      AUDIO.enc = enc; AUDIO.on = true; AUDIO.ts = 0; AUDIO.excl = excl;
      if (excl && voiceLive() && isolated === false) voiceHeadphonesNote();
    } else stopHostAudio();
  } catch {
    stopHostAudio();
    for (const s of S.sessions.values()) if (s.audio) { s.audio = false; send({ t: 'audio', to: s.id, state: 'err' }); }
  } finally {
    AUDIO.busy = false;
    if (AUDIO.again) { AUDIO.again = false; hostAudioSync(); }
  }
}
function encodePcm(enc, ab) {
  if (!(ab instanceof ArrayBuffer)) ab = new Uint8Array(ab).buffer;
  const ts = AUDIO.ts; AUDIO.ts += 20000;
  if (enc !== AUDIO.enc || enc.state !== 'configured' || enc.encodeQueueSize > 8) return;   // never let sound pile up
  const ad = new AudioData({ format: 'f32', sampleRate: 48000, numberOfFrames: 960, numberOfChannels: 2, timestamp: ts, data: new Float32Array(ab) });
  try { enc.encode(ad); } finally { ad.close(); }
}
function onOpusChunk(chunk) {
  const targets = [...S.sessions.values()].filter((s) => s.audio && !s.peerDown);
  for (const s of targets) {
    const direct = s.rtc?.state === 'direct';
    if (!direct && (S.linkDown || S.ws?.readyState !== WebSocket.OPEN || S.ws.bufferedAmount > 256 * 1024)) continue;
    const buf = new ArrayBuffer(5 + chunk.byteLength);
    const dv = new DataView(buf);
    dv.setUint32(0, s.id); dv.setUint8(4, 3);
    chunk.copyTo(new Uint8Array(buf, 5));
    if (direct) s.rtc.sendMedia(buf, 256 * 1024); else S.ws.send(buf);   // same 256 KB drop rule on both paths
  }
}
function onAudioMsg(m) {
  const s = S.sessions.get(m.from);
  if (!s || s.role !== 'viewer' || m.state !== 'err') return;
  s.audioOn = false;
  if (s.id === S.active) $('#btn-sound').setAttribute('aria-pressed', 'false');
  toast(t('audio_unavailable'), true);
}
function ensureAudio() {
  if (!A.ctx) {
    A.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
    A.gain = A.ctx.createGain();
    A.gain.connect(A.ctx.destination);
  }
  A.ctx.resume().catch(() => {});
}
function sendAudioFlag(s) {
  if (s.role !== 'viewer') return;
  sendTo(s, { t: 'ctrl', op: 'audio', on: !!(s.audioOn && s.id === S.active && S.view === 'session') });   // a background tab stays silent
}
function onAudioPacket(s, buf) {
  if (!s.audioOn || s.id !== S.active || S.view !== 'session' || !A.ctx || buf.byteLength < 6) return;
  if (!s.dec) {
    s.dec = new AudioDecoder({ output: (ad) => playAudio(ad), error: () => { try { s.dec?.close(); } catch { /* closed */ } s.dec = null; } });
    s.dec.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 });
  }
  if (s.dec.decodeQueueSize > 10) return;
  s.ats = (s.ats ?? 0) + 20000;
  s.dec.decode(new EncodedAudioChunk({ type: 'key', timestamp: s.ats, data: new Uint8Array(buf, 5) }));
}
function playAudio(ad) {
  try {
    const n = ad.numberOfFrames;
    const buf = A.ctx.createBuffer(2, n, 48000);
    const tmp = new Float32Array(n);
    for (let c = 0; c < 2; c++) { ad.copyTo(tmp, { planeIndex: Math.min(c, ad.numberOfChannels - 1), format: 'f32-planar' }); buf.copyToChannel(tmp, c); }
    const src = A.ctx.createBufferSource();
    src.buffer = buf; src.connect(A.gain);
    const now = A.ctx.currentTime;
    if (A.next < now + 0.02 || A.next > now + 0.4) A.next = now + 0.08;   // ~80 ms jitter buffer; resync after silence or a stall
    src.start(A.next);
    A.next += n / 48000;
    A.played++;
  } finally { ad.close(); }
}

/* ------------------------------------------------------------------ voice chat */
// Two-way talk, either side may ask, the other side must say yes (see voice.js). Mic -> Opus -> relay kind 6.
// Nothing opens before consent, the microphone is closed the moment the last call ends, and "mic open /
// muted" is always visible in the session bar.
const VOICE = { eng: null, noteShown: false };
const voiceOk = () => !!window.ZLVoice && window.ZLVoice.supported();
const voiceLive = () => [...S.sessions.values()].some((s) => s.voice?.active);
function voiceOf(s) {
  if (!s.voice) {
    s.voice = new window.ZLVoice.Call({
      send: (o) => { if (S.sessions.get(s.id) === s) sendTo(s, { t: 'voice', ...o }); },
      emit: (ev) => onVoiceEvent(s, ev),
    });
  }
  return s.voice;
}
function voiceEngine() {
  if (!VOICE.eng) {
    VOICE.eng = new window.ZLVoice.Engine({
      sessions: () => S.sessions.values(),
      sendBin: (s, buf) => {   // voice never queues: late sound is worse than none
        const ws = S.ws;
        if (S.linkDown || !ws || ws.readyState !== WebSocket.OPEN || ws.bufferedAmount > 128 * 1024) return;
        ws.send(buf);
      },
      onMicError: voiceMicError,
    });
  }
  return VOICE.eng;
}
function onVoiceMsg(m) {
  const s = S.sessions.get(m.from);
  if (!s) return;
  if (!voiceOk()) { if (m.op === 'req') sendTo(s, { t: 'voice', op: 'no' }); return; }   // cannot do voice here: decline instead of leaving the asker hanging
  voiceOf(s).onMessage(m);
}
function onVoicePacket(s, buf) { if (VOICE.eng && s.voice?.active) VOICE.eng.onPacket(s, buf); }
function onVoiceEvent(s, ev) {
  const key = { start: 'voice_started', stopped: 'voice_stopped', denied: 'voice_denied', timeout: 'voice_timeout', missed: 'voice_missed' }[ev];
  if (key) toast(t(key), ev === 'denied' || ev === 'timeout');
  if (ev === 'peer-mute' && s.voice?.peerMuted) toast(t('voice_peer_muted'));
  voiceSync();
}
function voiceMicError(e) {
  const n = e?.name;
  toast(t(n === 'NotAllowedError' || n === 'SecurityError' ? 'voice_err_perm' : n === 'NotFoundError' || n === 'OverconstrainedError' ? 'voice_err_none' : 'voice_err_other'), true);
  for (const s of S.sessions.values()) s.voice?.stop();
}
function voiceHeadphonesNote() { if (!VOICE.noteShown) { VOICE.noteShown = true; toast(t('voice_headphones'), true); } }
// open or close the microphone and the capture isolation to match the calls that are on
function voiceSync() {
  if (voiceOk() && (voiceLive() || VOICE.eng)) voiceEngine().sync().then(renderVoice).catch(() => {});
  hostAudioSync();
  renderVoice();
}
function voiceToggle(s) {
  if (!voiceOk()) return toast(t('voice_unsupported'), true);
  const v = voiceOf(s);
  if (v.state === 'off') { voiceEngine()._ctx(); v.request(); if (v.state === 'asking') toast(t('voice_asking')); }
  else if (v.state === 'ringing') { voiceEngine()._ctx(); v.accept(); }
  else v.stop();
}
function hostVoiceBtn(s) {
  if (!voiceOk()) return null;
  const v = voiceOf(s);
  const b = document.createElement('button');
  b.type = 'button'; b.className = 'btn small';
  b.textContent = t(v.state === 'on' ? 'voice_end' : v.state === 'asking' ? 'voice_waiting' : 'voice_start');
  b.setAttribute('aria-pressed', String(v.state === 'on'));
  b.onclick = () => voiceToggle(s);
  return b;
}
function renderVoice() {
  const ok = voiceOk();
  const a = S.role === 'viewer' ? activeViewer() : null;
  const b = $('#btn-voice');
  b.hidden = !(ok && a);
  const st = a?.voice?.state ?? 'off';
  b.setAttribute('aria-pressed', String(st === 'on' || st === 'asking'));
  const live = ok && voiceLive();
  const m = $('#btn-mute');
  m.hidden = !live;
  const muted = !!VOICE.eng?.muted;
  m.setAttribute('aria-pressed', String(!muted));
  $('#mute-txt').textContent = t(muted ? 'voice_muted' : 'voice_live');
  const ringing = ok ? [...S.sessions.values()].find((s) => s.voice?.state === 'ringing') : null;
  $('#voice-ask').hidden = !ringing;
  if (ringing) $('#voice-ask-body').textContent = t('voice_ask_body', { name: peerLabel(ringing) });
  renderHostPeers();
}
$('#btn-voice').addEventListener('click', () => { const a = activeViewer(); if (a) voiceToggle(a); });
$('#btn-mute').addEventListener('click', () => {
  const eng = VOICE.eng; if (!eng) return;
  eng.setMuted(!eng.muted);
  for (const s of S.sessions.values()) s.voice?.setMuted(eng.muted);
  renderVoice();
});
const ringingVoice = () => [...S.sessions.values()].find((s) => s.voice?.state === 'ringing');
$('#voice-accept').addEventListener('click', () => { const s = ringingVoice(); if (s) voiceToggle(s); });
$('#voice-reject').addEventListener('click', () => { ringingVoice()?.voice.reject(); });

/* ------------------------------------------------------------------ diagnostics report */
const maskId = (id) => String(id).replace(/^(\d{3})\d{3}(\d{3})$/, '$1***$2');
async function diagnosticsText() {
  let version = '?';
  try { version = await window.__TAURI__.app.getVersion(); } catch { /* ignore */ }
  const ms = (v) => (v === null || v === undefined ? '-' : `${Math.round(v)}ms`);
  const now = performance.now();
  const lines = [
    `Zaki Link ${version}  ${new Date().toISOString()}  id=${maskId(S.id)}`,
    `server=${S.server} socket=${S.wsState} serverRtt=${ms(S.serverRtt)} linkDown=${S.linkDown} buffered=${S.ws?.bufferedAmount ?? '-'}`,
    `settings: unattended=${S.unattended} rotate=${S.rotate} clip=${S.clipSync} clipFiles=${S.clipFiles} direct=${S.direct} h264=${S.h264} autoUpdate=${upd.auto} rec=${S.recEnabled}/${S.recOn} autoQuality=${S.autoQuality} updating=${S.updating}`,
    `host: locked=${S.deskLocked} captureAge=${S.capAge}ms secureArmed=${S.secureArmed}`,
  ];
  for (const s of S.sessions.values()) {
    lines.push(`session ${s.role} ${maskId(s.id)} route=${s.rtc?.state || 'relay'} peerDown=${s.peerDown} caps=${s.caps ? Object.keys(s.caps).filter((k) => s.caps[k]).join(',') : 'pending'}`
      + (s.role === 'viewer' ? ` rtt=${ms(s.rtt)} received=${s.received} shown=${s.shown} lastFrame=${ms(now - s.lastFrameAt)} desk=${s.deskState || 'user'} quality=${s.quality} stalled=${s.stalled}`
        : s.flow ? ` window=${s.flow.w.toFixed(1)} base=${isFinite(s.flow.base) ? Math.round(s.flow.base) : '-'}ms inAir=${s.flow.flight.length} lost=${s.flow.lost}` : ' (no flow control: older viewer)'));
  }
  return [...lines, '', ...EVENTS].join('\r\n');
}
$('#btn-diag').addEventListener('click', async () => {
  try {
    const path = await invoke('save_diagnostics', { text: await diagnosticsText() });
    toast(t('diag_saved'));
    invoke('reveal_download', { path }).catch(() => {});
  } catch { toast(t('diag_failed'), true); }
});

/* ------------------------------------------------------------------ auto update */
// The relay serves a signed update feed; the native updater verifies the signature before installing.
const updatesOff = invoke('updates_disabled').catch(() => false);
const upd = { found: null, busy: false, checking: false, failed: null, timer: null, auto: store.get('autoupdate2', true), askedFor: null };   // auto = installs by itself when the app is idle (ON unless the person turned it off); with it off, a window asks
function renderUpdate() {
  const bar = $('#update-bar');
  bar.hidden = !upd.found;
  if (!upd.found) return;
  const inSession = S.sessions.size > 0;
  if (!upd.busy) {
    $('#update-text').textContent = t('update_avail', { v: upd.found.version });
    $('#btn-update').textContent = inSession ? t('update_busy') : t('update_now');
  }
  $('#btn-update').disabled = inSession || upd.busy;
  maybeAskUpdate();
}
// A new version: a window asks «download and install?» by itself (no button to look for). «Not now» = the next time the app is opened
// (it is kept only in memory). Never in the middle of a session, a handshake or another open window.
// installing without asking: the person's own switch, or a PC that is kept for others to connect to (nobody sits there to press a button)
const updateAuto = () => upd.auto || S.unattended;
function maybeAskUpdate() {
  const v = upd.found?.version;
  const d = $('#dlg-update');
  if (d.open && inUse()) return void d.close('busy');   // a session or a handshake started meanwhile (a viewer may knock at an unattended PC): the question goes away, and comes back later
  if (!v || upd.busy || upd.askedFor === v || upd.failed === v || updateAuto()) return;
  if (d.open || !updateIdle()) return;
  $('#update-dlg-body').textContent = t('update_dlg_body', { v });
  d.showModal();
}
$('#dlg-update').addEventListener('close', () => {
  const d = $('#dlg-update'), rv = d.returnValue; d.returnValue = '';
  if (rv === 'install') return void installUpdate();
  if (rv === 'busy') return;   // closed by the app (a session started), not answered: it asks again when it is quiet
  if (upd.found) upd.askedFor = upd.found.version;   // «not now» (or Esc): not again until the app is opened next time
});
const setUpdateStatus = (text) => { for (const el of document.querySelectorAll('.upd-status')) el.textContent = text; };
// manual = the person pressed "check for updates": allowed even during a session (it only looks), and always answered
async function checkUpdate(manual = false) {
  if (await updatesOff) return;   // a CI build driven by a test: it never updates itself
  if (upd.busy || upd.checking || (S.sessions.size && !manual)) return;   // never poll in the middle of a session
  upd.checking = true;
  if (manual) setUpdateStatus(t('update_checking'));
  try {
    upd.found = (await window.__TAURI__.updater.check()) ?? null;
    setUpdateStatus(upd.found ? t('update_avail', { v: upd.found.version }) : t('update_none'));
    if (manual) upd.failed = null;
  } catch { if (manual) setUpdateStatus(t('update_check_failed')); }   // offline or no feed: stay quiet otherwise
  finally { upd.checking = false; }
  renderUpdate();
  scheduleAutoUpdate();
}
// An install exits the app. It starts by itself only after a full minute with no session, no handshake and no
// open dialog; while it runs, every incoming and outgoing connection is refused (S.updating).
const UPDATE_QUIET_MS = 5_000;   // a few seconds without a session, a handshake or an open window
const inUse = () => S.sessions.size > 0 || !!S.pending || S.hostPending.size > 0;
const updateIdle = () => !inUse() && !document.querySelector('dialog[open]')
  && !(document.activeElement?.matches('input, textarea') && document.activeElement.value);
function scheduleAutoUpdate() {
  if (!updateAuto() || !upd.found || upd.busy || upd.failed === upd.found.version || !updateIdle()) return;
  if (Date.now() - S.lastBusyAt < UPDATE_QUIET_MS) return;
  toast(t('update_auto_soon'));
  logEvent('update', 'automatic install ' + upd.found.version);
  installUpdate();
}
async function installUpdate() {
  if (!upd.found || upd.busy || inUse()) return;
  upd.busy = true; S.updating = true; renderUpdate();
  const b = $('#btn-update');
  let total = 0, got = 0;
  invoke('watchdog_pause', { minutes: 15 }).catch(() => {});   // the installer closes the app on purpose: the watcher must not bring it back
  try {
    await upd.found.downloadAndInstall((ev) => {
      if (ev.event === 'Started') total = ev.data.contentLength ?? 0;
      else if (ev.event === 'Progress') { got += ev.data.chunkLength; if (total) b.textContent = t('update_downloading', { p: Math.min(100, Math.round((got / total) * 100)) }); }
      else if (ev.event === 'Finished') b.textContent = t('update_installing');
    });
    // on Windows the installer takes over and closes the app here
  } catch {
    invoke('watchdog_pause', { minutes: 0 }).catch(() => {});
    upd.busy = false; S.updating = false; upd.failed = upd.found?.version ?? null;   // do not retry by itself in a loop
    toast(t('update_failed'), true); renderUpdate();
  }
}
$('#btn-update').addEventListener('click', installUpdate);
for (const b of document.querySelectorAll('.btn-check-upd')) b.addEventListener('click', () => checkUpdate(true));
setTimeout(checkUpdate, 3000);   // a few seconds after the app opens (the automatic install then starts as soon as nothing is in use)
setInterval(checkUpdate, 3600_000);
setInterval(() => { scheduleAutoUpdate(); maybeAskUpdate(); }, 5000);   // an update found while the app was busy installs once it has been quiet

/* the page tells the small watcher it is alive; with the watcher on, a killed or frozen app starts again by itself */
function watchdogSync() { invoke('watchdog_set', { on: S.watchdog }).then((started) => { if (started === true) audit('watchdog started'); }).catch(() => {}); }
setInterval(() => invoke('app_alive').catch(() => {}), 5000);
setInterval(() => { if (S.watchdog) watchdogSync(); }, 30_000);

window.addEventListener('beforeunload', () => { for (const id of S.sessions.keys()) send({ t: 'bye', to: id, reason: 'closed' }); });

(async function init() {
  applyI18n();
  applyPtrSize();
  pushTouchMode();
  hostFirstSync();
  await migrateContacts();
  await restoreBook();   // the device book: the page's copy and the file's copy agree before anything is shown
  renderIdentity();
  try { S.deviceName = await invoke('device_name'); } catch { /* ignore */ }
  if (window.ZLVideoDecoder) window.ZLVideoDecoder.supported().then((v) => { S.vdecOk = v; }).catch(() => {});
  await loadTrust(); renderTrustList();
  await loadReturns();   // before the relay can send the first connection: a phone coming back must find its token
  connectWs();
  watchdogSync();
  // "the app opens by itself when Windows starts" is the default (decided once; the owner can switch it off in Settings)
  if (!store.get('autostart_decided', false)) {
    store.set('autostart_decided', true);
    if (S.remoteRestart) {
      try { if (!(await invoke('autostart_get')).enabled) { await invoke('autostart_set', { on: true }); audit('autostart on by default'); } } catch { /* not Windows */ }
    }
  }
  try { $('#home-version').textContent = t('app_version', { v: await window.__TAURI__.app.getVersion() }); } catch { /* ignore */ }
})();
