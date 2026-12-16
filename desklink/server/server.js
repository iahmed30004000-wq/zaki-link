// DeskLink signaling + relay server.
//
// Every client registers a 9-digit ID (+ a secret key that "owns" the ID).
// A viewer asks to connect to an ID; the host authenticates the viewer
// (challenge/response on the host side, the server never sees passwords) and
// the user on the host accepts. Only after the host sends `accept` does the
// server relay session traffic between the two peers.
//
// Stability
//   * An accepted session survives a dropped socket for GRACE_MS. The peer is
//     told `{t:'peer', state:'down'|'up'}`; the dropped client simply
//     re-registers with the same id+key and the session continues.
//   * Memory is bounded: video frames are dropped (never queued) when the
//     receiving socket is backed up, and the host is asked for a fresh frame
//     once the receiver drains. Pending handshakes expire.
//
// Wire format
//   text frames   : JSON  { t: <type>, to: <id>, ... }   -> forwarded with `from`
//   binary frames : [u32 BE peerId][u8 kind][payload]    -> peerId is rewritten
//                   to the sender's id before forwarding
//                   kind 1 = video frame (JPEG), 2 = file chunk, 3 = audio (Opus), 6 = voice chat (mic, Opus), 7 = piece of a big transfer,
//                   4 = clipboard image, 5 = video frame (H.264, flags byte bit0 = key frame)
//   user names    : a device may also claim a short user name (`register` { alias }) so people can type a name instead of the
//                   9 digits. The relay only maps name -> id (it still never sees a password); `{t:'lookup', alias}` answers
//                   `{t:'found', alias, id, online}` or `{t:'notfound', alias}`. Everything is optional: a client that never
//                   sends an alias works exactly as before.
//   rtc signaling : {t:'rtc', op:'offer'|'answer'|'ice'|'end', ...} is forwarded like any other
//                   text message once the session is active (size + rate limited here). The
//                   relay never looks inside: P2P (WebRTC data channels) is negotiated end to end.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { pipeline } from 'node:stream';
import { fileURLToPath } from 'node:url';
import { WebSocketServer } from 'ws';
import { createUpdateHandler } from './updates.js';

const PORT = Number(process.env.PORT || 8080);
const HOST = process.env.HOST || '0.0.0.0';
const DATA_DIR = process.env.DATA_DIR || path.join(path.dirname(fileURLToPath(import.meta.url)), 'data');
const KEYS_FILE = path.join(DATA_DIR, 'keys.json');
const ALIASES_FILE = path.join(DATA_DIR, 'aliases.json');
const MAX_PAYLOAD = 2 * 1024 * 1024;
const GRACE_MS = Number(process.env.GRACE_MS || 120_000);       // how long a dropped peer may come back
const PENDING_MS = Number(process.env.PENDING_MS || 120_000);   // handshake must finish within this
const MAX_VIDEO_BUFFER = 512 * 1024;                            // drop video when the viewer socket holds more than this
const DRAINED_BUFFER = 128 * 1024;                              // ...and ask for a fresh frame below this
const MAX_AUDIO_BUFFER = 256 * 1024;
const MAX_CLIENTS = Number(process.env.MAX_CLIENTS || 20_000);
const MAX_PENDING_PER_VIEWER = 5;
const MAX_ALIASES = Number(process.env.MAX_ALIASES || 50_000);   // user names kept at most (a full table answers `full`)
const MAX_LOOKUPS_PER_MIN = 20;                                 // user-name lookups per socket per minute
const MAX_RTC_BYTES = 16 * 1024;                                // an SDP/ICE signaling message is a few KB at most
const RTC_RATE = 60;                                            // rtc messages per session and sender per 10 s
const RTC_WINDOW_MS = 10_000;

