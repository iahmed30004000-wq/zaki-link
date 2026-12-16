'use strict';
// Pure protocol helpers for the mobile viewer. No DOM access, so the same file is
// loaded by the page (window.ZProto) and by the node tests (node:vm).
(function (root) {
  const MAX_SIDE = 8192;            // a frame bigger than this on either side is dropped
  const MAX_PIXELS = 16_000_000;    // ...and so is one with more than 16 Mpx
  const MAX_SCREENS = 16;
  const CLIP_MAX = 200000;
  const CHAT_MAX = 2000;
  const KEY_CODE_MAX = 24;          // the host ignores longer code strings

  // Same normalisation as the desktop app: whitespace stripped, upper case.
  const normPw = (s) => String(s).replace(/\s+/g, '').toUpperCase();

  async function hmacHex(password, nonce) {
    const enc = new TextEncoder();
    const key = await root.crypto.subtle.importKey('raw', enc.encode(password), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
    const sig = new Uint8Array(await root.crypto.subtle.sign('HMAC', key, enc.encode(String(nonce))));
    let out = '';
    for (const b of sig) out += b.toString(16).padStart(2, '0');
    return out;
  }

  // ---- US-layout char -> {code, shift} (the host injects scancodes, so this is layout independent on its side) ----
  const CHAR_CODES = Object.create(null);
  (function build() {
    for (let i = 0; i < 26; i++) {
      const lo = String.fromCharCode(97 + i), up = String.fromCharCode(65 + i);
      CHAR_CODES[lo] = { code: 'Key' + up, shift: false };
      CHAR_CODES[up] = { code: 'Key' + up, shift: true };
    }
    const digits = ')!@#$%^&*(';
    for (let d = 0; d <= 9; d++) {
      CHAR_CODES[String(d)] = { code: 'Digit' + d, shift: false };
      CHAR_CODES[digits[d]] = { code: 'Digit' + d, shift: true };
    }
    const pairs = [['-', '_', 'Minus'], ['=', '+', 'Equal'], ['[', '{', 'BracketLeft'], [']', '}', 'BracketRight'],
      ['\\', '|', 'Backslash'], [';', ':', 'Semicolon'], ["'", '"', 'Quote'], [',', '<', 'Comma'],
      ['.', '>', 'Period'], ['/', '?', 'Slash'], ['`', '~', 'Backquote']];
    for (const [a, b, code] of pairs) { CHAR_CODES[a] = { code, shift: false }; CHAR_CODES[b] = { code, shift: true }; }
    CHAR_CODES[' '] = { code: 'Space', shift: false };
    CHAR_CODES['\n'] = { code: 'Enter', shift: false };
    CHAR_CODES['\t'] = { code: 'Tab', shift: false };
  })();

  const isAscii = (text) => { for (const ch of text) if (!CHAR_CODES[ch]) return false; return true; };

  // Turns typed text into ordered key events. Capitals / shifted symbols are wrapped in ShiftLeft.
  // Returns null when the text has a character that has no key (Arabic etc.): the caller then pastes it.
  function textToKeys(text) {
    const out = [];
    for (const ch of String(text)) {
      const c = CHAR_CODES[ch];
      if (!c) return null;
      if (c.shift) out.push({ k: 'kd', code: 'ShiftLeft' });
      out.push({ k: 'kd', code: c.code }, { k: 'ku', code: c.code });
      if (c.shift) out.push({ k: 'ku', code: 'ShiftLeft' });
    }
    return out;
  }

  // ---- JPEG size from the SOF marker (frame header is [u32 peer][u8 kind] then the JPEG) ----
  function jpegSize(u8, offset = 0) {
    const n = u8.length;
    let i = offset;
    if (n - i < 4 || u8[i] !== 0xff || u8[i + 1] !== 0xd8) return null;
    i += 2;
    while (i + 4 <= n) {
      if (u8[i] !== 0xff) { i++; continue; }
      let marker = u8[i + 1];
      while (marker === 0xff && i + 2 < n) { i++; marker = u8[i + 1]; }  // fill bytes
      if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7) || marker === 0x00) { i += 2; continue; }
      if (marker === 0xd9) return null;
      const len = (u8[i + 2] << 8) | u8[i + 3];
      const sof = marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc;
      if (sof) {
        if (i + 9 > n) return null;
        return { h: (u8[i + 5] << 8) | u8[i + 6], w: (u8[i + 7] << 8) | u8[i + 8] };
      }
      if (len < 2) return null;
      i += 2 + len;
    }
    return null;
  }
  function frameSizeOk(size) {
    return !!size && size.w > 0 && size.h > 0 && size.w <= MAX_SIDE && size.h <= MAX_SIDE && size.w * size.h <= MAX_PIXELS;
  }

  // ---- reject reasons / relay codes -> i18n keys ----
  const REJECT_KEYS = {
    bad_password: 'err_bad_password', busy: 'err_busy', locked: 'err_locked', denied: 'err_denied', updating: 'err_updating',
    host_off: 'err_host_off', no_answer: 'err_no_answer', timeout: 'err_timeout', offline: 'err_offline', rate_limited: 'err_rate',
  };
  const rejectKey = (reason) => REJECT_KEYS[reason] || 'err_rejected';
  // A host that refuses with `updating` is installing an update and is back in a minute or two: ask again by ourselves
  // (UPDATE_RETRY_MS apart, at most UPDATE_TRIES times: about 2 minutes) instead of making the person try again.
  const shouldRetryUpdate = (reason, tried) => reason === 'updating' && tried < api.UPDATE_TRIES;

  // ---- validation of what the host tells us ----
  function parseAccept(m) {
    const screens = Array.isArray(m.screens) ? m.screens.slice(0, MAX_SCREENS).map((s, i) => ({
      index: Number.isInteger(s && s.index) ? s.index : i,
      width: Number(s && s.width) || 0, height: Number(s && s.height) || 0,
      primary: !!(s && s.primary),
    })) : [];
    let primary = screens.find((s) => s.primary);
    if (!primary) primary = screens[0];
    return {
      perms: { control: !!(m.perms && m.perms.control === true), files: !!(m.perms && m.perms.files === true) },
      screens,
      monitor: primary ? primary.index : 0,
      name: String(m.name == null ? '' : m.name).slice(0, 60),
    };
  }

  // ---- user names (6b): the same rules as the PC app (app/ui/account-gate.js); test/proto.js reads both against one set of vectors ----
  const ALIAS_RE = /^[a-z\u0621-\u064A][a-z0-9\u0621-\u064A._-]{2,23}$/;
  function normalizeAlias(v) {
    if (typeof v !== 'string') return null;
    const a = v.trim().toLowerCase();
    return ALIAS_RE.test(a) && !/^\d+$/.test(a) ? a : null;
  }
  const digitsOnly = (s) => s.replace(/[\s\u00a0]+/g, '');
  const isId = (s) => /^\d{9}$/.test(digitsOnly(s));
  function parseCredentials(text) {
    if (typeof text !== 'string' || text.length > 300) return null;
    const t = text.replace(/[\u200e\u200f\u202a-\u202e]/g, '').trim();
    if (!t) return null;
    let user = null, pw = null;
    const mu = /اسم المستخدم\s*[:：]\s*([\s\S]*?)\s*(?=كلمة السر|$)/.exec(t);
    const mp = /كلمة السر\s*[:：]\s*([\s\S]*?)\s*(?=اسم المستخدم|$)/.exec(t);
    if (mu && mp) { user = mu[1].trim(); pw = mp[1].trim(); }
    if (user === null || pw === null) {
      const spaced = /^(\d{3}\s\d{3}\s\d{3})\s+(\S+(?:\s\S+)?)$/.exec(t);
      if (spaced) { user = spaced[1]; pw = spaced[2]; } else {
        const parts = t.split(/\s+/);
        if (parts.length !== 2) return null;
        user = parts[0]; pw = parts[1];
      }
    }
    const target = isId(user) ? digitsOnly(user) : normalizeAlias(user);
    const password = normPw(pw);
    if (!target || !/^[A-Z0-9]{4,32}$/.test(password)) return null;
    return { target, password };
  }
  /** {kind:'id', id} | {kind:'alias', alias} | {kind:'creds', target, password, byId} | null */
  function parseTarget(text) {
    if (typeof text !== 'string') return null;
    const t = text.trim();
    if (!t) return null;
    if (isId(t)) return { kind: 'id', id: Number(digitsOnly(t)) };
    const a = normalizeAlias(t);
    if (a) return { kind: 'alias', alias: a };
    const c = parseCredentials(t);
    if (!c) return null;
    return /^\d{9}$/.test(c.target) ? { kind: 'creds', target: Number(c.target), password: c.password, byId: true } : { kind: 'creds', target: c.target, password: c.password, byId: false };
  }

  const PRESETS = {
    speed: { fps: 15, quality: 40, scale: 0.5 },
    balanced: { fps: 24, quality: 55, scale: 0.75 },
  };

  const api = { UPDATE_TRIES: 12, UPDATE_RETRY_MS: 10_000, shouldRetryUpdate, normPw, hmacHex, CHAR_CODES, isAscii, textToKeys, jpegSize, frameSizeOk, rejectKey, REJECT_KEYS, parseAccept, PRESETS,
    normalizeAlias, parseTarget, parseCredentials,
    MAX_SIDE, MAX_PIXELS, MAX_SCREENS, CLIP_MAX, CHAT_MAX, KEY_CODE_MAX };
  root.ZProto = api;
})(typeof window !== 'undefined' ? window : globalThis);
