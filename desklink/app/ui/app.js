'use strict';
/* Zaki Link frontend.
 * Rust (src-tauri) provides native capabilities: screen capture, input
 * injection, receiving files. This file owns the network protocol (see
 * server/server.js), the UI and the session state machine. */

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

const t = (k, vars = {}) => (window.I18N.ar[k] ?? k).replace(/\{(\w+)\}/g, (_, v) => vars[v] ?? '');
const fmtSize = (n) => (n < 1024 ? `${n} ${t('u_b')}` : n < 1048576 ? `${(n / 1024).toFixed(1)} ${t('u_kb')}` : n < 1073741824 ? `${(n / 1048576).toFixed(1)} ${t('u_mb')}` : `${(n / 1073741824).toFixed(2)} ${t('u_gb')}`);

function applyI18n() {
  for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
  for (const el of document.querySelectorAll('[data-i18n-title]')) el.title = t(el.dataset.i18nTitle);
  for (const el of document.querySelectorAll('[data-i18n-label]')) el.setAttribute('aria-label', t(el.dataset.i18nLabel));
  for (const el of document.querySelectorAll('[data-i18n-ph]')) el.placeholder = t(el.dataset.i18nPh);
  renderConn(); renderRecent(); renderContacts(); renderSessionBar();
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

/* ------------------------------------------------------------------ state */
const S = {
  ws: null, online: false, wsState: 'off',
  id: store.get('id'), key: store.get('key'), pw: store.get('pw'),
  server: store.get('server', DEFAULT_SERVER),
  rotate: store.get('rotate', true), unattended: store.get('unattended', false),
  deviceName: 'PC',
  role: null,            // null | 'host' | 'viewer'
  peer: null, perms: { control: false, files: false }, screens: [], peerName: '',
  pending: null,         // viewer: { to, nonce, timer }
  hostPending: new Map(),// host: from -> { nonce, timer, authed }
  fails: 0, lockUntil: 0,
  reconnectDelay: 1000, reconnectTimer: null, pingTimer: null, lastPong: 0,
  linkDown: false, peerDown: false, downTimer: null,
};

if (!S.id || !S.key) { S.id = randomId(); S.key = hex(rand(16)); store.set('id', S.id); store.set('key', S.key); }
if (!S.pw) { S.pw = randomPassword(); store.set('pw', S.pw); }

/* ------------------------------------------------------------------ network */
function send(obj) { if (S.ws?.readyState === WebSocket.OPEN) S.ws.send(JSON.stringify(obj)); }
function sendBin(kind, payload) {
  if (S.ws?.readyState !== WebSocket.OPEN) return;
  const out = new Uint8Array(5 + payload.byteLength);
  new DataView(out.buffer).setUint32(0, S.peer);
  out[4] = kind;
  out.set(payload, 5);
  S.ws.send(out);
}

function connectWs() {
  clearTimeout(S.reconnectTimer);
  if (S.ws) { S.ws.onclose = null; S.ws.close(); }
  setWsState('wait');
  let ws;
  try { ws = new WebSocket(S.server); } catch { setWsState('off'); scheduleReconnect(); return; }
  ws.binaryType = 'arraybuffer';
  S.ws = ws;
  ws.onopen = () => { send({ t: 'register', id: S.id, key: S.key }); };
  ws.onmessage = (ev) => {
    if (typeof ev.data === 'string') { try { onText(JSON.parse(ev.data)); } catch (e) { console.error(e); } }
    else onBinary(ev.data);
  };
  ws.onclose = () => {
    clearInterval(S.pingTimer);
    setWsState('off');
    if (S.pending) failPending(t('err_not_connected'));   // a half-done handshake dies with the socket
    cancelAllHostPending();
    // An accepted session is NOT ended here: the server keeps it for ~2 minutes
    // and we reconnect in the background (see onLinkDown / onRegistered).
    if (S.role) onLinkDown();
    scheduleReconnect();
  };
  ws.onerror = () => {};
}
function scheduleReconnect() {
  clearTimeout(S.reconnectTimer);
  const jitter = Math.random() * 300;
  S.reconnectTimer = setTimeout(connectWs, S.reconnectDelay + jitter);
  S.reconnectDelay = Math.min(S.reconnectDelay * 1.6, S.role ? 3000 : 15000);
}
function startPing() {
  clearInterval(S.pingTimer);
  S.lastPong = Date.now();
  S.pingTimer = setInterval(() => {
    if (Date.now() - S.lastPong > 60000) { S.ws?.close(); return; } // half-open socket: force a reconnect
    send({ t: 'ping' });
  }, 15000);
}

/* ---- link state: keep the session alive across network drops ---- */
function renderLink() {
  const n = $('#link-note');
  const msg = S.linkDown ? t('link_down') : S.peerDown ? t('peer_down') : '';
  n.hidden = !msg; n.textContent = msg;
}
function onLinkDown() {
  if (S.linkDown) return;
  S.linkDown = true;
  failLiveTransfers();
  if (S.role === 'host') invoke('release_all_input').catch(() => {});
  renderLink();
  clearTimeout(S.downTimer);
  S.downTimer = setTimeout(() => endSession(t('err_conn_lost'), { notify: false, error: true }), 125000);
}
function onLinkRestored() {
  clearTimeout(S.downTimer);
  if (!S.linkDown) return;
  S.linkDown = false;
  renderLink();
  toast(t('link_back'));
  refreshStream();
}
function refreshStream() {
  if (S.role === 'host') { invoke('release_all_input').catch(() => {}); invoke('request_frame').catch(() => {}); }
  else if (S.role === 'viewer') { sendCfg(); send({ t: 'ctrl', to: S.peer, op: 'refresh' }); }
}
function onPeerState(m) {
  if (m.from !== S.peer) return;
  const down = m.state === 'down';
  if (down === S.peerDown) return;
  S.peerDown = down;
  if (down) failLiveTransfers();
  renderLink();
  if (!down) refreshStream();
}
function onRegistered(m) {
  S.reconnectDelay = 1000; setWsState('on'); startPing();
  if (S.role) {
    if (Array.isArray(m.sessions) && m.sessions.includes(S.peer)) onLinkRestored();
    else endSession(t('ended_timeout'), { notify: false, error: true });
  }
}
function setWsState(s) { S.wsState = s; S.online = s === 'on'; renderConn(); }
function renderConn() {
  const el = $('#conn');
  el.dataset.state = S.wsState;
  $('#conn-text').textContent = t(S.wsState === 'on' ? 'server_on' : S.wsState === 'wait' ? 'server_wait' : 'server_off');
}

/* ------------------------------------------------------------------ dispatch */
function onText(m) {
  switch (m.t) {
    case 'registered': onRegistered(m); break;
    case 'peer': onPeerState(m); break;
    case 'pong': S.lastPong = Date.now(); break;
    case 'error': onServerError(m); break;
    case 'offline': failPending(t('err_offline')); break;
    case 'incoming': onIncoming(m.from); break;
    case 'challenge': onChallenge(m); break;
    case 'auth': onAuth(m); break;
    case 'accept': onAccepted(m); break;
    case 'reject': onRejected(m); break;
    case 'bye': onBye(m); break;
    case 'input': if (S.role === 'host' && m.from === S.peer) onRemoteInput(m); break;
    case 'ctrl': if (S.role === 'host' && m.from === S.peer) onCtrl(m); break;
    case 'chat': if (m.from === S.peer) addChat(String(m.text ?? '').slice(0, 2000), false); break;
    case 'file': if (m.from === S.peer) onFileMsg(m); break;
  }
}

function onServerError(m) {
  if (m.code === 'id_taken') {
    S.id = randomId(); S.key = hex(rand(16)); store.set('id', S.id); store.set('key', S.key);
    send({ t: 'register', id: S.id, key: S.key });
  } else if (m.code === 'rate_limited') { failPending(t('err_rate')); }
}

function onBinary(buf) {
  if (buf.byteLength < 6) return;
  const from = new DataView(buf).getUint32(0);
  if (from !== S.peer) return;
  const kind = new Uint8Array(buf)[4];
  if (kind === 1 && S.role === 'viewer') onVideo(buf);
  else if (kind === 2) onFileChunk(buf);
}

/* ------------------------------------------------------------------ identity UI */
function renderIdentity() {
  $('#my-id').textContent = fmtId(S.id);
  $('#my-pw').textContent = S.pw;
}
function newPassword() { S.pw = randomPassword(); store.set('pw', S.pw); renderIdentity(); }

/* ------------------------------------------------------------------ viewer: connect */
function startConnect(rawId, opts = {}) {
  const id = Number(String(rawId).replace(/\s+/g, ''));
  if (!/^\d{9}$/.test(String(id))) return toast(t('err_invalid_id'), true);
  if (id === S.id) return toast(t('err_self'), true);
  if (!S.online) return toast(t('err_not_connected'), true);
  if (S.role || S.pending) return;
  // opts.pw: saved password of a contact -> no password dialog (quick connect)
  S.pending = { to: id, nonce: null, pw: opts.pw || null, pwUsed: false, save: false, savePw: false, typedPw: null,
                timer: setTimeout(() => failPending(t('err_timeout')), 90000) };
  setConnecting(true);
  send({ t: 'connect', to: id });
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
  if (S.pending.pw) { // saved contact: answer the challenge without asking
    const pend = S.pending; pend.pwUsed = true;
    hmacHex(normPw(pend.pw), m.nonce).then((mac) => {
      if (S.pending !== pend) return;
      send({ t: 'auth', to: pend.to, mac });
      $('#btn-connect').textContent = t('waiting_accept');
    });
    return;
  }
  $('#password-body').textContent = t('password_body', { id: fmtId(m.from) });
  const input = $('#pw-input');
  input.value = '';
  const known = contacts().find((c) => c.id === m.from);
  $('#pw-save').checked = !!known; $('#pw-save-pw').checked = !!known?.pw;
  $('#dlg-password').showModal();
}
$('#dlg-password').addEventListener('close', async () => {
  const dlg = $('#dlg-password');
  const rv = dlg.returnValue; dlg.returnValue = '';
  if (!S.pending || !S.pending.nonce) return;
  if (rv === 'connect') {
    const pw = normPw($('#pw-input').value);
    $('#pw-input').value = '';
    S.pending.save = $('#pw-save').checked;
    S.pending.savePw = S.pending.save && $('#pw-save-pw').checked;
    S.pending.typedPw = S.pending.savePw ? pw : null; // kept in memory only until the host accepts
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
  S.role = 'viewer'; S.peer = m.from;
  S.perms = { control: !!m.perms?.control, files: !!m.perms?.files };
  S.screens = Array.isArray(m.screens) ? m.screens : [];
  S.peerName = String(m.name ?? '').slice(0, 60);
  rememberRecent(m.from, S.peerName);
  const saved = contacts().find((c) => c.id === m.from);
  if (pend.save) saveContact(m.from, saved?.name || S.peerName, pend.savePw ? pend.typedPw : null);
  else if (saved && pend.pwUsed) saveContact(m.from, saved.name || S.peerName, saved.pw); // refresh order/name only
  enterSession();
  sendCfg();
}
function onRejected(m) {
  const reasons = { bad_password: 'err_bad_password', busy: 'err_busy', locked: 'err_locked', denied: 'err_denied' };
  if (S.pending && m.from === S.pending.to) {
    if (m.reason === 'bad_password' && S.pending.pwUsed) { // the saved password is stale: forget it
      const c = contacts().find((x) => x.id === m.from);
      if (c) saveContact(c.id, c.name, null);
      return failPending(t('err_saved_pw'));
    }
    failPending(t(reasons[m.reason] ?? 'err_rejected'));
  }
}

/* ------------------------------------------------------------------ host: incoming */
function onIncoming(from) {
  if (S.role || S.pending || Date.now() < S.lockUntil || !S.online) {
    send({ t: 'reject', to: from, reason: S.role || S.pending ? 'busy' : 'locked' });
    return;
  }
  const old = S.hostPending.get(from);
  if (old) clearTimeout(old.timer);
  const nonce = hex(rand(16));
  const timer = setTimeout(() => dropHostPending(from, true), 120000);
  S.hostPending.set(from, { nonce, timer, authed: false });
  send({ t: 'challenge', to: from, nonce });
}
function dropHostPending(from, notify) {
  const p = S.hostPending.get(from);
  if (!p) return;
  clearTimeout(p.timer);
  S.hostPending.delete(from);
  if (notify) send({ t: 'reject', to: from, reason: 'timeout' });
  if (incomingFrom === from && $('#dlg-incoming').open) $('#dlg-incoming').close('cancel-silent');
}
function cancelAllHostPending() { for (const from of [...S.hostPending.keys()]) dropHostPending(from, false); }

let incomingFrom = null;
async function onAuth(m) {
  const p = S.hostPending.get(m.from);
  if (!p || p.authed || typeof m.mac !== 'string') return;
  if (Date.now() < S.lockUntil) { dropHostPending(m.from, false); return send({ t: 'reject', to: m.from, reason: 'locked' }); }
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
  if (S.unattended) return acceptIncoming(m.from, { control: true, files: true });
  // ask the user
  if ($('#dlg-incoming').open) return send({ t: 'reject', to: m.from, reason: 'busy' });
  incomingFrom = m.from;
  $('#incoming-body').textContent = t('incoming_body', { id: fmtId(m.from) });
  $('#perm-control').checked = true; $('#perm-files').checked = true;
  try { await appWindow.unminimize(); await appWindow.show(); await appWindow.setFocus(); await appWindow.requestUserAttention(2); } catch { /* ignore */ }
  $('#dlg-incoming').showModal();
}
$('#dlg-incoming').addEventListener('close', () => {
  const dlg = $('#dlg-incoming');
  const rv = dlg.returnValue; dlg.returnValue = '';
  const from = incomingFrom; incomingFrom = null;
  if (from === null || rv === 'cancel-silent') return;
  if (!S.hostPending.has(from)) return;
  if (rv === 'accept') acceptIncoming(from, { control: $('#perm-control').checked, files: $('#perm-files').checked });
  else { dropHostPending(from, false); send({ t: 'reject', to: from, reason: 'denied' }); }
});

async function acceptIncoming(from, perms) {
  dropHostPending(from, false);
  if (S.role) return send({ t: 'reject', to: from, reason: 'busy' });
  let screens = [];
  try { screens = await invoke('list_monitors'); } catch (e) { console.error(e); }
  S.role = 'host'; S.peer = from; S.perms = perms; S.screens = screens; S.peerName = '';
  send({ t: 'accept', to: from, perms, screens, name: S.deviceName });
  const ch = new Channel();
  ch.onmessage = onHostFrame;
  const q = QUALITY.balanced;
  const primary = Math.max(0, screens.findIndex((s) => s.primary));
  try {
    await invoke('start_capture', { cfg: { monitor: primary, fps: q.fps, quality: q.quality, scale: q.scale }, onFrame: ch });
  } catch (e) { console.error(e); toast(t('err_capture'), true); }
  invoke('keep_awake', { on: true }).catch(() => {}); // the host PC must not sleep mid-session
  enterSession();
}

let dropped = false;
function onHostFrame(ab) {
  // Frames are never queued: if the link is down or backed up the frame is dropped
  // (the stream catches up with the newest picture), so memory and lag stay bounded.
  if (S.role !== 'host' || S.linkDown || S.peerDown || S.ws?.readyState !== WebSocket.OPEN) { dropped = true; return; }
  if (!(ab instanceof ArrayBuffer)) ab = new Uint8Array(ab).buffer;
  if (S.ws.bufferedAmount > 1_000_000) { dropped = true; return; }
  const dv = new DataView(ab);
  dv.setUint32(0, S.peer);
  dv.setUint8(4, 1);
  S.ws.send(ab);
}
setInterval(() => {
  if (dropped && S.role === 'host' && !S.linkDown && !S.peerDown && S.ws?.bufferedAmount < 200_000) { dropped = false; invoke('request_frame'); }
}, 300);

/* host: remote input + control messages */
function num(v, lo, hi) { v = Number(v); return Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : lo; }
function onRemoteInput(m) {
  if (!S.perms.control) return;
  let ev;
  switch (m.k) {
    case 'mm': ev = { k: 'mm', x: num(m.x, 0, 1), y: num(m.y, 0, 1) }; break;
    case 'md': case 'mu': ev = { k: m.k, b: num(m.b, 0, 4) | 0 }; break;
    case 'wh': ev = { k: 'wh', dx: num(m.dx, -2400, 2400) | 0, dy: num(m.dy, -2400, 2400) | 0 }; break;
    case 'kd': case 'ku': if (typeof m.code !== 'string' || m.code.length > 24) return; ev = { k: m.k, code: m.code }; break;
    case 'lang': ev = { k: 'lang' }; break;
    default: return;
  }
  invoke('inject_input', { ev }).catch(() => {});
}
function onCtrl(m) {
  if (m.op === 'cfg') {
    const cfg = {
      monitor: num(m.monitor, 0, 16) | 0, fps: num(m.fps, 1, 60) | 0,
      quality: num(m.quality, 10, 95) | 0, scale: num(m.scale, 0.25, 1),
    };
    invoke('set_capture', { cfg }).catch(() => {});
  } else if (m.op === 'refresh') invoke('request_frame');
  else if (m.op === 'release') invoke('release_all_input');
}

/* ------------------------------------------------------------------ session lifecycle */
function onBye(m) {
  if (S.pending && m.from === S.pending.to) return failPending(t('err_rejected'));
  if (S.hostPending.has(m.from)) return dropHostPending(m.from, false);
  if (m.from === S.peer) {
    const msg = m.reason === 'replaced' ? t('ended_replaced') : m.reason === 'timeout' ? t('ended_timeout') : t('ended_peer');
    endSession(msg, { notify: false });
  }
}

function endSession(msg, { notify = true, error = false } = {}) {
  const wasHost = S.role === 'host';
  if (notify && S.peer !== null) send({ t: 'bye', to: S.peer, reason: 'closed' });
  if (S.pending) { clearTimeout(S.pending.timer); S.pending = null; setConnecting(false); }
  if (wasHost) { invoke('stop_capture').catch(() => {}); invoke('keep_awake', { on: false }).catch(() => {}); }
  abortAllTransfers();
  clearTimeout(S.downTimer); S.linkDown = false; S.peerDown = false; renderLink();
  S.role = null; S.peer = null; S.perms = { control: false, files: false };
  resetViewer();
  appWindow.setFullscreen(false).catch(() => {});
  $('#session').hidden = true; $('#home').hidden = false;
  if (wasHost && S.rotate && !S.unattended) newPassword();
  if (msg) toast(msg, error);
}

function enterSession() {
  $('#home').hidden = true; $('#session').hidden = false;
  $('#chat-log').replaceChildren(); $('#transfers').replaceChildren();
  unread = 0; renderUnread(); showSide(false);
  const viewer = S.role === 'viewer';
  $('#screen').hidden = !viewer;
  $('#host-view').hidden = viewer;
  $('#waiting').hidden = !viewer;
  $('#waiting').textContent = t('waiting_screen');
  $('#monitor-wrap').hidden = !viewer || S.screens.length < 2;
  $('#quality-wrap').hidden = !viewer;
  $('#viewonly-wrap').hidden = !viewer || !S.perms.control;
  $('#viewonly').checked = false;
  $('#btn-full').hidden = !viewer;
  $('#btn-lang').hidden = !viewer || !S.perms.control;
  $('#btn-sendfile').disabled = !S.perms.files;
  const sel = $('#monitor');
  sel.replaceChildren(...S.screens.map((s, i) => new Option(`${i + 1}: ${s.width}×${s.height}${s.primary ? ' ★' : ''}`, i)));
  const prim = S.screens.findIndex((s) => s.primary);
  if (prim >= 0) sel.value = String(prim);
  renderSessionBar();
  if (viewer) $('#screen').focus();
}
function renderSessionBar() {
  if (S.role === null) return;
  const viewer = S.role === 'viewer';
  const badge = $('#role-badge');
  badge.textContent = t(viewer ? 'role_viewer' : 'role_host');
  badge.classList.toggle('host', !viewer);
  $('#peer-label').textContent = fmtId(S.peer) + (S.peerName ? ` · ${S.peerName}` : '');
  $('#perm-note').textContent = viewer && !S.perms.control ? t('view_only_note') : '';
  $('#host-msg').textContent = t('host_msg', { id: fmtId(S.peer), ctl: S.perms.control ? t('host_msg_ctl') : '' });
}

/* ------------------------------------------------------------------ viewer: video + input */
const canvas = $('#screen');
const ctx = canvas.getContext('2d', { alpha: false });
let latestFrame = null, decoding = false, frames = 0, bytes = 0, statTimer = null, framesTotal = 0;

function resetViewer() {
  latestFrame = null; clearInterval(statTimer); $('#stats').textContent = '';
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  pendingMove = null;
}
function onVideo(buf) {
  latestFrame = buf;
  if (!decoding) pump();
}
async function pump() {
  decoding = true;
  while (latestFrame) {
    const buf = latestFrame; latestFrame = null;
    try {
      const bmp = await createImageBitmap(new Blob([new Uint8Array(buf, 5)], { type: 'image/jpeg' }));
      if (S.role !== 'viewer') { bmp.close(); continue; }
      if (canvas.width !== bmp.width || canvas.height !== bmp.height) { canvas.width = bmp.width; canvas.height = bmp.height; }
      ctx.drawImage(bmp, 0, 0);
      bmp.close();
      frames++; framesTotal++; bytes += buf.byteLength;
      if (!$('#waiting').hidden) {
        $('#waiting').hidden = true;
        clearInterval(statTimer);
        let last = performance.now();
        statTimer = setInterval(() => {
          const now = performance.now(), dt = (now - last) / 1000; last = now;
          $('#stats').textContent = `${Math.round(frames / dt)} ${t('fps_unit')} · ${Math.round(bytes / 1024 / dt)} ${t('kbs_unit')}`;
          frames = 0; bytes = 0;
        }, 1000);
      }
    } catch { /* corrupt frame: skip */ }
  }
  decoding = false;
}

function sendCfg() {
  const q = QUALITY[$('#quality').value] ?? QUALITY.balanced;
  send({ t: 'ctrl', to: S.peer, op: 'cfg', monitor: Number($('#monitor').value) || 0, fps: q.fps, quality: q.quality, scale: q.scale });
}
$('#quality').addEventListener('change', sendCfg);
$('#monitor').addEventListener('change', () => { $('#waiting').hidden = false; sendCfg(); });

const canControl = () => S.role === 'viewer' && S.perms.control && !$('#viewonly').checked;
function sendInput(o) { if (canControl()) send({ t: 'input', to: S.peer, ...o }); }
function norm(e) {
  const r = canvas.getBoundingClientRect();
  return { x: Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)), y: Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)) };
}
let pendingMove = null;
canvas.addEventListener('pointermove', (e) => {
  if (!canControl()) return;
  const first = pendingMove === null;
  pendingMove = norm(e);
  if (first) requestAnimationFrame(() => { if (pendingMove) sendInput({ k: 'mm', ...pendingMove }); pendingMove = null; });
});
canvas.addEventListener('pointerdown', (e) => {
  canvas.focus();
  if (!canControl()) return;
  e.preventDefault();
  canvas.setPointerCapture(e.pointerId);
  sendInput({ k: 'mm', ...norm(e) });
  sendInput({ k: 'md', b: e.button });
});
canvas.addEventListener('pointerup', (e) => {
  if (!canControl()) return;
  sendInput({ k: 'mm', ...norm(e) });
  sendInput({ k: 'mu', b: e.button });
});
canvas.addEventListener('contextmenu', (e) => e.preventDefault());
canvas.addEventListener('wheel', (e) => {
  if (!canControl()) return;
  e.preventDefault();
  const k = e.deltaMode === 0 ? 1.2 : e.deltaMode === 1 ? 40 : 360;
  sendInput({ k: 'wh', dx: Math.round(e.deltaX * k), dy: Math.round(-e.deltaY * k) });
}, { passive: false });
canvas.addEventListener('keydown', (e) => {
  if (!canControl()) return;
  e.preventDefault();
  sendInput({ k: 'kd', code: e.code });
});
canvas.addEventListener('keyup', (e) => {
  if (!canControl()) return;
  e.preventDefault();
  sendInput({ k: 'ku', code: e.code });
});
$('#btn-lang').addEventListener('click', () => { sendInput({ k: 'lang' }); canvas.focus(); toast(t('lang_sent')); });
canvas.addEventListener('blur', () => { if (S.role === 'viewer') send({ t: 'ctrl', to: S.peer, op: 'release' }); });
$('#viewonly').addEventListener('change', () => { send({ t: 'ctrl', to: S.peer, op: 'release' }); });

