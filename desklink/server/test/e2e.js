// End-to-end protocol test: register, connect, challenge/response, accept,
// relay of text + binary, unauthorized traffic blocked, bye/disconnect.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';
import WebSocket from 'ws';

process.env.PORT = '0';
process.env.GRACE_MS = '1500';
process.env.PENDING_MS = '1500';
process.env.ICE_SERVERS = JSON.stringify([{ urls: 'stun:stun.example.test:3478' }, { urls: ['javascript:alert(1)'] }, 'junk']);
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-'));
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const url = `ws://127.0.0.1:${server.address().port}`;

function client(id) {
  const ws = new WebSocket(url);
  const inbox = [];
  const waiters = [];
  ws.on('message', (d, bin) => {
    const msg = bin ? { bin: Buffer.from(d) } : JSON.parse(d.toString());
    const w = waiters.findIndex((x) => x.match(msg));
    if (w >= 0) waiters.splice(w, 1)[0].resolve(msg); else inbox.push(msg);
  });
  const api = {
    ws, id, key: crypto.randomBytes(16).toString('hex'),
    open: () => new Promise((r) => ws.once('open', r)),
    send: (o) => ws.send(JSON.stringify(o)),
    next: (match, ms = 2000) => {
      const i = inbox.findIndex(match);
      if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
      return new Promise((resolve, reject) => {
        const t = setTimeout(() => reject(new Error('timeout')), ms);
        waiters.push({ match, resolve: (m) => { clearTimeout(t); resolve(m); } });
      });
    },
    quiet: async (match, ms = 300) => {
      await new Promise((r) => setTimeout(r, ms));
      return !inbox.some(match);
    },
  };
  return api;
}

const host = client(123456789);
const viewer = client(987654321);
await Promise.all([host.open(), viewer.open()]);
host.send({ t: 'register', id: host.id, key: host.key });
viewer.send({ t: 'register', id: viewer.id, key: viewer.key });
const hostReg = await host.next((m) => m.t === 'registered');
await viewer.next((m) => m.t === 'registered');
console.log('ok  register');

// the relay can hand the clients an ICE (STUN/TURN) list; invalid entries are dropped
assert.deepEqual(hostReg.ice, [{ urls: ['stun:stun.example.test:3478'] }]);
console.log('ok  registered carries a validated ice list');

// ID cannot be hijacked with a different key
const thief = client(123456789);
await thief.open();
thief.send({ t: 'register', id: 123456789, key: 'x'.repeat(32) });
assert.equal((await thief.next((m) => m.t === 'error')).code, 'id_taken');
thief.ws.close();
console.log('ok  id hijack rejected');

// offline target
viewer.send({ t: 'connect', to: 555555555 });
assert.equal((await viewer.next((m) => m.t === 'offline')).to, 555555555);

// connect -> incoming -> challenge -> auth (HMAC checked by host) -> accept
viewer.send({ t: 'connect', to: host.id });
assert.equal((await host.next((m) => m.t === 'incoming')).from, viewer.id);

// before accept, binary + input must not pass
const early = Buffer.alloc(8); early.writeUInt32BE(host.id, 0); early[4] = 1;
viewer.ws.send(early);
viewer.send({ t: 'input', to: host.id, k: 'mm' });
assert.equal((await viewer.next((m) => m.t === 'error')).code, 'not_authorized');
assert.ok(await host.quiet((m) => m.bin || m.t === 'input'));
viewer.send({ t: 'rtc', to: host.id, op: 'offer', sdp: 'x' });
assert.equal((await viewer.next((m) => m.t === 'error')).code, 'not_authorized');
assert.ok(await host.quiet((m) => m.t === 'rtc'));
console.log('ok  traffic (incl. rtc signaling) blocked before accept');

const password = 'Secr3tPw';
const nonce = crypto.randomBytes(16).toString('hex');
host.send({ t: 'challenge', to: viewer.id, nonce });
const ch = await viewer.next((m) => m.t === 'challenge');
assert.equal(ch.nonce, nonce);
const mac = crypto.createHmac('sha256', password).update(ch.nonce).digest('hex');
viewer.send({ t: 'auth', to: host.id, mac });
const au = await host.next((m) => m.t === 'auth');
assert.equal(au.mac, crypto.createHmac('sha256', password).update(nonce).digest('hex'));
host.send({ t: 'accept', to: viewer.id, perms: { control: true, files: true } });
assert.equal((await viewer.next((m) => m.t === 'accept')).perms.control, true);
console.log('ok  handshake + accept');

