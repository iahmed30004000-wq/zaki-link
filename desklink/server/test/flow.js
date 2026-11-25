// The picture flow control (app/ui/flow.js) against a simulated line: bounded lag on slow lines, full rate on good ones.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const { FrameFlow } = createRequire(import.meta.url)('../../app/ui/flow.js');

// host produces `fps` pictures a second; the line carries `rate` bytes/s with `delay` ms each way
function sim({ rate, delay, frame, fps, secs = 30, loss = 0, rateAt = null, legacy = false, vary = 0 }) {
  let now = 0;
  const flow = new FrameFlow({ now: () => now, fps });
  const events = [];
  const at = (t, fn) => events.push({ at: t, fn });
  let lineFree = 0, want = false, seq = 0, buffered = 0;
  const lat = [], arrivals = [];
  let rnd = 12345; const rand = () => (rnd = (rnd * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  const send = () => {
    const R = rateAt && now >= rateAt.t ? rateAt.rate : rate;
    const len = Math.round(frame * (1 + vary * (rand() - 0.5))) + (seq++ % 7);
    const made = now;
    if (!legacy) flow.onSent(len); else buffered += len;
    const start = Math.max(now, lineFree), done = start + (len / R) * 1000; lineFree = done;
    if (legacy) at(done, () => { buffered -= len; });
    if (rand() < loss) return;
    at(done + delay, () => {
      lat.push({ t: now, l: now - made }); arrivals.push(now);
      at(now + delay, () => { if (!legacy) { flow.onAck(len); if (want && flow.canSend()) { want = false; at(now + 30, tick); } } });
    });
  };
  const tick = () => { if (legacy ? buffered <= 1_000_000 : flow.canSend()) send(); else want = true; };
  for (let t = 0; t < secs * 1000; t += 1000 / fps) at(t, tick);
  while (events.length) {
    let k = 0; for (let i = 1; i < events.length; i++) if (events[i].at < events[k].at) k = i;
    const e = events.splice(k, 1)[0]; if (e.at > secs * 1000 + 5000) break; now = e.at; e.fn();
  }
  const tail = lat.filter((x) => x.t > secs * 500).map((x) => x.l).sort((a, b) => a - b);
  const p = (q) => (tail.length ? Math.round(tail[Math.min(tail.length - 1, Math.floor(tail.length * q))]) : Infinity);
  const fpsOut = arrivals.filter((t) => t > secs * 500 && t <= secs * 1000).length / (secs / 2);
  return { fps: fpsOut, p95: p(0.95), lat };
}
const K = 1024;
const check = (name, r, maxP95, minFps) => {
  assert.ok(r.p95 <= maxP95, `${name}: lag p95 ${r.p95} ms > ${maxP95}`);
  assert.ok(r.fps >= minFps, `${name}: ${r.fps.toFixed(1)} fps < ${minFps}`);
  console.log(`ok  ${name}: lag p95 ${r.p95} ms, ${r.fps.toFixed(1)} fps`);
};

const old = sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15, legacy: true });
assert.ok(old.p95 > 3000, 'the model reproduces the old rule piling up seconds of lag');
check('upload 200 KB/s', sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15 }), 1200, 4.5);
check('upload 100 KB/s', sim({ rate: 100 * K, delay: 50, frame: 35 * K, fps: 15 }), 1500, 2);
check('upload 200 KB/s, uneven frames', sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15, vary: 1.2 }), 1500, 3);
check('fast line', sim({ rate: 5000 * K, delay: 50, frame: 35 * K, fps: 15 }), 150, 14);
check('fast but far (200 ms each way)', sim({ rate: 5000 * K, delay: 200, frame: 35 * K, fps: 15 }), 450, 14);
check('30 fps, 150 KB frames', sim({ rate: 8000 * K, delay: 50, frame: 150 * K, fps: 30 }), 150, 28);
check('20% of frames lost', sim({ rate: 2000 * K, delay: 50, frame: 35 * K, fps: 15, loss: 0.2 }), 200, 9);
{
  const r = sim({ rate: 2000 * K, delay: 50, frame: 35 * K, fps: 15, rateAt: { t: 10000, rate: 150 * K } });
  const later = r.lat.filter((x) => x.t > 14000).map((x) => x.l);
  assert.ok(Math.max(...later) < 1500, `after a sudden slowdown the lag settles: ${Math.round(Math.max(...later))} ms`);
  console.log(`ok  sudden slowdown: worst lag 4 s after it ${Math.round(Math.max(...later))} ms`);
}
// unit behaviour
{
  let now = 0; const f = new FrameFlow({ now: () => now });
  f.onAck(123);                                          // an ack for nothing is ignored
  assert.equal(f.flight.length, 0);
  assert.ok(f.canSend()); f.onSent(10); assert.ok(f.canSend()); f.onSent(11); assert.ok(!f.canSend(), 'starts with two in the air');
  now = 100; f.onAck(11);                                // the first one was dropped on the way: both settled
  assert.equal(f.flight.length, 0);
  f.onSent(1); f.onSent(2); f.flush(); assert.ok(f.canSend(), 'a refresh clears the air');
  f.onSent(5); f.onSent(6); f.onSent(7); now = 100_000; assert.ok(f.canSend()); assert.ok(f.lost >= 3, 'never acknowledged pictures are written off');
  for (let i = 0; i < 100; i++) f.onSent(i); assert.ok(f.flight.length <= 64, 'bounded');
}
console.log('frame flow: all checks passed');
