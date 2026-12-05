// The automatic quality drop (app/ui/adapt.js): when it comes on, when it never does, how it goes away.
// Pure logic on a fake clock, plus a run against the real flow control (flow.js) on simulated lines.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { QualityAdapt, lowered, canLower } = require('../../app/ui/adapt.js');
const { FrameFlow } = require('../../app/ui/flow.js');

const ok = (m) => console.log('ok  ' + m);

// ---- unit: a fake clock and hand-made inputs
function rig() {
  let now = 1_000_000;
  const a = new QualityAdapt({ now: () => now });
  return { a, at: () => now, advance: (ms) => { now += ms; } };
}
// one tick every 300 ms for `ms`, with `fpsIn` pictures a second sent, a skipped picture each tick if `skipping`, window `w`
function run(r, ms, { w = 2, fpsIn = 3, skipping = true } = {}) {
  const events = [];
  let sentCarry = 0;
  for (let t = 0; t < ms; t += 300) {
    r.advance(300);
    sentCarry += fpsIn * 0.3;
    while (sentCarry >= 1) { r.a.sent(); sentCarry -= 1; }
    if (skipping) r.a.wanted();
    const ev = r.a.tick(w);
    if (ev) events.push({ ev, after: t + 300 });
  }
  return events;
}

{ // slow line: window 2, 3 pictures a second, pictures skipped -> on, but only after 5 s
  const r = rig();
  const e = run(r, 12_000);
  assert.equal(e.length, 1);
  assert.equal(e[0].ev, 'on');
  assert.ok(e[0].after >= 5000 && e[0].after <= 5700, `came on after ${e[0].after} ms`);
  assert.equal(r.a.active, true);
  ok('slow line: on after 5 s');
}
{ // not for a shorter dip
  const r = rig();
  assert.deepEqual(run(r, 4000), []);
  assert.deepEqual(run(r, 3000, { fpsIn: 15, skipping: false, w: 6 }), []);       // recovered: the timer starts over
  assert.deepEqual(run(r, 4000), []);
  ok('a dip shorter than 5 s changes nothing');
}
{ // a still screen: window may stay at 2, no pictures at all, nothing skipped -> never
  const r = rig();
  assert.deepEqual(run(r, 60_000, { fpsIn: 0, skipping: false }), []);
  assert.deepEqual(run(r, 60_000, { fpsIn: 1, skipping: false }), []);
  ok('still screen (nothing skipped): never');
}
{ // busy screen on a fast line: window grew, many pictures -> never
  const r = rig();
  assert.deepEqual(run(r, 60_000, { w: 8, fpsIn: 15, skipping: true }), []);
  assert.deepEqual(run(r, 60_000, { w: 2, fpsIn: 12, skipping: true }), [], 'enough pictures per second even with a small window');
  assert.deepEqual(run(r, 60_000, { w: 6, fpsIn: 2, skipping: true }), [], 'a wide window is not "slow"');
  ok('fast line / wide window / 6+ fps: never');
}
{ // not eligible (already on the smallest settings): never
  const r = rig(); r.a.eligible = false;
  assert.deepEqual(run(r, 60_000), []);
  ok('already at the smallest settings: never');
}
const SLOW = { w: 2, fpsIn: 3, skipping: true }, FAST = { w: 10, fpsIn: 15, skipping: false };
{ // stays on for 60 s whatever happens meanwhile, then off; slow again -> on again, now for twice as long
  const r = rig();
  assert.equal(run(r, 5_700, SLOW)[0].ev, 'on');
  assert.deepEqual(run(r, 50_000, FAST), [], 'still on after 50 s');
  const e2 = run(r, 12_000, FAST);
  assert.equal(e2[0].ev, 'off', 'off after the hold');
  assert.equal(r.a.active, false);
  assert.equal(run(r, 8_000, SLOW).at(-1).ev, 'on', 'slow again: on again');
  assert.deepEqual(run(r, 100_000, FAST), [], 'second time it holds longer than 100 s');
  assert.equal(run(r, 40_000, FAST)[0].ev, 'off');
  ok('holds 60 s, then 120 s');
}
{ // the hold falls back to 60 s after 10 quiet minutes
  const r = rig();
  run(r, 5_700, SLOW); run(r, 62_000, FAST); run(r, 8_000, SLOW);   // on, off, on (hold is now 120 s)
  run(r, 125_000, FAST);                                            // off
  run(r, 11 * 60_000, FAST);
  assert.equal(run(r, 8_000, SLOW).at(-1).ev, 'on');
  const e = run(r, 70_000, FAST);
  assert.equal(e[0]?.ev, 'off', 'back to a 60 s hold');
  ok('hold resets after a quiet spell');
}
{ // the person picks a quality: stand down at once, and do not come back for a while
  const r = rig();
  run(r, 6_000);
  assert.equal(r.a.reset(), true, 'told it was on');
  assert.equal(r.a.active, false);
  assert.deepEqual(run(r, 100_000), [], 'cool-down: no new drop for 2 minutes');
  assert.equal(run(r, 40_000).at(-1)?.ev, 'on', 'after the cool-down it may come back');
  const r2 = rig();
  assert.equal(r2.a.reset(), false, 'was not on');
  ok('own choice: off at once, cool-down 2 min');
}
{ // lowered / canLower
  const speed = { fps: 15, quality: 40, scale: 0.5 };
  assert.deepEqual(lowered({ monitor: 1, fps: 24, quality: 55, scale: 0.75 }, speed), { monitor: 1, fps: 15, quality: 40, scale: 0.5 });
  assert.deepEqual(lowered({ monitor: 0, fps: 2, quality: 55, scale: 0.75 }, speed), { monitor: 0, fps: 2, quality: 40, scale: 0.5 }, 'a background tab keeps its 2 fps');
  assert.deepEqual(lowered({ fps: 10, quality: 20, scale: 0.25 }, speed), { fps: 10, quality: 20, scale: 0.25 }, 'never above what was asked');
  assert.equal(canLower({ fps: 15, quality: 40, scale: 0.5 }, speed), false);
  assert.equal(canLower({ fps: 30, quality: 80, scale: 1 }, speed), true);
  assert.equal(canLower(null, speed), false);
  ok('lowered() never raises anything; canLower()');
}