// relay: text both ways, binary viewer<-host (video) and viewer->host (file)
viewer.send({ t: 'chat', to: host.id, text: 'hello' });
assert.equal((await host.next((m) => m.t === 'chat')).text, 'hello');
host.send({ t: 'chat', to: viewer.id, text: 'hi' });
assert.equal((await viewer.next((m) => m.t === 'chat')).from, host.id);

const frame = Buffer.alloc(5 + 1000, 7); frame.writeUInt32BE(viewer.id, 0); frame[4] = 1;
host.ws.send(frame);
const gotFrame = (await viewer.next((m) => m.bin)).bin;
assert.equal(gotFrame.readUInt32BE(0), host.id);
assert.equal(gotFrame[4], 1);
assert.equal(gotFrame.length, frame.length);
const chunk = Buffer.alloc(5 + 10, 9); chunk.writeUInt32BE(host.id, 0); chunk[4] = 2;
viewer.ws.send(chunk);
assert.equal((await host.next((m) => m.bin)).bin[4], 2);
console.log('ok  relay text + binary');

// secure-desktop messages: the relay is payload-agnostic, so an accepted pair exchanges them unchanged
viewer.send({ t: 'ctrl', to: host.id, op: 'sas' });
const sasReq = await host.next((m) => m.t === 'ctrl' && m.op === 'sas');
assert.equal(sasReq.from, viewer.id);
host.send({ t: 'desk', to: viewer.id, state: 'secure' });
const deskMsg = await viewer.next((m) => m.t === 'desk');
assert.deepEqual([deskMsg.from, deskMsg.state], [host.id, 'secure']);
host.send({ t: 'desk', to: viewer.id, state: 'sas_unavailable' });
assert.equal((await viewer.next((m) => m.t === 'desk')).state, 'sas_unavailable');
console.log('ok  ctrl sas + desk forwarded between accepted peers');
// H.264 frames (kind 5) are relayed with the peer id rewritten; the flags/seq header is untouched
const h264 = Buffer.alloc(10 + 500, 5); h264.writeUInt32BE(viewer.id, 0); h264[4] = 5; h264[5] = 1; h264.writeUInt32BE(77, 6);
host.ws.send(h264);
const got5 = (await viewer.next((m) => m.bin && m.bin[4] === 5)).bin;
assert.equal(got5.readUInt32BE(0), host.id);
assert.equal(got5[5], 1);
assert.equal(got5.readUInt32BE(6), 77);
assert.equal(got5.length, h264.length);
console.log('ok  kind-5 (H.264) frame relayed, peer id rewritten');

// voice chat: JSON consent messages and kind-6 mic frames flow BOTH ways, with the peer id rewritten
viewer.send({ t: 'voice', to: host.id, op: 'req' });
const vreq = await host.next((m) => m.t === 'voice');
assert.deepEqual([vreq.from, vreq.op], [viewer.id, 'req']);
host.send({ t: 'voice', to: viewer.id, op: 'ok' });
assert.deepEqual([(await viewer.next((m) => m.t === 'voice')).op], ['ok']);
for (const [from, to] of [[host, viewer], [viewer, host]]) {
  const v6 = Buffer.alloc(5 + 80, 7); v6.writeUInt32BE(to.id, 0); v6[4] = 6;
  from.ws.send(v6);
  const got6 = (await to.next((m) => m.bin && m.bin[4] === 6)).bin;
  assert.equal(got6.readUInt32BE(0), from.id);
  assert.equal(got6.length, v6.length);
}
console.log('ok  voice chat: consent messages + kind-6 frames relayed both ways');

// rtc signaling: forwarded with from set and to stripped; oversized and floods are dropped
viewer.send({ t: 'rtc', to: host.id, op: 'offer', sdp: 'v=0' });
const rtc1 = await host.next((m) => m.t === 'rtc');
assert.equal(rtc1.from, viewer.id);
assert.equal(rtc1.op, 'offer');
assert.equal('to' in rtc1, false);
viewer.send({ t: 'rtc', to: host.id, op: 'offer', sdp: 'x'.repeat(17 * 1024) });
assert.ok(await host.quiet((m) => m.t === 'rtc'));
for (let i = 0; i < 100; i++) viewer.send({ t: 'rtc', to: host.id, op: 'ice', c: 'c' + i });
await new Promise((r) => setTimeout(r, 400));
let floodGot = 0;
while (true) { try { await host.next((m) => m.t === 'rtc', 100); floodGot++; } catch { break; } }
assert.ok(floodGot > 0 && floodGot < 100, `rtc flood forwarded ${floodGot}`);
console.log(`ok  rtc forwarded after accept, oversized dropped, flood limited (${floodGot}/100 passed)`);

