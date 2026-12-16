// «Trust this device» (app/ui/trust-gate.js): the HOST's decisions (pure logic). OFF by default = exactly as before. When the owner
// turns it on, a device the owner approved by hand gets a long-lived key; it comes back later (also after the phone app was closed
// and opened, or the PC restarted) answering the usual challenge with HMAC('TT:'+key) instead of the password, with no dialog.
// The wire is unchanged (the relay is not touched): proved at the end through the real relay.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const G = createRequire(import.meta.url)('../../app/ui/trust-gate.js');
const ok = (m) => console.log('ok  ' + m);
const hmac = (key, msg) => crypto.createHmac('sha256', key).update(msg).digest('hex');
const TOKEN = 'a'.repeat(64);
const T = 1_000_000;

// ---- when a key is handed out
assert.equal(G.shouldOffer({ on: undefined, auto: false }), false, 'unset = off');
assert.equal(G.shouldOffer({ on: false, auto: false }), false, 'switch off: nothing is issued');
assert.equal(G.shouldOffer({ on: true, auto: false }), true, 'on + a person at the PC pressed accept');
assert.equal(G.shouldOffer({ on: true, auto: true }), false, 'a viewer let in by itself (password in unattended mode, return token) never gets a new long-lived key');
ok('a key is offered only with the switch on and only after somebody at the PC accepted');

// ---- the record
const rec = G.newRecord({ viewer: 111, perms: { control: true, files: false, secure: true }, token: TOKEN, name: 'جوال أحمد', now: T });
assert.deepEqual(G.trustPerms(rec), { control: true, files: false, secure: false }, 'the secure-desktop grant is never part of a trusted entry');
assert.equal(rec.since, T); assert.equal(rec.until, undefined, 'no expiry: it lasts until the owner revokes it');
assert.equal(G.macKey(TOKEN), 'TT:' + TOKEN);
assert.notEqual(G.macKey(TOKEN), 'RT:' + TOKEN, 'not the same key as the one-time return token');
assert.equal(G.validToken(TOKEN), true); assert.equal(G.validToken('A'.repeat(64)), false); assert.equal(G.validToken('a'.repeat(63)), false); assert.equal(G.validToken(null), false);
assert.equal(G.newRecord({ viewer: 1, perms: {}, token: TOKEN, name: 'x'.repeat(500), now: T }).name.length <= 40, true, 'the name is cut');
ok('record: perms never carry secure, no expiry, own key prefix');

// ---- verifying
const mac = hmac(G.macKey(TOKEN), 'nonce-1');
const v = (o) => G.verifyTrust({ on: true, rec, from: 111, mac, nonce: 'nonce-1', hmac, ...o });
assert.equal(await v({}), 'ok');
assert.equal(await v({ on: false }), 'off', 'switch off: a trusted entry is worth nothing (and is not used)');
assert.equal(await v({ on: undefined }), 'off');
assert.equal(await v({ from: 222 }), 'other', 'another viewer number cannot use it');
assert.equal(await v({ mac: hmac(G.macKey(TOKEN), 'other-nonce') }), 'bad', 'no replay of an answer to another challenge');
assert.equal(await v({ mac: hmac('ABCD1234', 'nonce-1') }), 'bad', 'the password is not the key');
assert.equal(await v({ mac: hmac('RT:' + TOKEN, 'nonce-1') }), 'bad', 'the return token does not open a trusted entry');
assert.equal(await v({ rec: null }), 'none'); assert.equal(await v({ rec: undefined }), 'none');
assert.equal(await v({ rec: { ...rec, token: 'short' } }), 'none');
assert.equal(await v({ mac: 42 }), 'bad');
assert.equal(await v({ now: T * 1e6 }), 'ok', 'time does not matter: it does not expire');
// the phone (mobile/lib/core/trust_token.dart) answers with exactly this: the same vector is asserted by mobile/test/trust_token_test.dart
assert.equal(hmac(G.macKey('a'.repeat(64)), 'nonce-1'), '03a55c5b9d07a803a5f107846dfefb850aff1a3ffe88dc840c8971f1a313f0a5', 'phone and PC agree on the key');
ok('verify: off, other viewer, replay, wrong key, malformed record all refused');

// ---- the list: add, replace, revoke, revoke all, cap
let list = [];
list = G.put(list, rec);
list = G.put(list, { ...rec, token: 'b'.repeat(64), name: 'new' });
assert.equal(list.length, 1, 'one entry per viewer number: a new accept replaces the old key');
assert.equal(list[0].token, 'b'.repeat(64));
list = G.put(list, G.newRecord({ viewer: 222, perms: { control: true }, token: 'c'.repeat(64), name: '', now: T + 5 }));
assert.deepEqual(G.remove(list, 111).map((r) => r.viewer), [222], 'revoke one');
assert.deepEqual(G.remove(list, 999).map((r) => r.viewer), [111, 222], 'revoking an unknown number changes nothing');
assert.deepEqual(G.removeAll(list), [], 'revoke all');
let many = [];
for (let i = 0; i < G.MAX + 5; i++) many = G.put(many, G.newRecord({ viewer: 100 + i, perms: { control: true }, token: 'd'.repeat(64), name: '', now: T + i }));
assert.equal(many.length, G.MAX, 'a bounded list');
assert.equal(many.some((r) => r.viewer === 100), false, 'the oldest is the one dropped');
assert.equal(many.some((r) => r.viewer === 100 + G.MAX + 4), true);
ok('list: one per viewer, revoke one / all, bounded');