/* ------------------------------------------------------------------ chat */
let unread = 0;
function addChat(text, mine) {
  if (!text) return;
  const li = document.createElement('li');
  li.textContent = text;
  if (mine) li.className = 'me';
  const log = $('#chat-log');
  log.append(li);
  while (log.children.length > 300) log.firstElementChild.remove(); // bounded history
  log.scrollTop = log.scrollHeight;
  if (!mine && ($('#side').hidden || $('#pane-chat').hidden)) { unread++; renderUnread(); }
}
function renderUnread() {
  const u = $('#unread');
  u.hidden = unread === 0; u.textContent = unread > 9 ? '9+' : String(unread);
}
$('#chat-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const input = $('#chat-input');
  const text = input.value.trim();
  if (!text || S.peer === null) return;
  send({ t: 'chat', to: S.peer, text });
  addChat(text, true);
  input.value = '';
});
function showSide(on) {
  $('#side').hidden = !on;
  $('#btn-side').setAttribute('aria-pressed', String(on));
  if (on) { unread = 0; renderUnread(); }
}
$('#btn-side').addEventListener('click', () => { showSide($('#side').hidden); if (!$('#side').hidden) selectTab('chat'); });
function selectTab(which) {
  for (const n of ['chat', 'files']) {
    $('#tab-' + n).setAttribute('aria-selected', String(n === which));
    $('#pane-' + n).hidden = n !== which;
  }
  if (which === 'chat') { unread = 0; renderUnread(); }
}
$('#tab-chat').addEventListener('click', () => selectTab('chat'));
$('#tab-files').addEventListener('click', () => selectTab('files'));

