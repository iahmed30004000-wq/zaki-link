// User names on the relay (6b): a device may claim a short user name so people type a name instead of 9 digits.
// Additive: a client that never sends one behaves exactly as before. The relay still never sees a password.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

const ok = (m) => console.log('ok  ' + m);
process.env.PORT = '0'; process.env.GRACE_MS = '1500'; process.env.PENDING_MS = '1500';
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-'));
process.env.DATA_DIR = dir;
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const url = `ws://127.0.0.1:${server.address().port}`;

function client(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  ws.on('message', (d, bin) => { if (!bin) inbox.push(JSON.parse(d.toString())); });
  const open = new Promise((r) => ws.once('open', r));
  const send = (o) => ws.send(JSON.stringify(o));
  const until = async (fn, ms = 2000) => {
    const end = Date.now() + ms;
    for (;;) {
      const i = inbox.findIndex(fn);
      if (i >= 0) return inbox.splice(i, 1)[0];
      if (Date.now() > end) throw new Error('timeout');
      await new Promise((r) => setTimeout(r, 10));
    }
  };
  return { id, key: crypto.randomBytes(16).toString('hex'), ws, open, send, until, inbox };
}
async function reg(c, extra = {}) {
  await c.open;
  c.send({ t: 'register', id: c.id, key: c.key, ...extra });
  return c.until((m) => m.t === 'registered');
}

const a = client(730000001), b = client(730000002), c = client(730000003);

// 1. an old client (no alias field) sees exactly the old answer: no alias fields at all
let r = await reg(a);
assert.deepEqual(Object.keys(r).sort(), ['id', 'sessions', 't'], 'registered is unchanged for a client that never asks for a name');
ok('a client that sends no user name gets the same `registered` as before');

// 2. claiming a name at register
a.ws.close(); await new Promise((x) => setTimeout(x, 50));
const a2 = client(730000001); a2.key = a.key;
r = await reg(a2, { alias: 'Ahmad-PC' });
assert.equal(r.alias, 'ahmad-pc', 'stored lower case');
assert.equal(r.alias_error, undefined);
ok('register { alias } claims a name (case-insensitive, stored lower case)');

// 3. another device cannot take it
r = await reg(b, { alias: 'AHMAD-pc' });
assert.equal(r.alias_error, 'taken'); assert.equal(r.alias, undefined);
ok('a name already held by another device is refused (`taken`); registering itself still works');

// 4. bad names
for (const bad of ['ab', 'x'.repeat(25), '123456789', '12345', 'has space', 'bad/slash', '<script>', '.dot', 42, {}]) {
  b.send({ t: 'alias', alias: bad });
  const m = await b.until((x) => x.t === 'alias');
  assert.equal(m.error, 'bad', 'refused: ' + JSON.stringify(bad));
}
ok('too short / too long / digits only / spaces / symbols / non-strings are refused');

// 5. lookup
b.send({ t: 'lookup', alias: 'Ahmad-PC' });
let f = await b.until((x) => x.t === 'found');
assert.equal(f.id, 730000001); assert.equal(f.online, true); assert.equal(f.alias, 'ahmad-pc');
b.send({ t: 'lookup', alias: 'nobody-here' });
await b.until((x) => x.t === 'notfound');
b.send({ t: 'lookup' });
await b.until((x) => x.t === 'notfound');
ok('lookup finds a name (online flag) and answers notfound for an unknown or empty one');

// 6. only a device that owns its id can set a name: a wrong key cannot touch another device's name
const imposter = client(730000001);
await imposter.open;
imposter.send({ t: 'register', id: 730000001, key: crypto.randomBytes(16).toString('hex'), alias: 'mine-now' });
const e = await imposter.until((m) => m.t === 'error');
assert.equal(e.code, 'id_taken');
b.send({ t: 'lookup', alias: 'mine-now' });
await b.until((x) => x.t === 'notfound');
ok('the key still guards the id: a wrong key cannot claim or change a name');

