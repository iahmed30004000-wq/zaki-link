// The direct (P2P) path must give up when it stops carrying the picture, even though its control channel still pings.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
createRequire(import.meta.url)('../../app/ui/p2p.js');
const Direct = globalThis.ZLDirect;

function rig({ role = 'viewer', answer = () => true } = {}) {
  let now = 0;
  const intervals = new Set(), timeouts = new Set();
  const timers = {
    setTimeout: (f, ms) => { const h = { f, at: now + ms }; timeouts.add(h); return h; }, clearTimeout: (h) => timeouts.delete(h),
    setInterval: (f, ms) => { const h = { f, ms, at: now + ms }; intervals.add(h); return h; }, clearInterval: (h) => intervals.delete(h),
  };
  const channels = {};
  class PC {
    createDataChannel(label) { return (channels[label] = { label, readyState: 'open', bufferedAmount: 0, send() {}, close() {} }); }
    createOffer() { return new Promise(() => {}); }
    close() {}
  }
  const r = { signals: [], asked: 0, frames: 0 };
  r.d = new Direct({ role, RTCPeerConnection: PC, timers, now: () => now, registry: { count: 0 }, signal: (m) => r.signals.push(m),
    onMediaMessage: () => { r.frames++; }, onMediaIdle: () => { r.asked++; return answer(r); } });
  r.d.start();
  // advance in 1 s steps, the peer answering our pings all along
  r.run = (secs, each) => {
    for (let i = 0; i < secs; i++) {
      now += 1000;
      channels.ctl?.onmessage?.({ data: '{"t":"p2p","k":"pong"}' });
      each?.(i);
      for (const h of [...intervals]) if (h.at <= now) { h.at = now + h.ms; h.f(); }
      for (const h of [...timeouts]) if (h.at <= now) { timeouts.delete(h); h.f(); }
    }
  };
  r.frame = () => channels.media.onmessage({ data: new Uint8Array([0, 1, 2, 3, 4, 5, 6]).buffer });
  return r;
}

// 1. frames keep coming: nothing is asked, the link stays
{
  const r = rig(); assert.equal(r.d.state, 'direct');
  r.run(60, () => r.frame());
  assert.equal(r.d.state, 'direct'); assert.equal(r.asked, 0);
}
// 2. a still screen: quiet, we ask, the frame arrives: the link stays
{
  const r = rig({ answer: (x) => { setTimeout(() => {}, 0); x.pending = true; return true; } });
  r.run(60, () => { if (r.pending) { r.pending = false; r.frame(); } });
  assert.equal(r.d.state, 'direct'); assert.ok(r.asked >= 5, `asked ${r.asked}`);
}
// 3. the media channel is stuck while pings still flow: back to the relay within seconds, then a long pause
{
  const r = rig(); r.frame(); let at = null;
  r.run(20, (i) => { if (at === null && r.d.state === 'relay') at = i; });
  assert.equal(r.d.state, 'relay'); assert.ok(at !== null && at <= 14, `fell back after ${at} s`);
  assert.equal(r.signals.at(-1).op, 'end'); assert.equal(r.signals.at(-1).reason, 'media-stalled');
  assert.equal(r.d.lastRetryDelay, 300000);
}
// 4. no picture can be expected (peer away, protected desktop): never judged
{
  const r = rig({ answer: () => false });
  r.run(90);
  assert.equal(r.d.state, 'direct');
}
console.log('p2p media watchdog: all checks passed');
process.exit(0);