/* ------------------------------------------------------------------ file transfer */
// transfers: tid -> { tid, dir:'in'|'out', name, size, done, state, li, file?, savedPath?, queue? }
const transfers = new Map();
const newTid = () => new DataView(rand(4).buffer).getUint32(0) >>> 0;

function transferItem(tr) {
  const li = document.createElement('li');
  li.innerHTML = '<div class="name"></div><progress max="100" value="0"></progress><div class="row"><span class="st"></span><span class="act"></span></div>';
  li.querySelector('.name').textContent = `${tr.name} (${fmtSize(tr.size)})`;
  const list = $('#transfers');
  list.prepend(li);
  while (list.children.length > 40) list.lastElementChild.remove(); // bounded history
  tr.li = li;
}
function setTransferState(tr, stateKey, extra) {
  tr.state = stateKey;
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
}
function updateProgress(tr) { tr.li.querySelector('progress').value = tr.size ? (tr.done / tr.size) * 100 : 100; }

function filesAllowed() {
  if (!S.perms.files) { toast(t('files_disabled'), true); return false; }
  return true;
}
function offerFiles(fileList) {
  if (S.peer === null || !filesAllowed()) return;
  showSide(true); selectTab('files');
  for (const file of fileList) {
    if (file.size > MAX_FILE) { toast(`${file.name}: ${t('file_too_big')}`, true); continue; }
    const tr = { tid: newTid(), dir: 'out', name: file.name, size: file.size, done: 0, file, cancelled: false };
    transfers.set(tr.tid, tr);
    transferItem(tr);
    setTransferState(tr, 'file_waiting');
    send({ t: 'file', to: S.peer, op: 'offer', tid: tr.tid, name: file.name, size: file.size });
  }
}
$('#btn-sendfile').addEventListener('click', () => $('#file-input').click());
$('#file-input').addEventListener('change', (e) => { offerFiles([...e.target.files]); e.target.value = ''; });