// Optional STUN/TURN list pushed to clients in `registered` (env ICE_SERVERS = JSON array of RTCIceServer).
// Default: none, so nothing contacts a third party unless the operator configures it.
function parseIceServers(raw) {
  if (!raw) return [];
  try {
    const v = JSON.parse(raw);
    if (!Array.isArray(v)) return [];
    const out = [];
    for (const e of v.slice(0, 8)) {
      if (!e || typeof e !== 'object') continue;
      const urls = (Array.isArray(e.urls) ? e.urls : [e.urls]).filter((u) => typeof u === 'string' && /^(stun|stuns|turn|turns):[^\s]{1,200}$/i.test(u)).slice(0, 4);
      if (!urls.length) continue;
      const item = { urls };
      if (typeof e.username === 'string' && e.username.length <= 256) item.username = e.username;
      if (typeof e.credential === 'string' && e.credential.length <= 256) item.credential = e.credential;
      out.push(item);
    }
    return out;
  } catch { return []; }
}
const ICE_SERVERS = parseIceServers(process.env.ICE_SERVERS);

// Text message types a peer may send while a session is still pending.
const PENDING_FROM_VIEWER = new Set(['auth']);
const PENDING_FROM_HOST = new Set(['challenge', 'accept', 'reject']);

fs.mkdirSync(DATA_DIR, { recursive: true });
let keys = {};
try { keys = JSON.parse(fs.readFileSync(KEYS_FILE, 'utf8')); } catch { /* first run */ }
let saveTimer = null;
function saveKeys() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    fs.writeFile(KEYS_FILE, JSON.stringify(keys), () => {});
  }, 500);
}

// User names (aliases): name -> id, kept beside the keys. Only the device that owns the id (it proved the key) can claim one.
// A prototype-less object keyed by user-supplied names: «constructor» / «toString» must be ordinary names, not inherited properties.
const aliases = Object.create(null);
/** reverse map id -> name, so «what is this device's name?» is not a scan of every name */
const aliasById = new Map();
let aliasTimer = null;
// written to a temporary file and renamed, so a crash in the middle never leaves a half file
function writeAliases() {
  const tmp = ALIASES_FILE + '.tmp';
  fs.writeFile(tmp, JSON.stringify(aliases), (e) => { if (!e) fs.rename(tmp, ALIASES_FILE, () => {}); });
}
function saveAliases() {
  clearTimeout(aliasTimer);
  aliasTimer = setTimeout(writeAliases, 500);
}
// 3..24 letters (Latin, digits, Arabic), dots, dashes, underscores; at least one non-digit so a name can never be mistaken for an id
const ALIAS_RE = /^[a-z\u0621-\u064A][a-z0-9\u0621-\u064A._-]{2,23}$/;
function normalizeAlias(v) {
  if (typeof v !== 'string' || v.length > 100) return null;
  const a = v.trim().toLowerCase();
  return ALIAS_RE.test(a) && !/^\d+$/.test(a) ? a : null;
}
const aliasOf = (id) => aliasById.get(id) || null;
// two names that differ only in . _ - or in the hamza forms of alef look the same to a person: only the first one may exist
const skeleton = (a) => a.replace(/[._-]/g, '').replace(/[\u0623\u0625\u0622\u0671]/g, '\u0627');
const aliasBySkeleton = new Map();   // look-alike key -> id
try {
  for (const [a, id] of Object.entries(JSON.parse(fs.readFileSync(ALIASES_FILE, 'utf8')))) {
    if (typeof id === 'number' && Number.isInteger(id) && !aliasById.has(id) && normalizeAlias(a) === a) { aliases[a] = id; aliasById.set(id, a); aliasBySkeleton.set(skeleton(a), id); }
  }
} catch { /* first run */ }

/** claim / change / release the name of `id`; returns an error code or null */
function setAlias(id, raw) {
  if (raw === '' || raw === null) {
    const had = aliasOf(id);
    if (had) { delete aliases[had]; aliasById.delete(id); aliasBySkeleton.delete(skeleton(had)); saveAliases(); }
    return null;
  }
  const a = normalizeAlias(raw);
  if (!a) return 'bad';
  const holder = aliases[a];
  if (holder !== undefined && holder !== id) return 'taken';
  const lookalike = aliasBySkeleton.get(skeleton(a));
  if (lookalike !== undefined && lookalike !== id) return 'taken';
  const had = aliasOf(id);
  if (had === a) return null;
  if (had) { delete aliases[had]; aliasBySkeleton.delete(skeleton(had)); }
  if (!had && aliasById.size >= MAX_ALIASES) return 'full';
  aliases[a] = id;
  aliasById.set(id, a);
  aliasBySkeleton.set(skeleton(a), id);
  saveAliases();
  return null;
}