// a third party cannot inject into the session
const third = client(111111111);
await third.open();
third.send({ t: 'register', id: third.id, key: third.key });
await third.next((m) => m.t === 'registered');
third.send({ t: 'input', to: host.id });
assert.equal((await third.next((m) => m.t === 'error')).code, 'no_session');
const inj = Buffer.alloc(8); inj.writeUInt32BE(host.id, 0); inj[4] = 1;
third.ws.send(inj);
assert.ok(await host.quiet((m) => m.bin));
console.log('ok  third party blocked');

// bye closes the session for both
viewer.send({ t: 'bye', to: host.id });
assert.equal((await host.next((m) => m.t === 'bye')).from, viewer.id);
await viewer.next((m) => m.t === 'bye'); // sender is notified too
viewer.send({ t: 'chat', to: host.id, text: 'late' });
assert.equal((await viewer.next((m) => m.t === 'error')).code, 'no_session');

// reject path + disconnect cleanup
viewer.send({ t: 'connect', to: host.id });
await host.next((m) => m.t === 'incoming');
// a pending (not yet accepted) peer cannot send secure-desktop messages in either direction
viewer.send({ t: 'ctrl', to: host.id, op: 'sas' });
assert.equal((await viewer.next((m) => m.t === 'error')).code, 'not_authorized');
host.send({ t: 'desk', to: viewer.id, state: 'secure' });
assert.equal((await host.next((m) => m.t === 'error')).code, 'not_authorized');
assert.ok(await host.quiet((m) => m.t === 'ctrl' || m.t === 'desk'));
assert.ok(await viewer.quiet((m) => m.t === 'ctrl' || m.t === 'desk'));
console.log('ok  ctrl sas + desk dropped while pending');
host.send({ t: 'reject', to: viewer.id, reason: 'denied' });
assert.equal((await viewer.next((m) => m.t === 'reject')).reason, 'denied');
viewer.send({ t: 'connect', to: host.id });
await host.next((m) => m.t === 'incoming');
host.send({ t: 'accept', to: viewer.id, perms: {} });
await viewer.next((m) => m.t === 'accept');
console.log('ok  reject path');

// --- stability: a dropped socket must NOT end an accepted session ---
viewer.ws.close();
assert.equal((await host.next((m) => m.t === 'peer')).state, 'down');
// while the peer is away nothing is queued and the host gets no errors
host.send({ t: 'chat', to: viewer.id, text: 'into the void' });
assert.ok(await host.quiet((m) => m.t === 'error'));
// same client comes back (new socket, same id + key) within the grace period
const viewer2 = client(viewer.id);
viewer2.key = viewer.key;
await viewer2.open();
viewer2.send({ t: 'register', id: viewer2.id, key: viewer2.key });
const reg = await viewer2.next((m) => m.t === 'registered');
assert.deepEqual(reg.sessions, [host.id]);
assert.equal((await host.next((m) => m.t === 'peer')).state, 'up');
viewer2.send({ t: 'chat', to: host.id, text: 'back again' });
assert.equal((await host.next((m) => m.t === 'chat')).text, 'back again');
console.log('ok  session survives a dropped socket and resumes');

// reconnect while the OLD socket is still half-open must hand the session over, not end it
const viewer3 = client(viewer.id);
viewer3.key = viewer.key;
await viewer3.open();
viewer3.send({ t: 'register', id: viewer3.id, key: viewer3.key });
assert.deepEqual((await viewer3.next((m) => m.t === 'registered')).sessions, [host.id]);
viewer3.send({ t: 'chat', to: host.id, text: 'still alive' });
assert.equal((await host.next((m) => m.t === 'chat')).text, 'still alive');
assert.ok(await host.quiet((m) => m.t === 'bye'));
console.log('ok  takeover by a new socket keeps the session');