// drag & drop onto the session view
let dragDepth = 0;
const stage = $('#stage');
window.addEventListener('dragenter', (e) => { if (S.role && e.dataTransfer?.types?.includes('Files')) { dragDepth++; $('#drop').hidden = false; e.preventDefault(); } });
window.addEventListener('dragover', (e) => { if (S.role) e.preventDefault(); });
window.addEventListener('dragleave', () => { if (S.role && --dragDepth <= 0) { dragDepth = 0; $('#drop').hidden = true; } });
window.addEventListener('drop', (e) => {
  e.preventDefault(); dragDepth = 0; $('#drop').hidden = true;
  if (S.role && e.dataTransfer?.files?.length) offerFiles([...e.dataTransfer.files]);
});

function onFileMsg(m) {
  const tid = Number(m.tid) >>> 0;
  if (m.op === 'offer') {
    if (!S.perms.files) return send({ t: 'file', to: S.peer, op: 'cancel', tid });
    const size = Number(m.size);
    const name = String(m.name ?? '').slice(0, 255);
    if (!name || !Number.isInteger(size) || size < 0 || size > MAX_FILE || transfers.has(tid)) return send({ t: 'file', to: S.peer, op: 'cancel', tid });
    const tr = { tid, dir: 'in', name, size, done: 0, queue: Promise.resolve() };
    transfers.set(tid, tr);
    transferItem(tr);
    setTransferState(tr, 'file_waiting', { offer: true });
    toast(`${fmtId(S.peer)} ${t('file_offer')}: ${name}`);
    if ($('#side').hidden || $('#pane-files').hidden) { showSide(true); selectTab('files'); }
    return;
  }
  const tr = transfers.get(tid);
  if (!tr) return;
  if (m.op === 'accept' && tr.dir === 'out') return streamFile(tr);
  if (m.op === 'ack' && tr.dir === 'out') { tr.acked = Math.max(tr.acked ?? 0, Number(m.done) || 0); return; }
  if (m.op === 'cancel') return cancelTransfer(tr, false);
  if (m.op === 'done' && tr.dir === 'in') return finishIncoming(tr);
}