/** @type {Map<number, import('ws').WebSocket>} */
const online = new Map();
/** sessions: key "viewer>host" -> { viewer, host, active, down:Set<id>, timer, stale } */
const sessions = new Map();

const sKey = (viewer, host) => `${viewer}>${host}`;
function findSession(a, b) {
  return sessions.get(sKey(a, b)) || sessions.get(sKey(b, a)) || null;
}
function sessionsOf(id) {
  return [...sessions.values()].filter((s) => s.viewer === id || s.host === id);
}
function sendJson(ws, obj) {
  if (ws && ws.readyState === ws.OPEN) ws.send(JSON.stringify(obj));
}
function endSession(s, reason, notify = true) {
  clearTimeout(s.timer);
  sessions.delete(sKey(s.viewer, s.host));
  if (!notify) return;
  sendJson(online.get(s.viewer), { t: 'bye', from: s.host, reason });
  sendJson(online.get(s.host), { t: 'bye', from: s.viewer, reason });
}

// what this relay understands beyond the first version (shown by /health): the user-name lookup, the download page, the latest links
const RELAY_FEATURES = ['lookup', 'get', 'latest'];
const updateHandler = createUpdateHandler({ dataDir: DATA_DIR });

// ---- mobile viewer (PWA) served from /m/ -------------------------------------------------
// Only these exact names are ever served: no filesystem path is built from the URL,
// so traversal ("..", encoded slashes, backslashes) simply finds nothing and gets a 404.
const MOBILE_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), 'mobile');
const NOCACHE = 'no-cache';
const DAY = 'public, max-age=86400';
const MOBILE_FILES = new Map([
  ['index.html', ['text/html; charset=utf-8', NOCACHE]],
  ['mobile.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['proto.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['gestures.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['voice.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['i18n-ar.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['mobile.css', ['text/css; charset=utf-8', NOCACHE]],
  ['manifest.webmanifest', ['application/manifest+json; charset=utf-8', NOCACHE]],
  ['logo.svg', ['image/svg+xml', DAY]],
  ['icon-192.png', ['image/png', DAY]],
  ['icon-512.png', ['image/png', DAY]],
]);
// One tiny static handler per folder: exact names only, GET/HEAD, strict CSP on the page.
function staticHandler(prefix, dir, files) {
  return function handler(req, res) {
    const url = req.url || '';
    const q = url.indexOf('?');
    const p = q < 0 ? url : url.slice(0, q);
    if (p !== prefix && !p.startsWith(prefix + '/')) return false;
    if (req.method !== 'GET' && req.method !== 'HEAD') { res.writeHead(405, { allow: 'GET, HEAD' }); res.end(); return true; }
    if (p === prefix) { res.writeHead(302, { location: prefix + '/' }); res.end(); return true; }
    const name = p === prefix + '/' ? 'index.html' : p.slice(prefix.length + 1);
    const meta = files.get(name);
    if (!meta) { res.writeHead(404); res.end(); return true; }
    // connect-src 'self' alone is not honoured for ws:/wss: by every browser, so name the host too
    const host = /^[A-Za-z0-9.\-:\[\]]{1,255}$/.test(req.headers.host || '') ? req.headers.host : '';
    const csp = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self'"
      + (host ? ` ws://${host} wss://${host}` : '') + "; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
    const headers = {
      'content-type': meta[0], 'cache-control': meta[1], 'x-content-type-options': 'nosniff',
      'x-frame-options': 'DENY', 'referrer-policy': 'no-referrer',
    };
    if (name === 'index.html') headers['content-security-policy'] = csp;
    const file = path.join(dir, name);
    fs.stat(file, (err, st) => {
      if (err || !st.isFile()) { res.writeHead(404); res.end(); return; }
      headers['content-length'] = st.size;
      res.writeHead(200, headers);
      if (req.method === 'HEAD') { res.end(); return; }
      // pipeline destroys the read stream (closing its fd) when the client aborts or the read fails
      pipeline(fs.createReadStream(file), res, () => {});
    });
    return true;
  };
}
const mobileHandler = staticHandler('/m', MOBILE_DIR, MOBILE_FILES);

// ---- the phone app's download page, served from /get/ ------------------------------------
// Explains, in Arabic and with pictures, the system messages that appear when an app is installed
// outside the store (Play Protect) and how to allow its accessibility service. It only explains: it
// never tries to get around the protection.
const GET_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), 'get');
const GET_FILES = new Map([
  ['index.html', ['text/html; charset=utf-8', NOCACHE]],
  ['get.js', ['text/javascript; charset=utf-8', NOCACHE]],
  ['get.css', ['text/css; charset=utf-8', NOCACHE]],
  ['logo.svg', ['image/svg+xml', DAY]],
]);
const getHandler = staticHandler('/get', GET_DIR, GET_FILES);

// Stable "latest" links: /get/android.apk and /get/windows.exe send the person to whatever file the update feeds offer right now.
// Nothing is built from the URL: the target is read from the feed (android.json / latest.json) and checked against the file-name rule.
const LATEST_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,120}$/;
function latestTarget(which) {
  try {
    const dir = path.join(DATA_DIR, 'updates');
    // a feed is a few hundred bytes: refuse to parse anything big on the relay's event loop
    const read = (name) => {
      const file = path.join(dir, name);
      if (fs.statSync(file).size > 64 * 1024) throw new Error('feed too big');
      return JSON.parse(fs.readFileSync(file, 'utf8'));
    };
    if (which === 'android') {
      const f = read('android.json').file;
      return typeof f === 'string' && LATEST_NAME.test(f) && f.endsWith('.apk') ? f : null;
    }
    const u = read('latest.json').platforms?.['windows-x86_64']?.url;
    const f = typeof u === 'string' ? decodeURIComponent(new URL(u).pathname.split('/').pop() || '') : '';
    return LATEST_NAME.test(f) && f.endsWith('.exe') ? f : null;
  } catch { return null; }
}
const latestHandler = (req, res) => {
  const p = (req.url || '').split('?')[0];
  const which = p === '/get/android.apk' ? 'android' : p === '/get/windows.exe' ? 'windows' : null;
  if (!which) return false;
  // GET only: the update files answer GET and PUT, so a HEAD that followed the redirect would end in 404
  if (req.method !== 'GET') { res.writeHead(405, { allow: 'GET' }); res.end(); return true; }
  const f = latestTarget(which);
  if (!f || !fs.existsSync(path.join(DATA_DIR, 'updates', f))) { res.writeHead(404, { 'cache-control': 'no-store' }); res.end(); return true; }
  res.writeHead(302, { location: '/update/files/' + encodeURIComponent(f), 'cache-control': 'no-store' });
  res.end();
  return true;
};

