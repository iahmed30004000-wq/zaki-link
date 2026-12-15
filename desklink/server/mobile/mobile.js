'use strict';
// Zaki Link mobile viewer: one session, one canvas. Speaks the unchanged relay protocol
// (JSON text frames + binary video frames) exactly like the desktop viewer in app/ui/app.js.
// Everything that comes from the other side is rendered with textContent, never innerHTML.
(() => {
  const P = window.ZProto, G = window.ZGesture, I = window.I18N_AR;
  const $ = (s) => document.querySelector(s);
  const t = (k, v) => { let s = I[k] ?? k; if (v) for (const [a, b] of Object.entries(v)) s = s.split('{' + a + '}').join(String(b)); return s; };
  const fmtId = (n) => String(n).replace(/(\d{3})(?=\d)/g, '$1 ');
  const rand = (n) => crypto.getRandomValues(new Uint8Array(n));
  const hex = (u8) => [...u8].map((b) => b.toString(16).padStart(2, '0')).join('');

  // browser storage is only a convenience: it can be blocked, so every access is guarded
  const store = {
    get(k) { try { return localStorage.getItem('dl.' + k); } catch { return null; } },
    set(k, v) { try { localStorage.setItem('dl.' + k, v); } catch { /* ignore */ } },
  };
  const sstore = {
    get(k) { try { return sessionStorage.getItem('dl.' + k); } catch { return null; } },
    set(k, v) { try { sessionStorage.setItem('dl.' + k, v); } catch { /* ignore */ } },
    del(k) { try { sessionStorage.removeItem('dl.' + k); } catch { /* ignore */ } },
  };

  function applyI18n() {
    for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
    for (const el of document.querySelectorAll('[data-i18n-label]')) { el.setAttribute('aria-label', t(el.dataset.i18nLabel)); el.title = t(el.dataset.i18nLabel); }
    for (const el of document.querySelectorAll('[data-i18n-ph]')) el.placeholder = t(el.dataset.i18nPh);
  }
  applyI18n();

  function toast(msg, isErr = false, ms) {
    const el = document.createElement('div');
    el.className = 'toast' + (isErr ? ' err' : '');
    el.textContent = msg;
    $('#toasts').append(el);
    while ($('#toasts').children.length > 4) $('#toasts').firstChild.remove();
    setTimeout(() => el.remove(), ms || (isErr ? 5000 : 2500));
  }
  const showErr = (msg) => { const e = $('#err'); e.textContent = msg; e.hidden = !msg; };

  // The handshake needs WebCrypto (https / localhost only): there is no weaker fallback on purpose.
  if (!window.isSecureContext || !window.crypto || !window.crypto.subtle) {
    const b = $('#insecure'); b.textContent = t('insecure'); b.hidden = false;
    $('#btn-connect').disabled = true;
    return;
  }

  /* ------------------------------------------------------------------ state */
  // The identity (relay id + key) lives in sessionStorage, i.e. PER TAB: two tabs / the installed PWA next to a tab
  // must not share one id, or the relay's register() would make them kick each other off. A reload of the same tab
  // keeps sessionStorage, so the session resume still works; a new tab gets a fresh random identity.
  function loadIdentity() {
    let id = Number(sstore.get('id'));
    let key = sstore.get('key');
    if (!(Number.isInteger(id) && id >= 100000000 && id <= 999999999)) id = randomId();
    if (!(typeof key === 'string' && /^[0-9a-f]{32}$/.test(key))) key = hex(rand(16));
    sstore.set('id', String(id)); sstore.set('key', key);
    return { id, key };
  }
  function randomId() {
    for (;;) { const n = new DataView(rand(4).buffer).getUint32(0); if (n < 4294000000) return 100000000 + (n % 900000000); }
  }
  const me = loadIdentity();
  const S = {
    id: me.id, key: me.key, ws: null, wsState: 'wait', online: false,
    reconnectTimer: null, reconnectDelay: 1000, pingTimer: null, lastPong: 0, downTimer: null, linkDown: false,
    pending: null,           // {to, pw, nonce, timer}   pw lives in memory only and is dropped once the MAC is sent
    sess: null,              // the one open session
    lastMM: null, lastClip: '', wake: null,
    mods: new Set(), heldKeys: new Set(),
  };
  const BG_FPS = 2;
  const wsUrl = () => (location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host;

  /* ------------------------------------------------------------------ network */
  function send(obj) { if (S.ws && S.ws.readyState === WebSocket.OPEN) S.ws.send(JSON.stringify(obj)); }

  function connectWs() {
    clearTimeout(S.reconnectTimer);
    if (S.ws) { S.ws.onclose = null; try { S.ws.close(); } catch { /* ignore */ } }
    setWsState('wait');
    let ws;
    try { ws = new WebSocket(wsUrl()); } catch { setWsState('off'); scheduleReconnect(); return; }
    ws.binaryType = 'arraybuffer';
    S.ws = ws;
    ws.onopen = () => send({ t: 'register', id: S.id, key: S.key });
    ws.onmessage = (ev) => {
      if (typeof ev.data === 'string') { try { onText(JSON.parse(ev.data)); } catch (e) { console.error(e); } }
      else onBinary(ev.data);
    };
    ws.onclose = () => {
      clearInterval(S.pingTimer);
      setWsState('off');
      if (S.pending) failPending(t('err_not_connected'));        // a half-done handshake dies with the socket
      if (S.sess) onLinkDown();                                    // an accepted session is kept by the relay for ~2 minutes
      scheduleReconnect();
    };
    ws.onerror = () => {};
  }
  function scheduleReconnect() {
    clearTimeout(S.reconnectTimer);
    S.reconnectTimer = setTimeout(connectWs, S.reconnectDelay + Math.random() * 300);
    S.reconnectDelay = Math.min(S.reconnectDelay * 1.6, S.sess ? 3000 : 15000);
  }
  function reconnectNow() {
    if (S.ws && (S.ws.readyState === WebSocket.OPEN || S.ws.readyState === WebSocket.CONNECTING)) return;
    clearTimeout(S.reconnectTimer);
    S.reconnectDelay = 1000;
    connectWs();
  }
  function startPing() {
    clearInterval(S.pingTimer);
    S.lastPong = Date.now();
    S.pingTimer = setInterval(() => {
      if (Date.now() - S.lastPong > 60000) { try { S.ws.close(); } catch { /* ignore */ } return; }   // half-open socket: force a reconnect
      send({ t: 'ping' });
    }, 20000);
  }
  // after the phone slept the socket may be dead without anybody telling us: probe it
  function probeLink() {
    if (!S.ws || S.ws.readyState !== WebSocket.OPEN) return;
    const sentAt = Date.now();
    send({ t: 'ping' });
    setTimeout(() => { if (S.lastPong < sentAt && S.ws && S.ws.readyState === WebSocket.OPEN) { try { S.ws.close(); } catch { /* ignore */ } } }, 4000);
  }
  function setWsState(s) {
    S.wsState = s; S.online = s === 'on';
    $('#conn').dataset.state = s;
    $('#conn-text').textContent = t(s === 'on' ? 'server_on' : s === 'wait' ? 'server_wait' : 'server_off');
  }

  function onText(m) {
    switch (m.t) {
      case 'registered': onRegistered(m); break;
      case 'pong': S.lastPong = Date.now(); break;
      case 'peer': onPeer(m); break;
      case 'error': onServerError(m); break;
      case 'offline': failPending(t('err_offline')); break;
      case 'found': onFound(m); break;
      case 'notfound': onNotFound(m); break;
      case 'challenge': onChallenge(m); break;
      case 'accept': onAccept(m); break;
      case 'reject': if (S.pending && m.from === S.pending.to && !retryUpdating(S.pending, m.reason)) failPending(t(P.rejectKey(m.reason)), false); break;
      case 'bye': onBye(m); break;
      case 'aq': if (S.sess && m.from === S.sess.id) toast(t(m.on === true ? 'aq_on' : 'aq_off')); break;   // the host lowered / restored the picture for a slow line
      case 'desk': onDesk(m); break;
      case 'chat': onChat(m); break;
      case 'clip': onClip(m); break;
      case 'voice': onVoiceMsg(m); break;
      case 'file': if (m.op === 'offer' && S.sess && m.from === S.sess.id) { send({ t: 'file', to: m.from, op: 'cancel', tid: Number(m.tid) >>> 0 }); toast(t('file_declined')); } break;
      default: break;   // hello / roster / cursors / audio / ctrl: nothing to do on the phone
    }
  }
  function onBinary(buf) {
    if (buf.byteLength < 6 || !S.sess) return;
    const u8 = new Uint8Array(buf);
    if (new DataView(buf).getUint32(0) !== S.sess.id) return;
    // pictures are acknowledged on arrival: the host only keeps a few on their way, so a slow line never piles up lag
    if (u8[4] === 1) { send({ t: 'ctrl', to: S.sess.id, op: 'fa', l: buf.byteLength }); onVideo(buf); }   // kinds 2 (file), 3 (audio), 4 (clipboard image) are not supported here
    else if (u8[4] === 6 && V.eng && V.call?.active) V.eng.onPacket(vsess(), buf);   // voice chat
  }

  function onRegistered(m) {
    S.reconnectDelay = 1000; setWsState('on'); startPing();
    const live = Array.isArray(m.sessions) ? m.sessions.map(Number) : [];
    if (S.sess) {
      if (!live.includes(S.sess.id)) return endSession(t('ended_timeout'), { notify: false });
      onLinkRestored();
    } else if (!S.pending) tryResume(live);
  }
  function onServerError(m) {
    if (m.code === 'id_taken') {
      S.id = randomId(); S.key = hex(rand(16)); sstore.set('id', String(S.id)); sstore.set('key', S.key);
      send({ t: 'register', id: S.id, key: S.key });
    } else if (m.code === 'rate_limited') failPending(t('err_rate'));
    else if (m.code === 'no_session') {
      if (S.sess && Number(m.to) === S.sess.id) endSession(t('ended_lost'), { notify: false });
      else if (S.pending && Number(m.to) === S.pending.to) failPending(t('err_timeout'), false);
    }
  }

  /* ------------------------------------------------------------------ connect / handshake */
  $('#in-id').addEventListener('paste', (e) => {
    // «name password» pasted in one go: the password goes to its own (hidden) box, only the name stays in view
    const c = P.parseTarget((e.clipboardData && e.clipboardData.getData('text')) || '');
    if (!c || c.kind !== 'creds') return;
    e.preventDefault();
    $('#in-id').value = c.byId ? String(c.target).replace(/(\d{3})(?=\d)/g, '$1 ') : c.target;
    $('#in-pw').value = c.password;
  });
  $('#in-id').addEventListener('input', (e) => {
    // a number is shown in groups of three; a user name (or a pasted name + password) is left as typed
    const v = e.target.value;
    const c = P.parseTarget(v);
    if (c && c.kind === 'creds' && /اسم المستخدم|كلمة السر/.test(v)) {   // «copy» button text pasted: fill both boxes
      e.target.value = c.byId ? String(c.target).replace(/(\d{3})(?=\d)/g, '$1 ') : c.target;
      $('#in-pw').value = c.password;
      return;
    }
    if (/^[\d\s]*$/.test(v)) e.target.value = v.replace(/\D/g, '').slice(0, 9).replace(/(\d{3})(?=\d)/g, '$1 ');
  });
  $('#form').addEventListener('submit', (e) => { e.preventDefault(); startConnect(); });
  function setConnecting(on, label) {
    const b = $('#btn-connect');
    b.disabled = on; b.textContent = label || t(on ? 'connecting' : 'connect');
  }
  const lookups = new Map();   // user name -> { pw, timer } waiting for the relay's answer
  function startConnect() {
    showErr('');
    const raw = $('#in-id').value;
    const target = P.parseTarget(raw);
    if (!target) return showErr(t(/^[\d\s]*$/.test(raw) ? 'err_invalid_id' : 'err_invalid_target'));
    const pw = P.normPw(target.kind === 'creds' ? target.password : $('#in-pw').value);
    if (!pw) return showErr(t('err_no_password'));
    if (!S.online) return showErr(t('err_not_connected'));
    if (S.pending || S.sess) return;
    if (target.kind === 'alias' || (target.kind === 'creds' && !target.byId)) {
      const alias = target.kind === 'alias' ? target.alias : target.target;
      if (lookups.has(alias)) return;
      lookups.set(alias, { pw, timer: setTimeout(() => { lookups.delete(alias); setConnecting(false); showErr(t('err_timeout')); }, 8000) });
      setConnecting(true);
      return send({ t: 'lookup', alias });
    }
    connectTo(target.kind === 'id' ? target.id : target.target, pw);
  }
  function connectTo(id, pw) {
    if (id === S.id) return showErr(t('err_self'));
    S.pending = { to: id, pw, nonce: null, timer: setTimeout(() => failPending(t('err_timeout')), 90000) };
    setConnecting(true);
    send({ t: 'connect', to: id });
  }
  function onFound(m) {
    const w = lookups.get(m.alias); if (!w) return;
    clearTimeout(w.timer); lookups.delete(m.alias);
    if (!Number.isInteger(m.id) || m.id < 100000000 || m.id > 999999999) { setConnecting(false); return showErr(t('err_unknown_user')); }
    if (!m.online) { setConnecting(false); return showErr(t('err_offline')); }
    if (S.pending || S.sess) { setConnecting(false); return; }
    connectTo(Number(m.id), w.pw);
  }
  function onNotFound(m) {
    const key = typeof m.alias === 'string' ? m.alias.trim().toLowerCase() : '';
    const w = lookups.get(key); if (!w) return;
    clearTimeout(w.timer); lookups.delete(key);
    setConnecting(false);
    showErr(t('err_unknown_user'));
  }
  // the host is installing an update: stay in "connecting", say so, and ask again in a few seconds (the password is already here)
  function retryUpdating(p, reason) {
    p.updTries = p.updTries || 0;
    if (!P.shouldRetryUpdate(reason, p.updTries)) return false;
    p.updTries++;
    clearTimeout(p.timer);
    p.nonce = null;
    showErr(t('err_updating_wait'));
    p.timer = setTimeout(() => {
      if (S.pending !== p) return;
      p.timer = setTimeout(() => failPending(t('err_timeout')), 90000);
      if (S.online) send({ t: 'connect', to: p.to }); else retryUpdating(p, 'updating') || failPending(t('err_not_connected'));
    }, P.UPDATE_RETRY_MS);
    return true;
  }
  function failPending(msg, notifyPeer = true) {
    if (!S.pending) return;
    clearTimeout(S.pending.timer);
    const to = S.pending.to;
    S.pending = null;
    setConnecting(false);
    if (notifyPeer) send({ t: 'bye', to, reason: 'cancel' });
    showErr(msg);
  }
  async function onChallenge(m) {
    const pend = S.pending;
    if (!pend || m.from !== pend.to || pend.nonce || typeof m.nonce !== 'string') return;
    pend.nonce = m.nonce;
    try {
      const mac = await P.hmacHex(pend.pw, m.nonce);
      if (S.pending !== pend) return;
      pend.pw = null;                    // the password is never kept
      $('#in-pw').value = '';
      send({ t: 'auth', to: pend.to, mac });
      setConnecting(true, t('waiting_accept'));
    } catch { failPending(t('err_rejected')); }
  }
  function onAccept(m) {
    const pend = S.pending;
    if (!pend || m.from !== pend.to) return;
    clearTimeout(pend.timer);
    S.pending = null;
    setConnecting(false);
    send({ t: 'hello', to: m.from, name: t('device_name'), caps: { fa: true, aq: true } });
    startSession(m.from, P.parseAccept(m), false);
  }
  function onBye(m) {
    if (S.pending && m.from === S.pending.to) return failPending(t('err_rejected'), false);
    if (S.sess && m.from === S.sess.id) {
      endSession(m.reason === 'restarted' ? t('ended_restarted') : m.reason === 'replaced' ? t('ended_replaced') : m.reason === 'timeout' ? t('ended_timeout') : t('ended_peer'), { notify: false });
    }
  }

  /* ------------------------------------------------------------------ session */
  const stage = $('#stage'), cv = $('#cv'), ctx = cv.getContext('2d', { alpha: false });
  const kb = $('#kb');

  function startSession(id, info, resumed) {
    S.sess = { id, perms: info.perms, screens: info.screens, name: info.name,
      quality: info.quality === 'balanced' ? 'balanced' : 'speed', peerDown: false, latest: null, decoding: false, frames: 0 };
    S.linkDown = false; S.lastMM = null;
    saveSess();
    $('#connect').hidden = true; $('#session').hidden = false;
    $('#wait').hidden = false;
    $('#chat-list').textContent = ''; $('#clip-in').hidden = true;
    S.lastClip = '';
    showPanel(null);
    g.setMode(store.get('mode') || (window.innerWidth >= 768 ? 'direct' : 'trackpad'));
    g.resetView(); g.setCursor(0.5, 0.5);
    renderBar(); renderNote(); layout();
    lockScreen();
    sendCfg(); send({ t: 'ctrl', to: id, op: 'refresh' });
    if (!resumed) toast(info.name || fmtId(id));
  }
  function saveSess() {
    const s = S.sess;
    if (s) sstore.set('sess', JSON.stringify({ id: s.id, perms: s.perms, screens: s.screens, name: s.name, quality: s.quality }));
  }
  // the browser may reload / discard the page while the phone is in the background: the relay still has the session
  function tryResume(live) {
    let o = null;
    try { o = JSON.parse(sstore.get('sess') || 'null'); } catch { o = null; }
    if (!o || !live.includes(Number(o.id))) { if (o) sstore.del('sess'); return; }
    const info = P.parseAccept({ perms: o.perms, screens: o.screens, name: o.name });
    info.quality = o.quality;
    startSession(Number(o.id), info, true);
  }
  function endSession(msg, opts = {}) {
    const s = S.sess;
    if (!s) return;
    if (opts.notify !== false) { releaseAll(true); send({ t: 'bye', to: s.id, reason: 'closed' }); }
    else { S.sess = null; releaseAll(false); }          // the peer is gone: nothing to tell it
    S.sess = null; S.linkDown = false;
    clearTimeout(S.downTimer);
    sstore.del('sess');
    voiceReset();
    unlockScreen();
    kb.blur();
    try { if (document.fullscreenElement) document.exitFullscreen(); } catch { /* ignore */ }
    $('#session').hidden = true; $('#connect').hidden = false;
    setConnecting(false);
    if (opts.toast) { showErr(''); if (msg) toast(msg); }     // the user ended it themselves: not an error
    else showErr(msg || '');
  }
  function sendCfg(fps) {
    const s = S.sess; if (!s) return;
    const q = P.PRESETS[s.quality];
    // no `monitor` field on purpose: the host keeps ONE capture monitor shared by every viewer (last writer wins),
    // and the phone has no monitor picker, so it must never move it
    send({ t: 'ctrl', to: s.id, op: 'cfg', fps: fps ?? q.fps, quality: q.quality, scale: q.scale });
  }

  /* ---- link state ---- */
  function onLinkDown() {
    if (S.linkDown || !S.sess) return;
    S.linkDown = true;
    renderNote();
    clearTimeout(S.downTimer);
    S.downTimer = setTimeout(() => endSession(t('err_conn_lost'), { notify: false }), 125000);
  }
  function onLinkRestored() {
    clearTimeout(S.downTimer);
    if (!S.linkDown) return;
    S.linkDown = false;
    renderNote(); toast(t('link_back'));
    if (!document.hidden) { sendCfg(); send({ t: 'ctrl', to: S.sess.id, op: 'refresh' }); }
    else sendCfg(BG_FPS);
  }
  function onPeer(m) {
    if (!S.sess || m.from !== S.sess.id) return;
    const down = m.state === 'down';
    if (down === S.sess.peerDown) return;
    S.sess.peerDown = down;
    if (down) V.call?.stop();   // a peer that reconnects starts with voice off: never leave our mic open towards nobody
    renderNote();
    if (!down) { sendCfg(document.hidden ? BG_FPS : undefined); if (!document.hidden) send({ t: 'ctrl', to: S.sess.id, op: 'refresh' }); }
  }
  function renderNote() {
    const n = $('#note'), s = S.sess;
    const msg = !s ? '' : S.linkDown ? t('link_down') : s.peerDown ? t('peer_down') : s.protectedDesk ? t('desk_protected') : !s.perms.control ? t('view_only_note') : '';
    n.hidden = !msg; n.textContent = msg;
    cv.classList.toggle('protected', !!(s && s.protectedDesk));   // never show a stale picture behind the notice
  }
  // The host is on its lock screen / UAC prompt. This client never holds the secure-desktop grant, so
  // it receives no pixels of it: say so instead of leaving a frozen picture.
  function onDesk(m) {
    const s = S.sess;
    if (!s || m.from !== s.id) return;
    const st = String(m.state);
    if (st === 'secure' || st === 'protected') s.protectedDesk = true;
    else if (st === 'user' || st === 'helper_down') s.protectedDesk = false;
    else return;
    renderNote();
  }

  /* ------------------------------------------------------------------ video */
  let warnedFrame = false;
  function onVideo(buf) {
    const s = S.sess;
    if (!s || document.hidden) return;          // nobody is looking: do not decode
    s.latest = buf;                              // latest wins: older undecoded frames are dropped
    if (!s.decoding) pump(s);
  }
  async function pump(s) {
    s.decoding = true;
    try {
      while (s.latest) {
        const buf = s.latest; s.latest = null;
        const u8 = new Uint8Array(buf);
        if (!P.frameSizeOk(P.jpegSize(u8, 5))) { if (!warnedFrame) { warnedFrame = true; toast(t('err_frame'), true); } continue; }
        let bmp;
        try { bmp = await createImageBitmap(new Blob([u8.subarray(5)], { type: 'image/jpeg' })); } catch { continue; }
        if (S.sess !== s) { bmp.close(); break; }
        let changed = false;
        if (cv.width !== bmp.width || cv.height !== bmp.height) { cv.width = bmp.width; cv.height = bmp.height; changed = true; }
        ctx.drawImage(bmp, 0, 0);
        bmp.close();
        s.frames++;
        if (!$('#wait').hidden) { $('#wait').hidden = true; changed = true; }
        if (changed) layout();
      }
    } finally { s.decoding = false; }
  }

  /* ------------------------------------------------------------------ layout + local zoom */
  let fit = { left: 0, top: 0, width: 1, height: 1 };
  let box = { left: 0, top: 0, width: 1, height: 1 };
  function layout() {
    if ($('#session').hidden) return;
    const r = stage.getBoundingClientRect();
    if (!r.width || !r.height || !cv.width || !cv.height) return;
    box = { left: r.left, top: r.top, width: r.width, height: r.height };
    const k = Math.min(r.width / cv.width, r.height / cv.height);
    const w = cv.width * k, h = cv.height * k;
    fit = { left: r.left + (r.width - w) / 2, top: r.top + (r.height - h) / 2, width: w, height: h };
    cv.style.width = w + 'px'; cv.style.height = h + 'px';
    cv.style.left = (fit.left - r.left) + 'px'; cv.style.top = (fit.top - r.top) + 'px';
    const v = g.view; g.setView(v.scale, v.tx, v.ty);   // re-clamp for the new size
    applyView();
  }
  function applyView() {
    const v = g.view;
    cv.style.transform = `translate(${v.tx}px, ${v.ty}px) scale(${v.scale})`;
    $('#b-zoom').hidden = v.scale <= 1.001;
    placePtr();
  }
  function placePtr() {
    const p = $('#ptr');
    const show = !!S.sess && S.sess.perms.control && g.mode === 'trackpad';
    p.hidden = !show;
    if (!show) return;
    const r = g.drawn(), c = g.cursor;
    p.style.transform = `translate(${r.left - box.left + c.x * r.width}px, ${r.top - box.top + c.y * r.height}px)`;
  }
  if (window.ResizeObserver) new ResizeObserver(() => layout()).observe(stage);
  window.addEventListener('resize', layout);
  if (window.visualViewport) window.visualViewport.addEventListener('resize', layout);

  /* ------------------------------------------------------------------ touch -> mouse */
  const canControl = () => !!S.sess && S.sess.perms.control;
  const sendIn = (o) => { if (canControl()) send({ t: 'input', to: S.sess.id, ...o }); };
  let pendingMove = null, pendingWheel = null, raf = 0;
  function flushMotion() {
    raf = 0;
    if (pendingMove) { S.lastMM = pendingMove; sendIn({ k: 'mm', ...pendingMove }); pendingMove = null; }
    if (pendingWheel) {
      let { dx, dy } = pendingWheel; pendingWheel = null;
      for (let i = 0; i < 4 && (dx || dy); i++) {           // the host clamps each message to +-2400
        const cx = Math.max(-2400, Math.min(2400, dx)), cy = Math.max(-2400, Math.min(2400, dy));
        sendIn({ k: 'wh', dx: cx, dy: cy }); dx -= cx; dy -= cy;
      }
    }
  }
  const schedule = () => { if (!raf) raf = requestAnimationFrame(flushMotion); };

  function onGesture(e) {
    if (e.type === 'view') return applyView();
    if (!canControl()) return;
    switch (e.type) {
      case 'move': pendingMove = { x: e.x, y: e.y }; placePtr(); schedule(); break;
      case 'down': flushMotion(); sendIn({ k: 'md', b: e.b }); break;
      case 'up': flushMotion(); sendIn({ k: 'mu', b: e.b }); break;
      case 'wheel': pendingWheel = { dx: (pendingWheel?.dx || 0) + e.dx, dy: (pendingWheel?.dy || 0) + e.dy }; schedule(); break;
      case 'release': flushMotion(); if (S.sess) send({ t: 'ctrl', to: S.sess.id, op: 'release' }); break;
      default: break;
    }
  }
  const g = G.create({ emit: onGesture, base: () => fit, viewport: () => box });

  let longTimer = null;
  const clearLong = () => { clearTimeout(longTimer); longTimer = null; };
  stage.addEventListener('pointerdown', (e) => {
    if (!S.sess || (e.pointerType === 'mouse' && e.button !== 0)) return;
    e.preventDefault();
    try { stage.setPointerCapture(e.pointerId); } catch { /* ignore */ }
    g.pointerDown(e.pointerId, e.clientX, e.clientY, performance.now());
    if (!longTimer) longTimer = setTimeout(() => { longTimer = null; g.tick(performance.now()); }, G.DEFAULTS.longMs + 20);
  });
  stage.addEventListener('pointermove', (e) => { if (S.sess) { e.preventDefault(); g.pointerMove(e.pointerId, e.clientX, e.clientY, performance.now()); } });
  const up = (e) => { clearLong(); if (S.sess) g.pointerUp(e.pointerId, e.clientX, e.clientY, performance.now()); };
  stage.addEventListener('pointerup', up);
  stage.addEventListener('pointercancel', () => { clearLong(); g.cancel(); });
  stage.addEventListener('mousedown', (e) => e.preventDefault());      // tapping the picture must not close the on-screen keyboard
  stage.addEventListener('contextmenu', (e) => e.preventDefault());
  stage.addEventListener('wheel', (e) => {            // a mouse wheel / trackpad on a tablet with a pointer
    if (!canControl()) return;
    e.preventDefault();
    const k = e.deltaMode === 0 ? 1.2 : e.deltaMode === 1 ? 40 : 360;
    onGesture({ type: 'wheel', dx: Math.round(e.deltaX * k), dy: Math.round(-e.deltaY * k) });
  }, { passive: false });

  /* ---- let go of everything (hide, blur, end) ---- */
  function releaseAll(sendRelease = true) {
    clearLong();
    g.cancel();                                           // emits 'release' while the session still exists
    for (const code of [...S.heldKeys]) sendIn({ k: 'ku', code });
    S.heldKeys.clear();
    clearMods();
    if (sendRelease && S.sess) send({ t: 'ctrl', to: S.sess.id, op: 'release' });
  }

  /* ------------------------------------------------------------------ keyboard */
  const SENT = '​​';
  let composing = false, kbOpen = false;
  function resetKb() {
    if (composing) return;
    kb.value = SENT;
    try { kb.setSelectionRange(SENT.length, SENT.length); } catch { /* ignore */ }
  }
  function modEvents(kind) {
    const order = ['ControlLeft', 'AltLeft', 'ShiftLeft', 'MetaLeft'].filter((c) => S.mods.has(c));
    return kind === 'kd' ? order.map((code) => ({ k: 'kd', code })) : order.reverse().map((code) => ({ k: 'ku', code }));
  }
  function sendEvents(list) {
    const wrapped = [...modEvents('kd'), ...list, ...modEvents('ku')];
    for (const ev of wrapped) sendIn(ev);
    if (S.mods.size) clearMods();                        // sticky modifiers are used once
  }
  function tap(code) { sendEvents([{ k: 'kd', code }, { k: 'ku', code }]); }
  function combo(codes, last) {
    const set = new Set([...S.mods, ...codes]);          // the combo's own modifiers plus any sticky ones
    S.mods = set;
    tap(last);
  }
  function typeText(text) {
    if (!text || !canControl()) return;
    const keys = P.textToKeys(text);
    if (keys) return sendEvents(keys);
    hintArabicOnce();
    pasteQueue(text, true);                              // Arabic etc.: no key exists, go through the host clipboard + Ctrl+V
  }
  // The protocol has no ack for 'clip', so the phone cannot know whether the host took it (clipboard sync off, or we are not
  // its clip peer): then Ctrl+V pastes whatever was on the PC clipboard before. Tell the user once what Arabic typing needs.
  let hintShown = false;
  function hintArabicOnce() {
    if (hintShown || store.get('hint_ar') === '1') return;
    hintShown = true; store.set('hint_ar', '1');
    toast(t('arabic_hint'), false, 9000);
  }
  // the host only takes a 'clip' from the viewer that is driving it: make sure it knows it is us (re-send the last position)
  function ensureDriver() { if (S.lastMM) sendIn({ k: 'mm', ...S.lastMM }); }
  let pasteChain = Promise.resolve();
  function pasteQueue(text, thenPaste) {
    text = text.slice(0, P.CLIP_MAX);
    pasteChain = pasteChain.then(() => new Promise((resolve) => {
      if (!S.sess) return resolve();
      const sess = S.sess;
      ensureDriver();
      send({ t: 'clip', to: sess.id, text });
      if (!thenPaste) return resolve();
      let pasted = false;                                // exactly one Ctrl+V per queued text
      setTimeout(() => {
        if (pasted) return;
        pasted = true;
        if (S.sess !== sess) return resolve();           // the session ended meanwhile: never paste into whatever comes next
        for (const ev of [{ k: 'kd', code: 'ControlLeft' }, { k: 'kd', code: 'KeyV' }, { k: 'ku', code: 'KeyV' }, { k: 'ku', code: 'ControlLeft' }]) sendIn(ev);
        resolve();
      }, 150);
    }));
  }

  kb.addEventListener('beforeinput', (e) => {
    if (!canControl() || e.isComposing || composing) return;
    switch (e.inputType) {
      case 'insertText': case 'insertFromPaste': case 'insertReplacementText': case 'insertFromDrop':
        if (e.data != null) typeText(e.data); else if (e.dataTransfer) typeText(e.dataTransfer.getData('text/plain'));
        break;
      case 'insertLineBreak': case 'insertParagraph': tap('Enter'); break;
      case 'deleteContentBackward': tap('Backspace'); break;
      case 'deleteContentForward': tap('Delete'); break;
      case 'deleteWordBackward': combo(['ControlLeft'], 'Backspace'); break;
      default: return;
    }
    e.preventDefault();
  });
  kb.addEventListener('compositionstart', () => { composing = true; });
  kb.addEventListener('compositionend', (e) => {
    composing = false;
    if (e.data) typeText(e.data);
    resetKb();
  });
  kb.addEventListener('input', () => { if (!composing) resetKb(); });
  // physical / Bluetooth keyboards report a real code; on-screen IMEs report keyCode 229 and an empty code (handled above)
  kb.addEventListener('keydown', (e) => {
    if (!canControl() || e.isComposing || e.keyCode === 229 || !e.code || e.code === 'Unidentified') return;
    e.preventDefault();
    S.heldKeys.add(e.code); sendIn({ k: 'kd', code: e.code });
  });
  kb.addEventListener('keyup', (e) => {
    if (!canControl() || e.keyCode === 229 || !e.code || e.code === 'Unidentified') return;
    e.preventDefault();
    if (S.heldKeys.delete(e.code)) sendIn({ k: 'ku', code: e.code });
  });
  kb.addEventListener('focus', () => { kbOpen = true; resetKb(); renderBar(); });
  kb.addEventListener('blur', () => { kbOpen = false; composing = false; for (const code of [...S.heldKeys]) sendIn({ k: 'ku', code }); S.heldKeys.clear(); renderBar(); });

  /* ---- special keys bar ---- */
  const MODS = [['ControlLeft', 'k_ctrl'], ['AltLeft', 'k_alt'], ['ShiftLeft', 'k_shift'], ['MetaLeft', 'k_win']];
  const MAIN = [['Escape', 'k_esc'], ['Tab', 'k_tab'], ['Enter', 'k_enter'], ['Backspace', 'k_back'], ['Delete', 'k_del'],
    ['Home', 'k_home'], ['End', 'k_end'], ['PageUp', 'k_pgup'], ['PageDown', 'k_pgdn'],
    ['ArrowRight', '→'], ['ArrowDown', '↓'], ['ArrowUp', '↑'], ['ArrowLeft', '←']];   // RTL: the first button is the rightmost
  const SHORT = [['KeyC', 'k_copy'], ['KeyV', 'k_paste'], ['KeyA', 'k_all']];
  function mkKey(label, onClick, cls) {
    const b = document.createElement('button');
    b.type = 'button'; b.textContent = label[0] === 'k' && label[1] === '_' ? t(label) : label;
    if (cls) b.className = cls;
    b.addEventListener('click', onClick);
    return b;
  }
  const modButtons = new Map();
  for (const [code, lab] of MODS) {
    const b = mkKey(lab, () => { if (S.mods.has(code)) S.mods.delete(code); else S.mods.add(code); renderMods(); });
    b.setAttribute('aria-pressed', 'false'); modButtons.set(code, b); $('#keys-mods').append(b);
  }
  for (const [code, lab] of MAIN) $('#keys-main').append(mkKey(lab, () => tap(code)));
  for (const [code, lab] of SHORT) $('#keys-main').append(mkKey(lab, () => combo(['ControlLeft'], code)));
  for (let i = 1; i <= 12; i++) {
    const n = new Intl.NumberFormat('ar-EG', { useGrouping: false }).format(i);
    $('#keys-fn').append(mkKey(t('k_fn') + n, () => tap('F' + i)));
  }
  function renderMods() { for (const [code, b] of modButtons) { const on = S.mods.has(code); b.classList.toggle('on', on); b.setAttribute('aria-pressed', String(on)); } }
  function clearMods() { S.mods.clear(); renderMods(); }
  for (const el of [$('#bar'), $('#keys')]) el.addEventListener('mousedown', (e) => { if (e.target.closest('button')) e.preventDefault(); });   // keep the on-screen keyboard open

  /* ------------------------------------------------------------------ top bar + panels */
  function renderBar() {
    const s = S.sess;
    $('#q-text').textContent = s ? t(s.quality === 'speed' ? 'q_speed' : 'q_balanced') : '';
    $('#m-text').textContent = t(g.mode === 'direct' ? 'mode_direct' : 'mode_trackpad');
    $('#b-kb').classList.toggle('on', kbOpen);
    const ctl = !!s && s.perms.control;
    for (const id of ['#b-mode', '#b-kb', '#b-keys', '#b-lang']) $(id).hidden = !ctl;
    $('#b-full').hidden = !document.fullscreenEnabled;
    renderVoice();
    placePtr();
  }
  let panel = null;
  function showPanel(name) {
    panel = panel === name ? null : name;
    $('#keys').hidden = panel !== 'keys'; $('#chat').hidden = panel !== 'chat'; $('#clipp').hidden = panel !== 'clip';
    $('#b-keys').classList.toggle('on', panel === 'keys'); $('#b-chat').classList.toggle('on', panel === 'chat'); $('#b-clip').classList.toggle('on', panel === 'clip');
    if (panel === 'chat') $('#chat-dot').hidden = true;
    if (panel === 'clip') $('#clip-dot').hidden = true;
  }
  $('#b-quality').addEventListener('click', () => {
    const s = S.sess; if (!s) return;
    s.quality = s.quality === 'speed' ? 'balanced' : 'speed';
    saveSess(); renderBar(); sendCfg(); send({ t: 'ctrl', to: s.id, op: 'refresh' });
  });
  $('#b-mode').addEventListener('click', () => {
    const m = g.mode === 'direct' ? 'trackpad' : 'direct';
    g.setMode(m); store.set('mode', m); renderBar();
    toast(t(m === 'direct' ? 'mode_direct_on' : 'mode_trackpad_on'));
  });
  $('#b-kb').addEventListener('click', () => { if (kbOpen) kb.blur(); else { kb.focus({ preventScroll: true }); resetKb(); } });
  $('#b-keys').addEventListener('click', () => showPanel('keys'));
  $('#b-chat').addEventListener('click', () => showPanel('chat'));
  $('#b-clip').addEventListener('click', () => showPanel('clip'));
  $('#b-lang').addEventListener('click', () => { sendIn({ k: 'lang' }); toast(t('lang_sent')); });
  $('#b-zoom').addEventListener('click', () => g.resetView());
  $('#b-full').addEventListener('click', () => {
    try { if (document.fullscreenElement) document.exitFullscreen(); else document.documentElement.requestFullscreen({ navigationUI: 'hide' }); } catch { /* ignore */ }
  });
  $('#b-end').addEventListener('click', () => endSession(t('ended'), { toast: true }));

  /* ---- voice chat (either side asks, the other must say yes; see voice.js) ---- */
  const V = { call: null, eng: null };
  const voiceOk = () => !!window.ZLVoice && window.ZLVoice.supported();
  const vsess = () => ({ id: S.sess.id, voice: V.call });
  function vcall() {
    if (!V.call) V.call = new window.ZLVoice.Call({ send: (o) => { if (S.sess) send({ t: 'voice', to: S.sess.id, ...o }); }, emit: onVoiceEvent });
    return V.call;
  }
  function veng() {
    if (!V.eng) V.eng = new window.ZLVoice.Engine({
      sessions: () => (S.sess && V.call ? [vsess()] : []),
      sendBin: (s, buf) => { const ws = S.ws; if (S.linkDown || !ws || ws.readyState !== WebSocket.OPEN || ws.bufferedAmount > 128 * 1024) return; ws.send(buf); },
      onMicError: (e) => {
        const n = e && e.name;
        toast(t(n === 'NotAllowedError' || n === 'SecurityError' ? 'voice_err_perm' : n === 'NotFoundError' || n === 'OverconstrainedError' ? 'voice_err_none' : 'voice_err_other'), true);
        V.call?.stop();
      },
    });
    return V.eng;
  }
  function onVoiceMsg(m) {
    if (!S.sess || m.from !== S.sess.id) return;
    if (!voiceOk()) { if (m.op === 'req') send({ t: 'voice', to: S.sess.id, op: 'no' }); return; }   // this browser cannot do it: decline, never leave the asker waiting
    vcall().onMessage(m);
  }
  function onVoiceEvent(ev) {
    const key = { start: 'voice_started', stopped: 'voice_stopped', denied: 'voice_denied', timeout: 'voice_timeout', missed: 'voice_missed' }[ev];
    if (key) toast(t(key), ev === 'denied' || ev === 'timeout');
    if (ev === 'peer-mute' && V.call?.peerMuted) toast(t('voice_peer_muted'));
    voiceSync();
  }
  function voiceSync() {
    if (voiceOk() && (V.call?.active || V.eng)) veng().sync().then(renderVoice).catch(() => {});
    renderVoice();
  }
  function voiceReset() {
    V.call?.dispose(); V.call = null;
    if (V.eng) { V.eng.sync().catch(() => {}); }
    renderVoice();
  }
  function renderVoice() {
    const ok = voiceOk() && !!S.sess;
    const st = V.call?.state ?? 'off';
    $('#b-voice').hidden = !ok;
    $('#b-voice').setAttribute('aria-pressed', String(st === 'on' || st === 'asking'));
    const live = ok && st === 'on';
    $('#b-mute').hidden = !live;
    const muted = !!V.eng?.muted;
    $('#b-mute').setAttribute('aria-pressed', String(!muted));
    $('#mute-txt').textContent = t(muted ? 'voice_muted' : 'voice_live');
    $('#v-ask').hidden = !(ok && st === 'ringing');
    if (st === 'ringing') $('#v-ask-body').textContent = t('voice_ask_body', { name: S.sess.name || fmtId(S.sess.id) });
  }
  $('#b-voice').addEventListener('click', () => {
    if (!S.sess) return;
    if (!voiceOk()) return toast(t('voice_unsupported'), true);
    const c = vcall();
    veng()._ctx();   // created inside the tap, so the browser lets it play
    if (c.state === 'off') { c.request(); if (c.state === 'asking') toast(t('voice_asking')); }
    else if (c.state === 'ringing') c.accept();
    else c.stop();
  });
  $('#b-mute').addEventListener('click', () => {
    const eng = V.eng; if (!eng || !V.call) return;
    eng.setMuted(!eng.muted); V.call.setMuted(eng.muted); renderVoice();
  });
  $('#v-accept').addEventListener('click', () => { if (V.call?.state === 'ringing') { veng()._ctx(); V.call.accept(); } });
  $('#v-reject').addEventListener('click', () => { V.call?.reject(); });

  /* ---- chat ---- */
  function addChat(text, mine, who) {
    const list = $('#chat-list');
    const li = document.createElement('li');
    if (mine) li.className = 'me';
    const b = document.createElement('b'); b.textContent = mine ? t('me') : who;
    const p = document.createElement('span'); p.textContent = text; p.dir = 'auto';
    const c = document.createElement('button'); c.type = 'button'; c.className = 'msg-copy'; c.textContent = '📋'; c.setAttribute('aria-label', t('copy'));
    c.onclick = async () => { try { await navigator.clipboard.writeText(text); toast(t('copied')); } catch { toast(t('copy_failed'), true); } };
    li.append(b, p, c);
    list.append(li);
    while (list.children.length > 300) list.firstChild.remove();
    list.scrollTop = list.scrollHeight;
  }
  function onChat(m) {
    if (!S.sess || m.from !== S.sess.id) return;
    addChat(String(m.text ?? '').slice(0, P.CHAT_MAX), false, m.who ? String(m.who).slice(0, 40) : (S.sess.name || fmtId(S.sess.id)));
    if (panel !== 'chat') $('#chat-dot').hidden = false;
  }
  $('#chat-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const input = $('#chat-input');
    const text = input.value.trim().slice(0, P.CHAT_MAX);
    if (!text || !S.sess) return;
    send({ t: 'chat', to: S.sess.id, text });
    addChat(text, true);
    input.value = '';
  });

  /* ---- clipboard (text only) ---- */
  $('#b-paste').addEventListener('click', async () => {
    try {
      const txt = await navigator.clipboard.readText();      // must run inside the tap
      if (!txt) return toast(t('paste_empty'));
      pasteQueue(txt, false); toast(t('paste_sent'));
    } catch { $('#paste-form').hidden = false; toast(t('paste_blocked')); $('#paste-box').focus(); }
  });
  $('#paste-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const box = $('#paste-box');
    if (!box.value) return toast(t('paste_empty'));
    pasteQueue(box.value, false); toast(t('paste_sent'));
    box.value = ''; $('#paste-form').hidden = true;
  });
  function onClip(m) {
    if (!S.sess || m.from !== S.sess.id || typeof m.text !== 'string' || !m.text || m.text.length > P.CLIP_MAX) return;
    S.lastClip = m.text;                                       // never written to the phone clipboard on its own
    $('#clip-text').textContent = m.text.length > 2000 ? m.text.slice(0, 2000) + '…' : m.text;
    $('#clip-in').hidden = false;
    if (panel !== 'clip') $('#clip-dot').hidden = false;
  }
  $('#b-copy').addEventListener('click', async () => {
    try { await navigator.clipboard.writeText(S.lastClip); toast(t('copied')); }
    catch {
      try {
        const r = document.createRange(); r.selectNodeContents($('#clip-text'));
        const sel = getSelection(); sel.removeAllRanges(); sel.addRange(r);
        toast(document.execCommand('copy') ? t('copied') : t('copy_failed'), false);
      } catch { toast(t('copy_failed'), true); }
    }
  });

  /* ------------------------------------------------------------------ lifecycle */
  async function lockScreen() {
    if (S.wakeBusy) return;
    try {
      if (S.sess && !document.hidden && navigator.wakeLock && !S.wake) {
        S.wakeBusy = true;
        const w = await navigator.wakeLock.request('screen');
        S.wakeBusy = false;
        if (!S.sess || document.hidden) { try { w.release(); } catch { /* ignore */ } return; }   // the session ended while the request was pending
        S.wake = w; w.addEventListener('release', () => { if (S.wake === w) S.wake = null; });
      }
    } catch { S.wakeBusy = false; /* not supported / denied */ }
  }
  function unlockScreen() { try { if (S.wake) S.wake.release(); } catch { /* ignore */ } S.wake = null; }

  function onHidden() {
    if (!S.sess) return;
    releaseAll(true);                    // nothing may stay pressed on the host while the phone is away
    sendCfg(BG_FPS);                     // and nobody needs a full frame rate
    S.sess.latest = null;
  }
  function onVisible() {
    reconnectNow();
    if (!S.sess) return;
    lockScreen();
    if (S.ws && S.ws.readyState === WebSocket.OPEN) {
      sendCfg(); send({ t: 'ctrl', to: S.sess.id, op: 'refresh' });
      probeLink();
    }
    layout();
  }
  document.addEventListener('visibilitychange', () => { if (document.hidden) onHidden(); else onVisible(); });
  // Leaving for good (tab closed / navigated away): tell the host so it does not keep a ghost viewer for the 120 s grace.
  // A reload must keep the session (it resumes), and the page cannot tell a reload from a close on pagehide, so the
  // Navigation API (where available) marks reloads; bfcache (persisted) pages may come back, so they only go to the background.
  let reloadAt = 0;
  try { if (window.navigation) window.navigation.addEventListener('navigate', (e) => { if (e.navigationType === 'reload') reloadAt = Date.now(); }); } catch { /* ignore */ }
  window.addEventListener('pagehide', (e) => {
    const s = S.sess;
    if (s && !e.persisted && Date.now() - reloadAt > 60000) {
      releaseAll(true);
      send({ t: 'bye', to: s.id, reason: 'closed' });
      sstore.del('sess');
      return;
    }
    onHidden();
  });
  window.addEventListener('pageshow', onVisible);
  window.addEventListener('online', () => { reconnectNow(); if (S.sess && S.ws && S.ws.readyState === WebSocket.OPEN) probeLink(); });
  window.addEventListener('blur', () => { if (S.sess) releaseAll(true); });
  window.addEventListener('beforeunload', (e) => { if (S.sess) { e.preventDefault(); e.returnValue = t('leave_warn'); } });

  setWsState('wait');
  renderBar();
  connectWs();
})();