async function acceptFile(tr) {
  try {
    tr.savedPath = await invoke('file_open_write', { id: tr.tid, name: tr.name, size: tr.size });
  } catch (e) { setTransferState(tr, 'file_failed'); return send({ t: 'file', to: S.peer, op: 'cancel', tid: tr.tid }); }
  tr.accepted = true;
  setTransferState(tr, 'file_receiving');
  send({ t: 'file', to: S.peer, op: 'accept', tid: tr.tid });
  if (tr.size === 0) { /* sender will send 'done' right away */ }
}
function onFileChunk(buf) {
  if (buf.byteLength < 9) return;
  const tid = new DataView(buf).getUint32(5) >>> 0;
  const tr = transfers.get(tid);
  if (!tr || tr.dir !== 'in' || !tr.accepted || tr.finished) return;
  const chunk = new Uint8Array(buf, 9);
  tr.queue = tr.queue.then(() => invoke('file_write_chunk', chunk, { headers: { 'x-id': String(tid) } }))
    .then(() => {
      tr.done += chunk.byteLength; updateProgress(tr);
      // acknowledge every ~512 KB: the sender keeps at most WINDOW bytes in flight,
      // so neither the relay nor this machine ever buffers a whole file in RAM
      if (!tr.finished && tr.done - (tr.ackedSent ?? 0) >= 512 * 1024) { tr.ackedSent = tr.done; send({ t: 'file', to: S.peer, op: 'ack', tid, done: tr.done }); }
    })
    .catch(() => { if (!tr.finished) { tr.finished = true; transfers.delete(tid); setTransferState(tr, 'file_failed'); send({ t: 'file', to: S.peer, op: 'cancel', tid }); } });
}
async function finishIncoming(tr) {
  if (!tr.accepted || tr.finished) return;
  await tr.queue;
  if (tr.finished) return;
  tr.finished = true;
  transfers.delete(tr.tid);
  const path = await invoke('file_close', { id: tr.tid, complete: tr.done === tr.size });
  if (path) { tr.done = tr.size; setTransferState(tr, 'file_saved', { path }); toast(`${tr.name}: ${t('file_saved')}`); }
  else setTransferState(tr, 'file_failed');
  tr.queue = null;
}

