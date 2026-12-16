// The voice-chat consent state machine (app/ui/voice.js, ZLVoice.Call): nobody's microphone opens without a yes.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const V = createRequire(import.meta.url)('../../app/ui/voice.js');

// a fake clock so the 30 s timeouts are testable
function clock() {
  let now = 0; const q = [];
  return {
    set: (f, ms) => { const h = { f, at: now + ms }; q.push(h); return h; },
    clear: (h) => { const i = q.indexOf(h); if (i >= 0) q.splice(i, 1); },
    advance: (ms) => { now += ms; for (const h of q.filter((x) => x.at <= now)) { q.splice(q.indexOf(h), 1); h.f(); } },
  };
}
function mk() {
  const out = { sent: [], ev: [] }, c = clock();
  const call = new V.Call({ send: (m) => out.sent.push(m.op + (m.on === undefined ? '' : ':' + m.on)), emit: (e) => out.ev.push(e), timers: c });
  return { call, out, c, reset() { out.sent.length = 0; out.ev.length = 0; } };
}

// 1. I ask, the peer accepts -> both sides open their mic only now
{
  const a = mk();
  assert.equal(a.call.request(), true);
  assert.equal(a.call.state, 'asking');
  assert.deepEqual(a.out.sent, ['req']);
  assert.equal(a.call.active, false, 'asking is not talking: the mic stays closed');
  a.call.onMessage({ op: 'ok' });
  assert.equal(a.call.state, 'on');
  assert.deepEqual(a.out.ev, ['asking', 'start']);
  assert.equal(a.call.request(), false, 'already on');
}

// 2. the peer asks me: nothing opens until I accept; accepting answers ok
{
  const b = mk();
  b.call.onMessage({ op: 'req' });
  assert.equal(b.call.state, 'ringing');
  assert.equal(b.call.active, false);
  assert.deepEqual(b.out.sent, [], 'no automatic yes');
  assert.equal(b.call.accept(), true);
  assert.deepEqual(b.out.sent, ['ok']);
  assert.equal(b.call.state, 'on');
}

// 3. reject -> the asker is told, nothing opens
{
  const b = mk(); b.call.onMessage({ op: 'req' });
  assert.equal(b.call.reject(), true);
  assert.deepEqual(b.out.sent, ['no']);
  assert.equal(b.call.state, 'off');
  const a = mk(); a.call.request(); a.call.onMessage({ op: 'no' });
  assert.equal(a.call.state, 'off');
  assert.ok(a.out.ev.includes('denied'));
}

// 4. unsolicited ok / no / end / mute never start anything
{
  const a = mk();
  for (const op of ['ok', 'no', 'end', 'mute', 'zzz', undefined]) a.call.onMessage({ op, on: true });
  a.call.onMessage(null);
  assert.equal(a.call.state, 'off');
  assert.equal(a.call.active, false);
  assert.deepEqual(a.out.ev, []);
  // an 'ok' while only ringing must not skip my own decision
  const r = mk(); r.call.onMessage({ op: 'req' }); r.call.onMessage({ op: 'ok' });
  assert.equal(r.call.state, 'ringing');
}

// 5. both ask at once = both agree
{
  const a = mk(); a.call.request(); a.reset();
  a.call.onMessage({ op: 'req' });
  assert.equal(a.call.state, 'on');
  assert.deepEqual(a.out.sent, ['ok']);
  const r = mk(); r.call.onMessage({ op: 'req' }); r.reset();
  assert.equal(r.call.request(), true, 'asking while the peer is asking = accept');
  assert.equal(r.call.state, 'on');
  assert.deepEqual(r.out.sent, ['ok']);
}

// 6. timeouts: an unanswered ask ends and tells the peer; an unanswered ring declines
{
  const a = mk(); a.call.request(); a.c.advance(V.ASK_MS - 1);
  assert.equal(a.call.state, 'asking'); a.c.advance(1);
  assert.equal(a.call.state, 'off'); assert.deepEqual(a.out.sent, ['req', 'end']); assert.ok(a.out.ev.includes('timeout'));
  const b = mk(); b.call.onMessage({ op: 'req' }); b.c.advance(V.ASK_MS);
  assert.equal(b.call.state, 'off'); assert.deepEqual(b.out.sent, ['no']); assert.ok(b.out.ev.includes('missed'));
  // answering in time cancels the timer
  const c = mk(); c.call.request(); c.call.onMessage({ op: 'ok' }); c.c.advance(V.ASK_MS * 3);
  assert.equal(c.call.state, 'on');
}

// 7. stop / end / mute
{
  const a = mk(); a.call.request(); a.call.onMessage({ op: 'ok' }); a.reset();
  a.call.setMuted(true); assert.deepEqual(a.out.sent, ['mute:true']);
  a.call.onMessage({ op: 'mute', on: true }); assert.equal(a.call.peerMuted, true);
  a.call.onMessage({ op: 'mute', on: 'yes' }); assert.equal(a.call.peerMuted, false, 'only a real true counts');
  a.call.onMessage({ op: 'end' }); assert.equal(a.call.state, 'off');
  const off = mk(); off.call.setMuted(true); assert.deepEqual(off.out.sent, [], 'no mute chatter while off');
  const b = mk(); b.call.request(); b.reset();
  assert.equal(b.call.stop(), true); assert.deepEqual(b.out.sent, ['end'], 'cancelling an ask tells the peer');
  assert.equal(b.call.stop(), false);
  const c = mk(); c.call.onMessage({ op: 'req' }); c.call.onMessage({ op: 'end' });
  assert.equal(c.call.state, 'off'); assert.ok(c.out.ev.includes('missed'), 'the asker gave up before I answered');
  assert.equal(c.call.accept(), false); assert.deepEqual(c.out.sent, []);
}

// 8. a peer that restarts its side while I am on gets an ok, and I stay on
{
  const a = mk(); a.call.request(); a.call.onMessage({ op: 'ok' }); a.reset();
  a.call.onMessage({ op: 'req' });
  assert.equal(a.call.state, 'on'); assert.deepEqual(a.out.sent, ['ok']);
}

console.log('voice state machine: all checks passed');

// 9. the call keeps the page alive behind other windows: a Web Lock is held exactly while a call is on, and a suspended sound is resumed
{
  const held = []; let released = 0;
  const realNav = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { locks: { request: (name, f) => { held.push(name); return f().then(() => { released++; }); } } } });
  let resumed = 0, ctxObj;
  globalThis.AudioContext = class { constructor() { this.state = 'suspended'; ctxObj = this; } createGain() { return { connect() {} }; } get destination() { return {}; } resume() { resumed++; this.state = 'running'; return Promise.resolve(); } close() {} };
  try {
    let on = true;
    const eng = new V.Engine({ sessions: () => (on ? [{ id: 1, voice: { active: true } }] : []), sendBin: () => true, onMicError() {} });
    eng._openMic = async () => {};          // no real microphone here
    await eng.sync();
    assert.deepEqual(held, ['zl-voice-call'], 'a lock is held while the call is on');
    await eng.sync();
    assert.equal(held.length, 1, 'only one lock, however often it syncs');
    ctxObj.state = 'suspended'; ctxObj.onstatechange();
    assert.equal(resumed, 3, 'a suspended sound is taken back while the call is on (two syncs + the state change)');
    on = false;
    await eng.sync();
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(released, 1, 'the lock is released when the call ends');
    eng.dispose();
    console.log('ok  the call holds a lock while on, resumes a suspended sound, releases at the end');
  } finally { if (realNav) Object.defineProperty(globalThis, 'navigator', realNav); delete globalThis.AudioContext; }
}
