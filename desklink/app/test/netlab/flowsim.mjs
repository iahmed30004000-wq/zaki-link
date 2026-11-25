// Design check for the proposed frame flow control (delay-based window, acks by frame length).
// Not product code: a model of the algorithm + a simulated line, to make sure the numbers in the plan are reachable.
class FrameFlow {
  constructor(now) { this.now = now; this.flight = []; this.w = 2; this.buckets = [Infinity, Infinity]; this.bucketAt = 0; this.base = Infinity; this.hold = 0; this.lost = 0; this.lastAckAt = 0; this.fps = 15; }
  get wMax() { if (!isFinite(this.base)) return 2; if (this.base > 1000) return 1; return Math.min(30, Math.max(3, 2 + Math.ceil(1.5 * this.fps * this.base / 1000))); }
  canSend() {
    const t = this.now();
    const dead = isFinite(this.base) ? Math.max(3000, 5 * this.base) : 5000;
    while (this.flight.length && t - this.flight[0].t > dead) { this.flight.shift(); this.lost++; this.w = 1; this.hold = t + 1000; }
    return this.flight.length < Math.floor(this.w);
  }
  onSent(len) { this.flight.push({ len, t: this.now() }); if (this.flight.length > 64) this.flight.shift(); }
  onAck(len) {
    const t = this.now();
    const i = this.flight.findIndex((f) => f.len === len);
    if (i < 0) return;
    const f = this.flight[i]; this.flight.splice(0, i + 1);
    const rtt = t - f.t; this.lastAckAt = t;
    if (t - this.bucketAt > 10000) { this.buckets = [this.buckets[1], Infinity]; this.bucketAt = t; }
    this.buckets[1] = Math.min(this.buckets[1], rtt);
    this.base = Math.min(this.buckets[0], this.buckets[1]);
    const q = rtt - this.base;
    if (q > Q_HIGH) this._shrink(t);
    else if (q < Q_LOW && t >= this.hold) this.w = Math.min(this.wMax, this.w + 1);
    if (this.w > this.wMax) this.w = this.wMax;
  }
  _shrink(t) { if (t < this.hold) return; this.w = Math.max(1, this.w * 0.5); this.hold = t + Math.max(1500, 4 * (isFinite(this.base) ? this.base : 300)); }
}
let Q_LOW = 80, Q_HIGH = 250;

function sim({ rate, delay, frame, fps, secs = 30, loss = 0, rateAt = null, legacy = false, vary = 0 }) {
  let now = 0; const flow = new FrameFlow(() => now); flow.fps = fps;
  const events = [];                      // {at, fn}
  const at = (t, fn) => events.push({ at: t, fn });
  let lineFree = 0, want = false, seq = 0, buffered = 0;
  const lat = [], arrivals = [];
  let rnd = 12345; const rand = () => (rnd = (rnd * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  const send = () => {
    const R = (rateAt && now >= rateAt.t) ? rateAt.rate : rate;
    const len = Math.round(frame * (1 + vary * (rand() - 0.5))) + (seq++ % 7);   // sizes differ slightly, like real frames
    const made = now;
    if (!legacy) flow.onSent(len); else buffered += len;
    const start = Math.max(now, lineFree); const done = start + (len / R) * 1000; lineFree = done;
    if (legacy) at(done, () => { buffered -= len; });
    if (rand() < loss) return;             // dropped on the way: no arrival, no ack
    at(done + delay, () => { lat.push({ t: now, l: now - made }); arrivals.push(now); at(now + delay, () => { if (!legacy) { flow.onAck(len); if (want && flow.canSend()) { want = false; at(now + 30, tick1); } } }); });
  };
  const tick1 = () => { if (legacy ? buffered <= 1_000_000 : flow.canSend()) send(); else want = true; };
  for (let t = 0; t < secs * 1000; t += 1000 / fps) at(t, tick1);
  while (events.length) {
    let k = 0; for (let i = 1; i < events.length; i++) if (events[i].at < events[k].at) k = i;
    const e = events.splice(k, 1)[0]; if (e.at > secs * 1000 + 5000) break; now = e.at; e.fn();
  }
  const tail = lat.filter((x) => x.t > secs * 500).map((x) => x.l).sort((a, b) => a - b);
  const p = (q) => Math.round(tail[Math.min(tail.length - 1, Math.floor(tail.length * q))] ?? -1);
  const fpsOut = arrivals.filter((t) => t > secs * 500 && t <= secs * 1000).length / (secs / 2);
  return { fps: +fpsOut.toFixed(1), p50: p(.5), p95: p(.95), max: Math.round(tail.at(-1) ?? -1), w: +flow.w.toFixed(1), lost: flow.lost, lat };
}
const show = (name, r) => console.log(name.padEnd(46), `fps ${String(r.fps).padStart(5)}  latency p50 ${String(r.p50).padStart(6)} p95 ${String(r.p95).padStart(6)} max ${String(r.max).padStart(6)} ms  window ${r.w}  lost ${r.lost}`);
const K = 1024;
show('OLD rule  : uplink 200 KB/s, 35 KB frames', sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15, legacy: true }));
show('NEW       : uplink 200 KB/s, 35 KB frames', sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15 }));
show('NEW       : uplink 200 KB/s, 35 KB +-60%', sim({ rate: 200 * K, delay: 50, frame: 35 * K, fps: 15, vary: 1.2 }));
show('NEW       : uplink 100 KB/s, 35 KB frames', sim({ rate: 100 * K, delay: 50, frame: 35 * K, fps: 15 }));
show('NEW       : uplink 60 KB/s, 200 KB frames', sim({ rate: 60 * K, delay: 50, frame: 200 * K, fps: 30 }));
show('NEW       : fast line 5 MB/s, 100 ms away', sim({ rate: 5000 * K, delay: 50, frame: 35 * K, fps: 15 }));
show('NEW       : fast line, 400 ms away (VPN)', sim({ rate: 5000 * K, delay: 200, frame: 35 * K, fps: 15 }));
show('NEW       : fast line, 30 fps 150 KB frames', sim({ rate: 8000 * K, delay: 50, frame: 150 * K, fps: 30 }));
show('NEW       : 20% of frames lost on the way', sim({ rate: 2000 * K, delay: 50, frame: 35 * K, fps: 15, loss: 0.2 }));
show('NEW       : 60% lost (extreme)', sim({ rate: 2000 * K, delay: 50, frame: 35 * K, fps: 15, loss: 0.6 }));
{ const r = sim({ rate: 2000 * K, delay: 50, frame: 35 * K, fps: 15, secs: 30, rateAt: { t: 10000, rate: 150 * K } });
  const after = r.lat.filter((x) => x.t > 14000).map((x) => x.l); const first = r.lat.filter((x) => x.t > 10000 && x.t <= 14000).map((x) => x.l);
  console.log('NEW       : line drops 2 MB/s -> 150 KB/s at 10 s'.padEnd(46), `worst in the first 4 s after: ${Math.round(Math.max(...first))} ms, worst later: ${Math.round(Math.max(...after))} ms, fps ${r.fps}`); }
