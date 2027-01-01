'use strict';
/* The DEVICE BOOK (window.ZLBook): every device this PC has connected to, with what the person did to it (own name, note, pin), the password
 * they chose to keep and the trust key it gave. Pure logic, tested by server/test/bookgate.js. No storage here: app.js keeps the list in the
 * page's storage AND in a file that Rust writes (devices.json), and `reconcile` says which of the two to believe at start.
 *
 * Entry: { id, name, label?, note?, at, pin?, npw?, pwe?, tte? }
 *   name  the name the device calls itself · label the person's own name · at = when we last connected (ms; 0 = not known, an older entry)
 *   pin   kept at the top · npw = the person said «do not keep the password» (so the dialog does not tick it again)
 *   pwe   the password, PROTECTED (DPAPI, this Windows user on this PC; never plain text) · tte = the trust key, protected the same way
 * Every device that was connected to stays (up to MAX: the oldest unpinned one goes when a new one comes in). Nothing here ever sees a
 * plain password: `pwe` / `tte` are opaque strings. */
(function (root) {
  const MAX = 50;
  const NAME_MAX = 60;
  const NOTE_MAX = 200;
  const BLOB_MAX = 8192;   // the longest protected blob we keep (secret.rs refuses longer ones too)
  const FILE_VERSION = 1;

  const idOk = (id) => Number.isInteger(id) && id >= 100000000 && id <= 999999999;
  const str = (v, max) => (typeof v === 'string' ? v.replace(/[\u0000-\u001f\u007f]/g, ' ').slice(0, max) : '');
  const blob = (v) => (typeof v === 'string' && v.length > 0 && v.length <= BLOB_MAX && /^[0-9a-fA-F]+$/.test(v) ? v : null);

  /** one stored entry, cleaned; null when it is not a device */
  function clean(e) {
    if (!e || typeof e !== 'object' || !idOk(e.id)) return null;
    const out = { id: e.id, name: str(e.name, NAME_MAX), at: Number.isFinite(e.at) && e.at > 0 ? Math.floor(e.at) : 0 };
    const label = str(e.label, NAME_MAX).trim(); if (label) out.label = label;
    const note = str(e.note, NOTE_MAX).trim(); if (note) out.note = note;
    if (e.pin === true) out.pin = true;
    if (e.npw === true) out.npw = true;
    const pwe = blob(e.pwe); if (pwe) out.pwe = pwe;
    const tte = blob(e.tte); if (tte) out.tte = tte;
    return out;
  }

  /** pinned first, then the most recent connection first; a tie keeps the order it had */
  function sorted(list) {
    return list.map((e, i) => ({ e, i })).sort((a, b) => (b.e.pin === true) - (a.e.pin === true) || b.e.at - a.e.at || a.i - b.i).map((x) => x.e);
  }

  /** a list of anything -> a clean, sorted, bounded book (no duplicates: the first one of a number wins) */
  function normalize(list) {
    const seen = new Set();
    const out = [];
    for (const raw of Array.isArray(list) ? list : []) {
      const e = clean(raw);
      if (!e || seen.has(e.id)) continue;
      seen.add(e.id); out.push(e);
    }
    return bound(sorted(out));
  }

  /** over the limit: the oldest ones that are not pinned go (a pinned device is never pushed out) */
  function bound(list) {
    let out = list;
    while (out.length > MAX) {
      let at = -1;
      for (let i = out.length - 1; i >= 0; i--) if (out[i].pin !== true) { at = i; break; }
      if (at < 0) break;   // everything left is pinned
      out = out.filter((_, i) => i !== at);
    }
    return out;
  }

  const find = (list, id) => list.find((e) => e.id === id);

  /** put an entry in (replacing the one with the same number) */
  const put = (list, entry) => normalize([entry, ...list.filter((e) => e.id !== entry.id)]);

  /**
   * A connection to `id` succeeded. The device is in the book from now on, with this time. What the person did to it stays (own name, note, pin).
   * `pwe`: undefined = keep what is stored · null = forget it · a blob = keep this one. `npw`: undefined = keep · true/false = the person's choice.
   */
  function connected(list, { id, name, now, pwe, npw, tte }) {
    const old = find(list, id) || {};
    const e = { ...old, id, name: str(name, NAME_MAX) || old.name || '', at: now };
    if (pwe === null) delete e.pwe; else if (pwe !== undefined) e.pwe = pwe;
    if (tte === null) delete e.tte; else if (tte !== undefined) e.tte = tte;
    if (npw === true) e.npw = true; else if (npw === false) delete e.npw;
    if (pwe && npw === undefined) delete e.npw;   // a password was kept: «do not keep» no longer applies
    return put(list, e);
  }

  /** pin / unpin */
  function setPin(list, id, on) {
    const old = find(list, id);
    if (!old) return list;
    const e = { ...old }; if (on) e.pin = true; else delete e.pin;
    return put(list, e);
  }

  /** «forget the password»: the device stays; it is not offered again (npw) until the person says so */
  function forgetPassword(list, id) {
    const old = find(list, id);
    if (!old) return list;
    const e = { ...old, npw: true }; delete e.pwe;
    return put(list, e);
  }

  /** the trust key was refused, or the person took it away: the device stays */
  function dropTrust(list, id) {
    const old = find(list, id);
    if (!old || !old.tte) return list;
    const e = { ...old }; delete e.tte;
    return put(list, e);
  }

  const remove = (list, id) => list.filter((e) => e.id !== id);

  /** the text shown under a device: how long ago we connected. key -> i18n (`ago_<key>`), n = how many */
  function ago(at, now) {
    if (!(at > 0)) return { key: 'none', n: 0 };
    const s = Math.max(0, Math.floor((now - at) / 1000));
    if (s < 60) return { key: 'now', n: 0 };
    if (s < 3600) return { key: 'min', n: Math.floor(s / 60) };
    if (s < 86400) return { key: 'hour', n: Math.floor(s / 3600) };
    return { key: 'day', n: Math.floor(s / 86400) };
  }

  /** the file Rust keeps: { v, at, list } as text */
  const serialize = (list, at) => JSON.stringify({ v: FILE_VERSION, at, list });

  /** the file's text -> { at, list } or null (missing, damaged, or a newer format we do not know) */
  function parseFile(text) {
    if (typeof text !== 'string' || !text) return null;
    let d;
    try { d = JSON.parse(text); } catch { return null; }
    if (!d || d.v !== FILE_VERSION || !Array.isArray(d.list) || !Number.isFinite(d.at)) return null;
    return { at: d.at, list: normalize(d.list) };
  }

  /**
   * At start: the page's own storage (`local`, a list or null, with the time it was written) and the file. Which one is right?
   * The newer one; a missing or empty side never beats a side that has devices unless it is the newer one on purpose (`at`).
   * -> { list, at, toFile, toLocal }  (what to write where)
   */
  function reconcile({ file, local, localAt }) {
    const f = file && Array.isArray(file.list) ? file : null;
    const l = Array.isArray(local) ? normalize(local) : null;
    const la = Number.isFinite(localAt) ? localAt : 0;
    if (!f && !l) return { list: [], at: 0, toFile: false, toLocal: false };
    if (!f) return { list: l, at: la, toFile: l.length > 0, toLocal: false };
    if (!l || (l.length === 0 && la === 0)) return { list: f.list, at: f.at, toFile: false, toLocal: f.list.length > 0 };
    if (f.at >= la) return { list: f.list, at: f.at, toFile: false, toLocal: serialize(f.list, 0) !== serialize(l, 0) };
    return { list: l, at: la, toFile: true, toLocal: false };
  }

  const api = { MAX, clean, sorted, normalize, put, find, connected, setPin, forgetPassword, dropTrust, remove, ago, serialize, parseFile, reconcile };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else root.ZLBook = api;
})(typeof self !== 'undefined' ? self : this);