// ---- integration: the real flow control on a simulated line, the real adapt rule on top
// `rate` bytes/s up, `delay` ms each way. The host makes `fps` pictures a second of `frame` bytes (balanced) or `small` bytes (speed).
function sim({ rate, delay = 60, frame, small, fps, secs = 120, still = null }) {
  let now = 0;
  const flow = new FrameFlow({ now: () => now, fps });
  const aq = new QualityAdapt({ now: () => now });
  const events = [];
  const at = (t, fn) => events.push({ at: t, fn });
  let lineFree = 0, want = false, seq = 0;
  const arrivals = [], changes = [];
  const send = () => {
    const len = (aq.active ? small : frame) + (seq++ % 7);
    flow.onSent(len); aq.sent();
    const start = Math.max(now, lineFree), done = start + (len / rate) * 1000; lineFree = done;
    at(done + delay, () => { arrivals.push({ t: now, small: len < frame / 2 }); at(now + delay, () => { flow.onAck(len); if (want && flow.canSend()) { want = false; at(now + 30, tick); } }); });
  };
  const tick = () => { if (flow.canSend()) send(); else { want = true; aq.wanted(); } };
  const period = () => 1000 / (aq.active ? 15 : fps);
  let next = 0;
  at(0, function gen() {
    if (!(still && now >= still.from && now < still.to)) tick();
    next = now + period(); at(next, gen);
  });
  const watch = () => { const ev = aq.tick(flow.w); if (ev) changes.push({ t: now, ev }); at(now + 300, watch); };
  at(300, watch);
  while (events.length) {
    events.sort((a, b) => a.at - b.at);
    const e = events.shift();
    if (e.at > secs * 1000) break;
    now = e.at; e.fn();
  }
  const fpsBetween = (a, b) => arrivals.filter((x) => x.t >= a && x.t < b).length / ((b - a) / 1000);
  return { changes, fpsBetween, arrivals, aq };
}

{ // 150 KB balanced pictures over 200 KB/s up: ~1.3 pictures/s. The drop comes on and 40 KB pictures give several times more.
  const r = sim({ rate: 200_000, frame: 150_000, small: 40_000, fps: 24 });
  const first = r.changes[0];
  assert.ok(first && first.ev === 'on' && first.t >= 5000 && first.t < 20_000, JSON.stringify(r.changes));
  const before = r.fpsBetween(500, first.t), after = r.fpsBetween(first.t + 8_000, 55_000);
  assert.ok(after > before * 2, `fps ${before.toFixed(1)} -> ${after.toFixed(1)}`);
  assert.ok(r.changes.some((c) => c.ev === 'off' && c.t > 60_000), 'tries the chosen quality again after the hold');
  ok(`slow upload: on at ${(first.t / 1000).toFixed(1)} s, ${before.toFixed(1)} -> ${after.toFixed(1)} pictures/s`);
}
{ // a fast line never triggers it
  const r = sim({ rate: 5_000_000, frame: 150_000, small: 40_000, fps: 24 });
  assert.deepEqual(r.changes, []);
  ok('fast line: never');
}
{ // a still screen on a slow line (nothing to send for 40 s) does not trigger it either
  const r = sim({ rate: 200_000, frame: 150_000, small: 40_000, fps: 24, secs: 60, still: { from: 0, to: 60_000 } });
  assert.deepEqual(r.changes, []);
  ok('still screen on a slow line: never');
}
{ // a middling line that already carries 6+ pictures a second: no drop
  const r = sim({ rate: 1_200_000, frame: 150_000, small: 40_000, fps: 24, secs: 60 });
  assert.deepEqual(r.changes, []);
  ok('8 pictures/s through a small window: never');
}

console.log('quality drop: all checks passed');