const WINDOW = 4 * 1024 * 1024; // max un-acknowledged bytes in flight
async function streamFile(tr) {
  setTransferState(tr, 'file_sending');
  tr.acked = 0;
  try {
    for (let off = 0; off < tr.size && !tr.cancelled; off += CHUNK) {
      while ((S.ws?.bufferedAmount > 1_000_000 || off - tr.acked > WINDOW) && !tr.cancelled) { await sleep(8); }
      if (tr.cancelled || S.peer === null) return;
      const data = new Uint8Array(await tr.file.slice(off, Math.min(off + CHUNK, tr.size)).arrayBuffer());
      const payload = new Uint8Array(4 + data.length);
      new DataView(payload.buffer).setUint32(0, tr.tid);
      payload.set(data, 4);
      if (tr.cancelled || S.peer === null) return;
      sendBin(2, payload);
      tr.done = off + data.length;
      updateProgress(tr);
    }
    if (tr.cancelled) return;
    send({ t: 'file', to: S.peer, op: 'done', tid: tr.tid });
    tr.done = tr.size; tr.finished = true;
    setTransferState(tr, 'file_done');
  } catch { setTransferState(tr, 'file_failed'); }
  transfers.delete(tr.tid);
  tr.file = null; // release the File reference
}

function cancelTransfer(tr, notify) {
  if (tr.finished && tr.state !== 'file_waiting') return;
  tr.cancelled = true; tr.finished = true;
  if (notify && S.peer !== null) send({ t: 'file', to: S.peer, op: 'cancel', tid: tr.tid });
  if (tr.dir === 'in' && tr.accepted) invoke('file_close', { id: tr.tid, complete: false }).catch(() => {});
  setTransferState(tr, 'file_canceled');
  transfers.delete(tr.tid);
  tr.file = null; tr.queue = null;
}
// A dropped link may have lost chunks: unfinished transfers are failed (and partial files removed).
function failLiveTransfers() {
  for (const tr of [...transfers.values()]) {
    if (tr.finished) continue;
    tr.cancelled = true; tr.finished = true;
    if (tr.dir === 'in' && tr.accepted) invoke('file_close', { id: tr.tid, complete: false }).catch(() => {});
    if (tr.li?.isConnected) setTransferState(tr, 'file_failed');
    tr.file = null; tr.queue = null;
  }
  transfers.clear();
}
const abortAllTransfers = failLiveTransfers;

