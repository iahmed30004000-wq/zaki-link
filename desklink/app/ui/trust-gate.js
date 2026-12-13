'use strict';
/* «Trust this device» (ثق بهالجهاز): the HOST's decisions (pure logic, tested by server/test/trustgate.js).
 *
 * OFF by default, and then everything is exactly as before. When the person who owns this PC turns it on in Settings, a viewer
 * that somebody at this PC accepted by hand is given a long-lived random KEY (not a password). It is bound to that viewer's number
 * (the relay checks a number's owner, so `from` cannot be faked), has no expiry, and lasts until the owner revokes it (one click
 * per device, or switching the switch off removes them all). The viewer comes back, also after its app was closed and opened or
 * this PC restarted, by answering the usual challenge with HMAC('TT:' + key) instead of the password: accepted with no dialog,
 * with the control / files permissions it had, never with the secure-desktop grant. The wire is unchanged (challenge / auth, plus
 * one ctrl op to hand out the key): no relay change.
 *
 * Keys are not the one-time return token (return-gate.js, 'RT:'): that one is for walking back in after a restart and is used up. */
(function (root) {
  const MAX = 20;           // trusted devices at most; the oldest one goes when a new one comes
  const NAME_MAX = 40;

  const macKey = (token) => 'TT:' + token;
  const validToken = (t) => typeof t === 'string' && /^[0-9a-f]{64}$/.test(t);
  const cut = (s) => (typeof s === 'string' ? s.replace(/[\u0000-\u001f\u007f]/g, ' ').slice(0, NAME_MAX) : '');

  // a key is offered only with the switch on, and only when a person at this PC accepted (not for a viewer let in by itself)
  const shouldOffer = ({ on, auto }) => on === true && auto !== true;

  // rec: { viewer, token, control, files, name, since }   (secure is never part of it; no expiry)
  function newRecord({ viewer, perms, token, name, now }) {
    return { viewer, token, control: !!(perms && perms.control), files: !!(perms && perms.files), name: cut(name), since: now };
  }
  const trustPerms = (rec) => ({ control: !!rec.control, files: !!rec.files, secure: false });

  function sameMac(a, b) {
    if (typeof a !== 'string' || typeof b !== 'string') return false;
    let diff = a.length ^ b.length;
    for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ (b.charCodeAt(i) || 0);
    return diff === 0;
  }

  // 'off' (switch is off: not used) | 'none' (no usable entry: try the password) | 'other' | 'bad' | 'ok'
  // hmac(key, message) -> hex string (or a promise of it)
  async function verifyTrust({ on, rec, from, mac, nonce, hmac }) {
    if (on !== true) return 'off';
    if (!rec || !validToken(rec.token)) return 'none';
    if (rec.viewer !== from) return 'other';
    const expect = await hmac(macKey(rec.token), nonce);
    return sameMac(expect, mac) ? 'ok' : 'bad';
  }

  // the list (an array, newest last): one entry per viewer number, bounded
  function put(list, rec) {
    const next = list.filter((r) => r.viewer !== rec.viewer).concat(rec);
    return next.length > MAX ? next.slice(next.length - MAX) : next;
  }
  const remove = (list, viewer) => list.filter((r) => r.viewer !== viewer);
  const removeAll = () => [];

  // what comes back from the disk is rebuilt field by field (anything else in it is dropped)
  function sanitize(raw) {
    if (!Array.isArray(raw)) return [];
    const out = [];
    for (const r of raw) {
      if (!r || !Number.isInteger(r.viewer) || !validToken(r.token)) continue;
      out.push({ viewer: r.viewer, token: r.token, control: !!r.control, files: !!r.files, name: cut(r.name), since: Number.isFinite(r.since) ? r.since : 0 });
    }
    return out.slice(-MAX);
  }

  const api = { shouldOffer, newRecord, trustPerms, verifyTrust, put, remove, removeAll, sanitize, macKey, validToken, MAX, NAME_MAX };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLTrust = api;
})(typeof window !== 'undefined' ? window : globalThis);