const server = http.createServer((req, res) => {
  if (updateHandler(req, res)) return;
  if (req.url === '/health') {
    res.writeHead(200, { 'content-type': 'application/json' });
    // `features` lets a client (and a person looking at /health) tell an old relay from a new one without guessing; `commit` is what
    // Coolify builds from (SOURCE_COMMIT), when it says so.
    res.end(JSON.stringify({ ok: true, online: online.size, sessions: sessions.size, rssMB: Math.round(process.memoryUsage().rss / 1048576),
      features: RELAY_FEATURES, commit: /^[0-9a-f]{7,40}$/i.test(process.env.SOURCE_COMMIT || '') ? process.env.SOURCE_COMMIT.slice(0, 12) : null }));
    return;
  }
  if (mobileHandler(req, res)) return;
  if (latestHandler(req, res)) return;
  if (getHandler(req, res)) return;
  res.writeHead(404); res.end();
});
const wss = new WebSocketServer({ server, maxPayload: MAX_PAYLOAD, perMessageDeflate: false });

wss.on('connection', (ws) => {
  if (wss.clients.size > MAX_CLIENTS) { ws.close(1013, 'busy'); return; }
  ws.id = null;
  ws.isAlive = true;
  ws.connectTimes = [];
  ws.lookupTimes = [];
  ws.on('pong', () => { ws.isAlive = true; });

  ws.on('message', (data, isBinary) => {
    try {
      if (isBinary) handleBinary(ws, data);
      else handleText(ws, data.toString());
    } catch (e) {
      sendJson(ws, { t: 'error', code: 'bad_message' });
    }
  });
  ws.on('close', () => onClose(ws));
  ws.on('error', () => {});
});