// ---- what is stored on disk is rebuilt defensively
const loaded = G.sanitize([{ viewer: 5, token: TOKEN, control: true, files: false, since: 3, name: 'n', extra: 'x' }, { viewer: 'x', token: TOKEN }, { viewer: 6, token: 'bad' }, null, 7]);
assert.deepEqual(loaded.map((r) => r.viewer), [5], 'junk and unknown fields are dropped');
assert.equal('extra' in loaded[0], false);
assert.deepEqual(G.sanitize('nope'), []);
ok('load: only well-formed entries survive');

// ---- through the real relay: the ctrl op and the TT answer pass unchanged (no server change needed)
process.env.PORT = '0'; process.env.GRACE_MS = '1500'; process.env.PENDING_MS = '1500';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-'));
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const url = `ws://127.0.0.1:${server.address().port}`;
function client(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); });
  const open = new Promise((r) => ws.once('open', r));
  const send = (o) => ws.send(JSON.stringify(o));
  const until = async (fn, ms = 2000) => { const end = Date.now() + ms; for (;;) { const m = inbox.find(fn); if (m) return m; if (Date.now() > end) throw new Error('timeout'); await new Promise((r) => setTimeout(r, 10)); } };
  return { id, key: crypto.randomBytes(16).toString('hex'), ws, open, send, until, inbox };
}
const host = client(720000001), viewer = client(720000002);
await Promise.all([host.open, viewer.open]);
for (const c of [host, viewer]) c.send({ t: 'register', id: c.id, key: c.key });
await host.until((m) => m.t === 'registered'); await viewer.until((m) => m.t === 'registered');
async function connect(macFor) {
  viewer.send({ t: 'connect', to: host.id });
  await host.until((m) => m.t === 'incoming' && !m.seen && (m.seen = true));
  const nonce = crypto.randomBytes(8).toString('hex');
  host.send({ t: 'challenge', to: viewer.id, nonce });
  const ch = await viewer.until((m) => m.t === 'challenge' && m.nonce === nonce);
  viewer.send({ t: 'auth', to: host.id, mac: macFor(ch.nonce) });
  const a = await host.until((m) => m.t === 'auth' && m.mac === macFor(nonce));
  host.send({ t: 'accept', to: viewer.id, perms: { control: true, files: true } });
  await viewer.until((m) => m.t === 'accept' && !m.seen && (m.seen = true));
  return a;
}
await connect((n) => hmac('ABCD1234', n));
host.send({ t: 'ctrl', to: viewer.id, op: 'trust', token: TOKEN });
const offer = await viewer.until((m) => m.t === 'ctrl' && m.op === 'trust');
assert.equal(offer.token, TOKEN); assert.equal(offer.from, host.id);
viewer.send({ t: 'bye', to: host.id, reason: 'closed' });
await host.until((m) => m.t === 'bye');
const a2 = await connect((n) => hmac(G.macKey(TOKEN), n));
assert.match(a2.mac, /^[0-9a-f]{64}$/);
ok('relay: ctrl trust and a TT-key answer take the normal challenge / auth / accept path');
// the Windows app as a VIEWER keeps a key a host hands it and answers the next challenge with it (source-level: the app needs a window to run)
{
  const fs = await import('node:fs');
  const src = fs.readFileSync(new URL('../../app/ui/app.js', import.meta.url), 'utf8');
  assert.match(src, /if \(m\.op === 'trust'\) return void onTrustOffer\(m, s\)/, 'a key offered by the host we are in a session with is taken');
  assert.match(src, /ZLTrust\.validToken\(m\.token\)/, 'only a well-formed key is kept');
  assert.match(src, /hmacHex\(ZLTrust\.macKey\(tok\), m\.nonce\)/, 'the challenge is answered with HMAC(TT:key)');
  assert.match(src, /S\.pending\.ttUsed\) \{[^]*?err_trust_gone/, 'a refused key is forgotten and the person is told');
  const html = fs.readFileSync(new URL('../../app/ui/index.html', import.meta.url), 'utf8');
  assert.match(html, /id="ct-tt-del"/, 'the person can forget the trust of a device');
  ok('windows viewer: keeps a handed key (encrypted with the contact), answers with it, forgets a refused one');
}
host.ws.close(); viewer.ws.close(); server.close();
console.log('trust: all checks passed');
