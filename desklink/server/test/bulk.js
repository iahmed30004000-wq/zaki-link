// Chunked acknowledged transfer of a copied picture (app/ui/bulk.js).
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const B = createRequire(import.meta.url)('../../app/ui/bulk.js');

function rig({ input = false, limits = { clipimg: 1_500_000 }, accept = true } = {}) {
  let now = 0; const timers = new Set();
  const t = { set: (f, ms) => { const h = { f, at: now + ms }; timers.add(h); return h; }, clear: (h) => timers.delete(h) };
  const q = [];                                   // the line: ordered, delivered when stepped
  const r = { delivered: [], maxInAir: 0, ends: [], cancels: 0, pieces: 0 };
  let sender = null;
  const receiver = new B.Receiver({
    sendJson: (m) => q.push(() => { if (m.op === 'ack') sender?.onAck(m.got); if (m.op === 'cancel') { r.cancels++; sender?.cancel(false); } }),
    accept: () => accept, deliver: (kind, buf) => r.delivered.push([kind, buf]), now: () => now,
  }, limits);
  r.send = (bytes, kind = 'clipimg') => {
    sender = new B.Sender({
      sendJson: (m) => q.push(() => receiver.onMessage(m)),
      sendChunk: (msg) => { r.pieces++; const copy = msg.slice(); q.push(() => receiver.onChunk(copy)); },
      blocked: () => false, recentInput: () => input, now: () => now, timers: t,
    }, 7, bytes, kind, (ok) => r.ends.push(ok));
    return sender;
  };
  r.run = (steps = 100000, deliver = true) => {
    for (let i = 0; i < steps; i++) {
      if (sender && !sender.done) r.maxInAir = Math.max(r.maxInAir, sender.offset - sender.acked);
      if (deliver && q.length) q.shift()(); else { now += 50; for (const h of [...timers]) if (h.at <= now) { timers.delete(h); h.f(); } }
      if (!q.length && !timers.size) break;
    }
  };
  r.receiver = receiver; r.now = () => now; r.tick = (ms) => { now += ms; };
  return r;
}
const data = (n) => Uint8Array.from({ length: n }, (_, i) => (i * 31) & 255);

// 1. whole content arrives identical, never more than the window in the air
{
  const r = rig(), src = data(1_500_000);
  r.send(src); r.run();
  assert.equal(r.delivered.length, 1); assert.equal(r.delivered[0][0], 'clipimg');
  assert.ok(Buffer.from(r.delivered[0][1]).equals(Buffer.from(src)));
  assert.ok(r.maxInAir <= B.WINDOW, `in air ${r.maxInAir}`); assert.deepEqual(r.ends, [true]);
  console.log('ok  content identical, at most 64 KB unacknowledged');
}
// 2. while the person moves the mouse: still finishes, one piece per turn
{
  const r = rig({ input: true }); r.send(data(200_000)); r.run();
  assert.equal(r.delivered.length, 1); console.log('ok  slowed by input, not starved');
}
// 3. refused: too big, unknown kind, not accepted
for (const [opts, kind, size] of [[{}, 'clipimg', 1_600_000], [{}, 'other', 10], [{ accept: false }, 'clipimg', 10]]) {
  const r = rig(opts); r.send(data(size), kind); r.run(200);
  assert.equal(r.delivered.length, 0); assert.ok(r.cancels >= 1); assert.deepEqual(r.ends, [false]);
}
console.log('ok  refuses oversize, unknown and unwanted data');
// 4. nobody answers: the sender gives up
{
  const r = rig(); const s = r.send(data(500_000));
  r.run(2000, false);
  assert.ok(s.done); assert.deepEqual(r.ends, [false]); console.log('ok  gives up after 30 s without progress');
}
// 5. a wrong offset or an oversize piece drops the transfer
{
  const r = rig();
  r.receiver.onMessage({ op: 'begin', x: 1, size: 100, kind: 'clipimg' });
  const bad = new Uint8Array(8 + 10); new DataView(bad.buffer).setUint32(0, 1); new DataView(bad.buffer).setUint32(4, 5);
  r.receiver.onChunk(bad);
  assert.equal(r.receiver.cur, null);
  r.receiver.onMessage({ op: 'begin', x: 2, size: 4, kind: 'clipimg' });
  const long = new Uint8Array(8 + 10); new DataView(long.buffer).setUint32(0, 2);
  r.receiver.onChunk(long);
  assert.equal(r.receiver.cur, null); assert.equal(r.delivered.length, 0); console.log('ok  bad pieces drop the transfer');
}
console.log('bulk transfer: all checks passed');