/* ------------------------------------------------------------------ recent list */
function rememberRecent(id, name) {
  const list = store.get('recent', []).filter((r) => r.id !== id);
  list.unshift({ id, name, ts: Date.now() });
  store.set('recent', list.slice(0, 8));
  renderRecent();
}
function renderRecent() {
  const ul = $('#recent');
  const list = store.get('recent', []);
  if (!list.length) { const li = document.createElement('li'); li.className = 'empty'; li.textContent = t('no_recent'); ul.replaceChildren(li); return; }
  ul.replaceChildren(...list.map((r) => {
    const li = document.createElement('li');
    const b = document.createElement('button');
    b.type = 'button';
    const a = document.createElement('span'); a.dir = 'ltr'; a.textContent = fmtId(r.id);
    const n = document.createElement('span'); n.className = 'muted'; n.textContent = r.name || '';
    b.append(a, n);
    b.onclick = () => { $('#remote-id').value = fmtId(r.id); $('#remote-id').focus(); };
    li.append(b);
    return li;
  }));
}

/* ------------------------------------------------------------------ saved contacts (quick connect) */
const contacts = () => store.get('contacts', []);
function saveContact(id, name, pw) {
  const list = contacts().filter((c) => c.id !== id);
  list.unshift({ id, name: name || '', ...(pw ? { pw } : {}) });
  store.set('contacts', list.slice(0, 50));
  renderContacts();
}
function removeContact(id) { store.set('contacts', contacts().filter((c) => c.id !== id)); renderContacts(); }
function renderContacts() {
  const ul = $('#contacts');
  const list = contacts();
  if (!list.length) { const li = document.createElement('li'); li.className = 'empty'; li.textContent = t('no_contacts'); ul.replaceChildren(li); return; }
  ul.replaceChildren(...list.map((c) => {
    const li = document.createElement('li'); li.className = 'contact-row';
    const b = document.createElement('button');
    b.type = 'button'; b.title = t('contact_quick');
    const a = document.createElement('span'); a.dir = 'ltr'; a.textContent = fmtId(c.id);
    const n = document.createElement('span'); n.className = 'muted'; n.textContent = (c.pw ? '⚡ ' : '') + (c.name || '');
    b.append(a, n);
    b.onclick = () => { $('#remote-id').value = fmtId(c.id); startConnect(String(c.id), { pw: c.pw }); };
    const d = document.createElement('button');
    d.type = 'button'; d.className = 'contact-del'; d.textContent = '✕';
    d.title = t('contact_remove'); d.setAttribute('aria-label', t('contact_remove'));
    d.onclick = () => removeContact(c.id);
    li.append(b, d);
    return li;
  }));
}