function onClose(ws) {
  if (ws.id === null || online.get(ws.id) !== ws) return;
  const id = ws.id;
  online.delete(id);
  for (const s of sessionsOf(id)) {
    if (!s.active) { endSession(s, 'disconnected'); continue; }
    // accepted session: keep it alive for a grace period so the client can reconnect
    s.down.add(id);
    const otherId = s.viewer === id ? s.host : s.viewer;
    sendJson(online.get(otherId), { t: 'peer', from: id, state: 'down' });
    if (!s.timer) s.timer = setTimeout(() => endSession(s, 'timeout'), GRACE_MS);
  }
}

function handleText(ws, raw) {
  const m = JSON.parse(raw);
  if (typeof m !== 'object' || m === null || typeof m.t !== 'string') return;

  if (m.t === 'register') return register(ws, m);
  if (ws.id === null) return sendJson(ws, { t: 'error', code: 'not_registered' });
  if (m.t === 'ping') return sendJson(ws, { t: 'pong' });
  if (m.t === 'connect') return connect(ws, m);
  if (m.t === 'lookup') return lookup(ws, m);
  if (m.t === 'alias') return changeAlias(ws, m);

  const to = Number(m.to);
  if (!Number.isInteger(to)) return;
  const s = findSession(ws.id, to);
  if (!s) return sendJson(ws, { t: 'error', code: 'no_session', to });

  if (m.t === 'bye') return endSession(s, m.reason || 'closed');

  if (!s.active) {
    const isHost = s.host === ws.id;
    const allowed = isHost ? PENDING_FROM_HOST : PENDING_FROM_VIEWER;
    if (!allowed.has(m.t)) return sendJson(ws, { t: 'error', code: 'not_authorized', to });
    if (m.t === 'accept' && isHost) { s.active = true; clearTimeout(s.timer); s.timer = null; }
    if (m.t === 'reject' && isHost) {
      forward(ws, to, m);
      return endSession(s, 'rejected', false);
    }
  }
  if (m.t === 'rtc' && !rtcAllowed(ws, s, raw)) return;
  forward(ws, to, m);
}

// P2P signaling is small and rare: drop oversized messages and anything beyond a modest rate.
function rtcAllowed(ws, s, raw) {
  if (raw.length > MAX_RTC_BYTES) return false;
  const now = Date.now();
  const bucket = (s.rtcTimes ||= new Map());
  const list = (bucket.get(ws.id) || []).filter((x) => now - x < RTC_WINDOW_MS);
  if (list.length >= RTC_RATE) { bucket.set(ws.id, list); return false; }
  list.push(now);
  bucket.set(ws.id, list);
  return true;
}

function forward(ws, to, m) {
  const peer = online.get(to);
  if (!peer) return; // peer is reconnecting: drop, never queue
  const out = { ...m, from: ws.id };
  delete out.to;
  sendJson(peer, out);
}