// 7. changing a name releases the old one
b.send({ t: 'alias', alias: 'bee-device' });
let m = await b.until((x) => x.t === 'alias');
assert.equal(m.alias, 'bee-device'); assert.equal(m.error, undefined);
await reg(c, { alias: 'ahmad-pc' }).then((x) => assert.equal(x.alias_error, 'taken'));
b.send({ t: 'alias', alias: 'bee-two' });
await b.until((x) => x.t === 'alias');
b.send({ t: 'lookup', alias: 'bee-device' });
await b.until((x) => x.t === 'notfound');
c.send({ t: 'alias', alias: 'bee-device' });
m = await c.until((x) => x.t === 'alias');
assert.equal(m.alias, 'bee-device', 'the released name is free for somebody else');
ok('changing a name frees the old one');

// 8. clearing a name
c.send({ t: 'alias', alias: '' });
m = await c.until((x) => x.t === 'alias');
assert.equal(m.alias, null);
a2.send({ t: 'lookup', alias: 'bee-device' });
await a2.until((x) => x.t === 'notfound');
ok('an empty name releases it');

// 9. the name survives a reconnect and shows in `registered` even when the client does not repeat it
b.ws.close(); await new Promise((x) => setTimeout(x, 50));
const b2 = client(730000002); b2.key = b.key;
r = await reg(b2);
assert.equal(r.alias, 'bee-two');
ok('the name belongs to the id: a later register shows it');

// 10. offline owner
a2.ws.close(); await new Promise((x) => setTimeout(x, 50));
b2.send({ t: 'lookup', alias: 'ahmad-pc' });
f = await b2.until((x) => x.t === 'found');
assert.equal(f.online, false);
ok('lookup says offline for a name whose device is not connected');

// 11. rate limit + must be registered
const raw = client(730000009);
await raw.open;
raw.send({ t: 'lookup', alias: 'ahmad-pc' });
assert.equal((await raw.until((x) => x.t === 'error')).code, 'not_registered');
for (let i = 0; i < 25; i++) b2.send({ t: 'lookup', alias: 'zzz-' + i });
const lim = await b2.until((x) => x.t === 'error' && x.code === 'rate_limited');
assert.ok(lim);
ok('lookup needs a registered device and is rate limited');

// 12. the names are saved to disk
await new Promise((x) => setTimeout(x, 800));
const saved = JSON.parse(fs.readFileSync(path.join(dir, 'aliases.json'), 'utf8'));
assert.equal(saved['ahmad-pc'], 730000001); assert.equal(saved['bee-two'], 730000002);
ok('names are kept in aliases.json beside keys.json');

// 13. names that are also property names of every object are ordinary names (no inherited «taken» / «found»)
const d = client(730000004); await reg(d);
for (const odd of ['constructor', 'tostring', 'valueof', 'hasownproperty', '__proto__x', 'prototype']) {
  d.send({ t: 'lookup', alias: odd });
  await d.until((x) => x.t === 'notfound');
}
d.send({ t: 'alias', alias: 'constructor' });
m = await d.until((x) => x.t === 'alias');
assert.equal(m.alias, 'constructor'); assert.equal(m.error, undefined, 'a name like «constructor» is free like any other');
c.send({ t: 'alias', alias: 'Constructor' });
m = await c.until((x) => x.t === 'alias');
assert.equal(m.error, 'taken');
ok('names that look like object properties are plain names');

// 14. look-alike names (only . _ - or the hamza forms differ) cannot be taken by somebody else
d.send({ t: 'alias', alias: 'ahmad.pc' });
assert.equal((await d.until((x) => x.t === 'alias')).error, 'taken', 'ahmad.pc looks like ahmad-pc');
d.send({ t: 'alias', alias: 'ahmad_pc' });
assert.equal((await d.until((x) => x.t === 'alias')).error, 'taken');
c.send({ t: 'alias', alias: 'أحمد' });
assert.equal((await c.until((x) => x.t === 'alias')).error, undefined);
d.send({ t: 'alias', alias: 'احمد' });
assert.equal((await d.until((x) => x.t === 'alias')).error, 'taken', 'plain alef looks like the hamza form');
d.send({ t: 'alias', alias: 'إحمد' });
assert.equal((await d.until((x) => x.t === 'alias')).error, 'taken', 'hamza forms of alef look the same');
ok('names that only differ in . _ - or the hamza of alef are refused');

for (const x of [a2, b2, c, d, raw, imposter]) x.ws.close();
server.close();
console.log('accounts: all passed');
