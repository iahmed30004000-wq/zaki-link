'use strict';
/* User names (6b): every device has a short user name besides its 9-digit number, so a person can type «ahmad-pc» instead of
 * «123 456 789». Pure logic (tested by server/test/accountgate.js); the relay only maps name -> number (server.js), it never sees a
 * password. The password check is exactly the old one (the host sends a nonce, the viewer answers HMAC(password, nonce)).
 *
 *  - aliasValid / normalizeAlias : the same rule the relay applies (3..24 letters, digits, dot, dash, underscore; never digits only)
 *  - randomAlias                 : a first name for a device that has none («zaki-» + 5 letters), so every device has one
 *  - copyText / parseCredentials : the «copy» button puts the name and the password together; pasting them back fills both
 *  - parseTarget                 : what the person typed in the connect box: a number, a user name, or a pasted name + password */
(function (root) {
  const ALIAS_RE = /^[a-z\u0621-\u064A][a-z0-9\u0621-\u064A._-]{2,23}$/;
  const ALIAS_ALPHABET = 'abcdefghjkmnpqrstuvwxyz23456789';
  const LABEL_USER = 'اسم المستخدم';
  const LABEL_PW = 'كلمة السر';

  function normalizeAlias(v) {
    if (typeof v !== 'string') return null;
    const a = v.trim().toLowerCase();
    return ALIAS_RE.test(a) && !/^\d+$/.test(a) ? a : null;
  }
  const aliasValid = (v) => normalizeAlias(v) !== null;

  /** `rand(n)` returns n random bytes (Uint8Array) */
  function randomAlias(rand) {
    let out = '';
    while (out.length < 5) {
      for (const b of rand(16)) { if (b < 248 && out.length < 5) out += ALIAS_ALPHABET[b % ALIAS_ALPHABET.length]; }
    }
    return 'zaki-' + out;
  }

  /** the text the «copy» button puts on the clipboard: both, in a form a person can also read */
  function copyText(alias, password) {
    return `${LABEL_USER}: ${alias}\n${LABEL_PW}: ${password}`;
  }

  const digitsOnly = (s) => s.replace(/[\s\u00a0]+/g, '');
  const isId = (s) => /^\d{9}$/.test(digitsOnly(s));
  const normPw = (s) => s.replace(/\s+/g, '').toUpperCase();

  /** a user name (or number) together with a password, pasted from the copy button, from a message, or as «name password» */
  function parseCredentials(text) {
    if (typeof text !== 'string' || text.length > 300) return null;
    const t = text.replace(/[\u200e\u200f\u202a-\u202e]/g, '').trim();
    if (!t) return null;
    let user = null, pw = null;
    // labelled (the «copy» button's text), in either order, with or without the line break (a one-line box drops it)
    const mu = /اسم المستخدم\s*[:：]\s*([\s\S]*?)\s*(?=كلمة السر|$)/.exec(t);
    const mp = /كلمة السر\s*[:：]\s*([\s\S]*?)\s*(?=اسم المستخدم|$)/.exec(t);
    if (mu && mp) { user = mu[1].trim(); pw = mp[1].trim(); }
    if (user === null || pw === null) {
      // «name password» (two words, any whitespace), where the first is a user name or a number
      const spaced = /^(\d{3}\s\d{3}\s\d{3})\s+(\S+(?:\s\S+)?)$/.exec(t);   // «123 456 789 password»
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

  /** what is in the connect box: {kind:'id', id} | {kind:'alias', alias} | {kind:'creds', target, password} | null */
  function parseTarget(text) {
    if (typeof text !== 'string') return null;
    const t = text.trim();
    if (!t) return null;
    if (isId(t)) return { kind: 'id', id: Number(digitsOnly(t)) };
    const a = normalizeAlias(t);
    if (a) return { kind: 'alias', alias: a };
    const c = parseCredentials(t);
    if (c) return /^\d{9}$/.test(c.target) ? { kind: 'creds', target: Number(c.target), password: c.password, byId: true } : { kind: 'creds', target: c.target, password: c.password, byId: false };
    return null;
  }

  const api = { normalizeAlias, aliasValid, randomAlias, copyText, parseCredentials, parseTarget, LABEL_USER, LABEL_PW };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLAccount = api;
})(typeof window !== 'undefined' ? window : globalThis);