function register(ws, m) {
  if (ws.id !== null) return;
  const id = Number(m.id);
  const key = typeof m.key === 'string' ? m.key : '';
  if (!Number.isInteger(id) || id < 100000000 || id > 999999999 || key.length < 16 || key.length > 128) {
    return sendJson(ws, { t: 'error', code: 'bad_register' });
  }
  if (keys[id] && keys[id] !== key) return sendJson(ws, { t: 'error', code: 'id_taken' });
  if (!keys[id]) { keys[id] = key; saveKeys(); }
  const old = online.get(id);
  if (old && old !== ws) {
    // The same client reconnecting while the old socket is still half-open:
    // hand the sessions over to the new socket instead of ending them.
    old.id = null;
    old.close(4000, 'replaced');
  }
  ws.id = id;
  online.set(id, ws);

  // a NEW app instance (not a reconnect): whatever an earlier one left open is dead - the new one knows nothing
  // about it, so the other side would watch a frozen picture for ever
  if (m.fresh === true) for (const s of sessionsOf(id)) endSession(s, 'restarted');

  const live = [];
  for (const s of sessionsOf(id)) {
    if (!s.active) continue;
    live.push(s.viewer === id ? s.host : s.viewer);
    if (s.down.delete(id)) {
      const otherId = s.viewer === id ? s.host : s.viewer;
      sendJson(online.get(otherId), { t: 'peer', from: id, state: 'up' });
      if (s.down.size === 0) { clearTimeout(s.timer); s.timer = null; }
    }
  }
  const reply = { t: 'registered', id, sessions: live };
  if (ICE_SERVERS.length) reply.ice = ICE_SERVERS;
  if (m.alias !== undefined) {
    const err = setAlias(id, m.alias);
    if (err) reply.alias_error = err;
  }
  const mine = aliasOf(id);
  if (mine) reply.alias = mine;
  sendJson(ws, reply);
}

// a registered device changes or releases its own user name later: {t:'alias', alias} -> {t:'alias', alias|null, error?}
function changeAlias(ws, m) {
  const now = Date.now();
  ws.lookupTimes = ws.lookupTimes.filter((x) => now - x < 60_000);
  if (ws.lookupTimes.length >= MAX_LOOKUPS_PER_MIN) return sendJson(ws, { t: 'error', code: 'rate_limited' });
  ws.lookupTimes.push(now);
  const err = setAlias(ws.id, m.alias);
  const reply = { t: 'alias', alias: aliasOf(ws.id) };
  if (err) reply.error = err;
  sendJson(ws, reply);
}

// «who is this user name?» - an answer only to a registered device, rate limited, and it says nothing a connect attempt would not.
function lookup(ws, m) {
  const now = Date.now();
  ws.lookupTimes = ws.lookupTimes.filter((x) => now - x < 60_000);
  if (ws.lookupTimes.length >= MAX_LOOKUPS_PER_MIN) return sendJson(ws, { t: 'error', code: 'rate_limited' });
  ws.lookupTimes.push(now);
  const a = normalizeAlias(m.alias);
  const id = a ? aliases[a] : undefined;
  if (id === undefined) return sendJson(ws, { t: 'notfound', alias: typeof m.alias === 'string' ? m.alias.slice(0, 40) : '' });
  sendJson(ws, { t: 'found', alias: a, id, online: online.has(id) });
}

function connect(ws, m) {
  const to = Number(m.to);
  const now = Date.now();
  ws.connectTimes = ws.connectTimes.filter((x) => now - x < 60_000);
  if (ws.connectTimes.length >= 10) return sendJson(ws, { t: 'error', code: 'rate_limited' });
  ws.connectTimes.push(now);

  if (!Number.isInteger(to) || to === ws.id) return sendJson(ws, { t: 'error', code: 'bad_target' });
  const host = online.get(to);
  if (!host) return sendJson(ws, { t: 'offline', to });
  const existing = findSession(ws.id, to);
  // the target is already connected TO the caller: "replacing" it would silently cut that session
  if (existing && existing.viewer !== ws.id) return sendJson(ws, { t: 'reject', from: to, reason: 'busy' });
  if (existing) endSession(existing, 'replaced', false);
  const pending = sessionsOf(ws.id).filter((s) => s.viewer === ws.id && !s.active);
  if (pending.length >= MAX_PENDING_PER_VIEWER) return sendJson(ws, { t: 'error', code: 'rate_limited' });

  const s = { viewer: ws.id, host: to, active: false, down: new Set(), timer: null, stale: false, waitKey: false, rtcTimes: null };
  s.timer = setTimeout(() => { if (!s.active) endSession(s, 'timeout'); }, PENDING_MS);
  sessions.set(sKey(ws.id, to), s);
  sendJson(host, { t: 'incoming', from: ws.id });
}