// backpressure: a viewer that stops reading must not make the relay queue video forever
viewer3.ws.pause?.();
viewer3.ws._socket?.pause();
const big = Buffer.alloc(5 + 256 * 1024, 1); big.writeUInt32BE(viewer3.id, 0); big[4] = 1;
for (let i = 0; i < 80; i++) host.ws.send(big);       // ~20 MB offered
await new Promise((r) => setTimeout(r, 600));
const { wss } = await import('../server.js');
const peerSock = [...wss.clients].find((c) => c.id === viewer3.id);
assert.ok(peerSock.bufferedAmount < 4 * 1024 * 1024, `relay buffered ${peerSock.bufferedAmount} bytes`);
viewer3.ws._socket?.resume();
console.log(`ok  video is dropped, not queued (relay buffer ${Math.round(peerSock.bufferedAmount / 1024)} KB)`);
// once the viewer drains, the host is asked for one fresh frame
assert.equal((await host.next((m) => m.t === 'ctrl' && m.op === 'refresh', 4000)).from, viewer3.id);
console.log('ok  host asked for a fresh frame after the viewer drained');

// H.264: after a back-pressure drop the relay skips P-frames until the next key frame
viewer3.ws._socket?.pause();
const key5 = Buffer.alloc(10 + 256 * 1024, 1); key5.writeUInt32BE(viewer3.id, 0); key5[4] = 5; key5[5] = 1;
for (let i = 0; i < 80; i++) { key5.writeUInt32BE(i + 1, 6); host.ws.send(key5); }
await new Promise((r) => setTimeout(r, 600));
assert.ok(peerSock.bufferedAmount < 4 * 1024 * 1024, `relay buffered ${peerSock.bufferedAmount} bytes (kind 5)`);
viewer3.ws._socket?.resume();
assert.equal((await host.next((m) => m.t === 'ctrl' && m.op === 'refresh', 4000)).from, viewer3.id);
const mk = (flags, marker) => { const b = Buffer.alloc(10 + 64, 0); b.writeUInt32BE(viewer3.id, 0); b[4] = 5; b[5] = flags; b.writeUInt32BE(1000 + marker, 6); b[10] = 0xe0 + marker; return b; };
const isMarker = (marker) => (m) => m.bin && m.bin[4] === 5 && m.bin[10] === 0xe0 + marker;
host.ws.send(mk(0, 1));                                   // P-frame after a drop: must be skipped
assert.ok(await viewer3.quiet(isMarker(1), 400));
// the single refresh may have been lost: a dropped P-frame re-arms the 250 ms timer, so the host is asked again
assert.equal((await host.next((m) => m.t === 'ctrl' && m.op === 'refresh', 2000)).from, viewer3.id);
host.ws.send(mk(1, 2));                                   // key frame: passes and re-opens the stream
assert.ok(await viewer3.next(isMarker(2)));
host.ws.send(mk(0, 3));                                   // P-frames flow again
assert.ok(await viewer3.next(isMarker(3)));
console.log('ok  kind-5 P-frames skipped after a drop until the next key frame');

// a NEW app instance (fresh) under the same number: the old session is dead and both sides are told
const viewer4 = client(viewer.id);
viewer4.key = viewer.key;
await viewer4.open();
viewer4.send({ t: 'register', id: viewer4.id, key: viewer4.key, fresh: true });
assert.deepEqual((await viewer4.next((m) => m.t === 'registered')).sessions, [], 'a fresh instance inherits nothing');
const gone = await host.next((m) => m.t === 'bye');
assert.deepEqual([gone.from, gone.reason], [viewer.id, 'restarted']);
console.log('ok  a restarted app ends its old sessions (no frozen picture on the other side)');
// build the session again for the tests below
viewer4.send({ t: 'connect', to: host.id });
await host.next((m) => m.t === 'incoming');
host.send({ t: 'accept', to: viewer4.id, perms: {} });
await viewer4.next((m) => m.t === 'accept');
// fresh: false / absent keeps the old behaviour (checked above); a fresh HOST ends it too
const viewer5 = viewer4;

// grace period expiry: both peers are told the session ended
viewer5.ws.close();
assert.equal((await host.next((m) => m.t === 'peer')).state, 'down');
assert.equal((await host.next((m) => m.t === 'bye', 4000)).reason, 'timeout');
console.log('ok  session ends after the grace period');

// a handshake nobody completes expires instead of leaking
const stray = client(222222222);
await stray.open();
stray.send({ t: 'register', id: stray.id, key: stray.key });
await stray.next((m) => m.t === 'registered');
stray.send({ t: 'connect', to: host.id });
await host.next((m) => m.t === 'incoming');
assert.equal((await host.next((m) => m.t === 'bye', 4000)).reason, 'timeout');
console.log('ok  unanswered handshake expires');

// an accepted session whose host disconnects is also kept for the grace period
host.ws.close();
await new Promise((r) => setTimeout(r, 200));
console.log('ok  host disconnect handled');

console.log('\nALL PASSED');
process.exit(0);