/* ------------------------------------------------------------------ wiring */
$('#connect-form').addEventListener('submit', (e) => { e.preventDefault(); startConnect($('#remote-id').value); });
$('#remote-id').addEventListener('input', (e) => {
  const digits = e.target.value.replace(/\D/g, '').slice(0, 9);
  e.target.value = fmtId(digits);
});
$('#btn-newpw').addEventListener('click', () => { newPassword(); toast(t('new_password')); });
for (const b of document.querySelectorAll('[data-copy]')) {
  b.addEventListener('click', async () => {
    const v = $('#' + b.dataset.copy).textContent.replace(/\s/g, '');
    try { await navigator.clipboard.writeText(v); toast(t('copied')); } catch { /* ignore */ }
  });
}
$('#btn-end').addEventListener('click', () => endSession(t('ended')));
let full = false;
$('#btn-full').addEventListener('click', async () => { full = !full; try { await appWindow.setFullscreen(full); } catch { full = !full; } $('#btn-full').setAttribute('aria-pressed', String(full)); });

let lowMemInitial = false;
$('#btn-settings').addEventListener('click', async () => {
  try { lowMemInitial = await invoke('get_low_memory'); } catch { lowMemInitial = false; }
  $('#set-lowmem').checked = lowMemInitial;
  $('#set-server').value = S.server;
  $('#set-rotate').checked = S.rotate; $('#set-unattended').checked = S.unattended;
  $('#dlg-settings').showModal();
});
$('#dlg-settings').addEventListener('close', () => {
  const dlg = $('#dlg-settings');
  const rv = dlg.returnValue; dlg.returnValue = '';
  if (rv !== 'save') return;
  const server = $('#set-server').value.trim() || DEFAULT_SERVER;
  const changed = server !== S.server;
  S.server = server; store.set('server', server);
  S.rotate = $('#set-rotate').checked; store.set('rotate', S.rotate);
  S.unattended = $('#set-unattended').checked; store.set('unattended', S.unattended);
  if (changed) {
    if (S.role) endSession(t('ended'));
    S.reconnectDelay = 1000; connectWs();
  }
  const lowMem = $('#set-lowmem').checked;
  if (lowMem !== lowMemInitial) {
    invoke('set_low_memory', { on: lowMem }).then(() => {
      if (S.role) return toast(t('restart_later'));      // never restart in the middle of a session
      toast(t('restarting'));
      setTimeout(() => invoke('restart_app'), 900);
    }).catch(() => {});
  }
});

window.addEventListener('beforeunload', () => { if (S.peer !== null) send({ t: 'bye', to: S.peer, reason: 'closed' }); });

(async function init() {
  applyI18n();
  renderIdentity();
  try { S.deviceName = await invoke('device_name'); } catch { /* ignore */ }
  connectWs();
})();