function handleBinary(ws, data) {
  if (ws.id === null || data.length < 6) return;
  const to = data.readUInt32BE(0);
  const s = findSession(ws.id, to);
  if (!s || !s.active) return;
  const peer = online.get(to);
  if (!peer || peer.readyState !== peer.OPEN) return;
  // Video is lossy by design: if the viewer can't keep up, drop instead of queueing.
  if (data[4] === 1 && peer.bufferedAmount > MAX_VIDEO_BUFFER) { s.stale = true; return; }
  // H.264 (kind 5) is lossy too, but a dropped P-frame corrupts the picture until the next key
  // frame: after any drop, skip everything that is not a key frame (flags bit0) and ask for an IDR
  // through the same stale -> ctrl refresh path JPEG uses.
  if (data[4] === 5) {
    if (data.length < 10) return;
    const key = (data[5] & 1) === 1;
    if (peer.bufferedAmount > MAX_VIDEO_BUFFER) { s.stale = true; s.waitKey = true; return; }
    if (s.waitKey && !key) { s.stale = true; return; }   // re-arm: if the single refresh was lost the 250 ms timer asks again
    if (key) s.waitKey = false;
  }
  // Audio is real-time too: a backed-up viewer skips sound instead of hearing it seconds late.
  // Voice chat (kind 6, mic Opus) is real-time as well, and only flows over the relay.
  if ((data[4] === 3 || data[4] === 6) && peer.bufferedAmount > MAX_AUDIO_BUFFER) return;
  data.writeUInt32BE(ws.id, 0);
  peer.send(data, { binary: true });
}

// Once a backed-up viewer has drained, ask the host for one fresh frame so a
// static screen doesn't stay stuck on an old picture.
setInterval(() => {
  for (const s of sessions.values()) {
    if (!s.stale) continue;
    const viewer = online.get(s.viewer);
    if (!viewer) { s.stale = false; continue; }
    if (viewer.bufferedAmount < DRAINED_BUFFER) {
      s.stale = false;
      sendJson(online.get(s.host), { t: 'ctrl', from: s.viewer, op: 'refresh' });
    }
  }
}, 250).unref();

setInterval(() => {
  for (const ws of wss.clients) {
    if (!ws.isAlive) { ws.terminate(); continue; }
    ws.isAlive = false;
    ws.ping();
  }
}, 20_000).unref();

server.listen(PORT, HOST, () => {
  console.log(`Zaki Link server listening on ${HOST}:${PORT}`);
});

// Graceful shutdown (Docker/Coolify send SIGTERM on every redeploy): persist the
// id->key table immediately (the debounced save could be lost), tell clients to
// reconnect, then exit. Clients reconnect on their own.
function shutdown(code = 0) {
  clearTimeout(saveTimer);
  clearTimeout(aliasTimer);
  try { fs.writeFileSync(KEYS_FILE, JSON.stringify(keys)); } catch { /* read-only volume etc. */ }
  try { fs.writeFileSync(ALIASES_FILE, JSON.stringify(aliases)); } catch { /* read-only volume etc. */ }
  for (const ws of wss.clients) { try { ws.close(1001, 'server restarting'); } catch { /* ignore */ } }
  server.close(() => process.exit(code));
  setTimeout(() => process.exit(code), 3000).unref();
}
process.on('SIGTERM', () => shutdown(0));
process.on('SIGINT', () => shutdown(0));

export { server, wss, shutdown };
