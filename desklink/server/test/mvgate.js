// "More than one mouse" (app/ui/mv-gate.js): the host's decisions for several viewers on one PC. Pure logic.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const G = createRequire(import.meta.url)('../../app/ui/mv-gate.js');
const ok = (m) => console.log('ok  ' + m);

// defaults: OFF; every number has limits
assert.deepEqual(G.DEFAULTS, { enabled: false, max: 4, pointers: true, mode: 'ask', labels: true, touch: false });
assert.equal(G.limits.max(1), 2); assert.equal(G.limits.max(99), 8); assert.equal(G.limits.max('5'), 5);
assert.equal(G.limits.max(NaN), 4); assert.equal(G.limits.max(undefined), 4); assert.equal(G.limits.max(3.7), 4);
assert.equal(G.normMode('host'), 'host'); assert.equal(G.normMode('ask'), 'ask');
for (const bad of [undefined, null, 'x', 5, '']) assert.equal(G.normMode(bad), 'ask', 'unknown mode -> ask: ' + bad);
ok('defaults and limits');

// how many viewers: OFF = exactly one (as the session was before), ON = the number set (2..8)
assert.equal(G.maxViewers({ enabled: false, max: 3 }), 8, 'OFF: exactly as before this feature (the host has always served up to 8)');
assert.equal(G.maxViewers({ enabled: undefined, max: 3 }), 8, 'only a real true switches it on');
assert.equal(G.maxViewers({ enabled: 'true', max: 3 }), 8);
assert.equal(G.maxViewers({ enabled: true, max: 3 }), 3);
assert.equal(G.maxViewers({ enabled: true, max: 500 }), 8);
assert.equal(G.canAdmit({ enabled: false, max: 8, current: 0 }), true);
assert.equal(G.canAdmit({ enabled: false, max: 3, current: 1 }), true, 'OFF: a second viewer is still admitted, as before');
assert.equal(G.canAdmit({ enabled: false, max: 3, current: 7 }), true);
assert.equal(G.canAdmit({ enabled: false, max: 3, current: 8 }), false, 'OFF: the old limit of 8');
assert.equal(G.canAdmit({ enabled: true, max: 3, current: 2 }), true);
assert.equal(G.canAdmit({ enabled: true, max: 3, current: 3 }), false);
ok('admission by the number of viewers');

// who may drive the real mouse and keyboard
const inp = (o) => G.inputDecision({ enabled: true, holder: 7, id: 7, control: true, ...o });
assert.equal(inp({ enabled: false }), 'legacy', 'OFF: the old idle-based arbitration stays');
assert.equal(inp({}), 'ok');
assert.equal(inp({ holder: 8 }), 'drop', 'somebody else holds it: a pointer only');
assert.equal(inp({ holder: null }), 'drop', 'nobody holds it');
assert.equal(inp({ control: false }), 'drop', 'watch only');
assert.equal(G.autoHolder({ enabled: true, holder: null, count: 1, id: 7, control: true }), 7, 'the only viewer with nobody holding gets it');
assert.equal(G.autoHolder({ enabled: true, holder: null, count: 2, id: 7, control: true }), null, 'two people: somebody must take or be given it');
assert.equal(G.autoHolder({ enabled: true, holder: 9, count: 1, id: 7, control: true }), null);
assert.equal(G.autoHolder({ enabled: true, holder: null, count: 1, id: 7, control: false }), null, 'a watcher never gets it');
assert.equal(G.autoHolder({ enabled: false, holder: null, count: 1, id: 7, control: true }), null);
ok('input decision and the first holder');

// «take control»
const take = (o) => G.takeDecision({ enabled: true, mode: 'ask', control: true, holder: 8, id: 7, ...o });
assert.deepEqual(take({}), { act: 'grant' });
assert.deepEqual(take({ holder: 7 }), { act: 'same' });
assert.deepEqual(take({ holder: null }), { act: 'grant' });
assert.deepEqual(take({ mode: 'host' }), { act: 'ask' }, 'host mode: the request goes to the host');
assert.deepEqual(take({ control: false }), { act: 'deny', reason: 'view_only' });
assert.deepEqual(take({ enabled: false }), { act: 'deny', reason: 'off' });
assert.deepEqual(take({ mode: 'weird' }), { act: 'grant' }, 'an unknown mode is `ask`');
ok('take control: ask / host modes');

assert.equal(G.mayRelease({ holder: 7, id: 7 }), true);
assert.equal(G.mayRelease({ holder: 8, id: 7 }), false);
assert.equal(G.mayRelease({ holder: null, id: 7 }), false);
ok('release only by the holder');

// what the host adds to the pointer messages: nothing at all while OFF
assert.deepEqual(G.extras({ enabled: false, labels: false }), {}, 'OFF: not one new field');
assert.deepEqual(G.extras({ enabled: true, labels: true }), {});
assert.deepEqual(G.extras({ enabled: true, labels: false }), { lbl: false });
ok('optional fields only when needed');

// touch mode: whoever does not hold the real mouse acts as a finger; OFF by default; never for the holder, a watcher, the wheel or the keys
const T = { enabled: true, touch: true, holder: 7, id: 8, control: true };
assert.equal(G.touchDecision({ ...T, k: 'mm' }), 'move');
assert.equal(G.touchDecision({ ...T, k: 'md', b: 0 }), 'down');
assert.equal(G.touchDecision({ ...T, k: 'mu', b: 0 }), 'up');
assert.equal(G.touchDecision({ ...T, k: 'md', b: 2 }), null, 'a right click is not a finger');
assert.equal(G.touchDecision({ ...T, k: 'wh' }), null);
assert.equal(G.touchDecision({ ...T, k: 'kd' }), null);
assert.equal(G.touchDecision({ ...T, k: 'mm', id: 7 }), null, 'the holder keeps the real mouse');
assert.equal(G.touchDecision({ ...T, k: 'mm', control: false }), null, 'a watcher touches nothing');
assert.equal(G.touchDecision({ ...T, k: 'mm', touch: false }), null, 'OFF by default');
assert.equal(G.touchDecision({ ...T, k: 'mm', enabled: false }), null, 'only with several viewers on');
assert.equal(G.touchDecision({ ...T, k: 'mm', holder: null }), 'move', 'nobody holds the mouse: everybody is a finger');
assert.equal(G.touchDecision({ ...T, k: 'mm', mode: 'host' }), null, 'in mode host nobody becomes a finger on their own');
assert.equal(G.touchDecision({ ...T, k: 'mm', mode: 'ask' }), 'move');
assert.equal(G.touchDecision(), null);
ok('touch mode');

// «host first»: while the person at the PC moves the mouse, the viewers' pointer waits; releases and keys never wait; OFF by default
const HF = { enabled: true, idleMs: 200, hold: 1500 };
assert.equal(G.hostFirstDecision({ ...HF, k: 'mm' }), 'drop');
assert.equal(G.hostFirstDecision({ ...HF, k: 'md' }), 'drop');
assert.equal(G.hostFirstDecision({ ...HF, k: 'wh' }), 'drop');
assert.equal(G.hostFirstDecision({ ...HF, k: 'mu' }), 'ok', 'a button must not stay stuck');
assert.equal(G.hostFirstDecision({ ...HF, k: 'kd' }), 'ok');
assert.equal(G.hostFirstDecision({ ...HF, k: 'ku' }), 'ok');
assert.equal(G.hostFirstDecision({ ...HF, k: 'mm', idleMs: 1500 }), 'ok', 'the person stopped long enough');
assert.equal(G.hostFirstDecision({ ...HF, k: 'mm', idleMs: 1e13 }), 'ok', 'nobody there');
assert.equal(G.hostFirstDecision({ ...HF, k: 'mm', enabled: false }), 'ok', 'OFF by default');
assert.equal(G.hostFirstDecision(), 'ok');
assert.equal(G.holdMs(1), 300); assert.equal(G.holdMs(99999), 10000); assert.equal(G.holdMs('x'), 1500); assert.equal(G.holdMs(2000), 2000);
ok('host first');

// the viewer whose pointer is held back is told once, then again only after a while
assert.equal(G.ownerBusyNotice({ dropped: true, last: 0, now: 5000 }), true, 'the first time');
assert.equal(G.ownerBusyNotice({ dropped: true, last: undefined, now: 5000 }), true);
assert.equal(G.ownerBusyNotice({ dropped: true, last: 5000, now: 6000 }), false, 'not again at once');
assert.equal(G.ownerBusyNotice({ dropped: true, last: 5000, now: 5000 + G.OWNER_NOTE_EVERY - 1 }), false);
assert.equal(G.ownerBusyNotice({ dropped: true, last: 5000, now: 5000 + G.OWNER_NOTE_EVERY }), true, 'a reminder after a while');
assert.equal(G.ownerBusyNotice({ dropped: true, last: 5000, now: 8000, every: 2000 }), true, 'the interval can be given');
assert.equal(G.ownerBusyNotice({ dropped: false, last: 0, now: 5000 }), false, 'nothing held back: nothing to say');
assert.equal(G.ownerBusyNotice(), false);
assert.equal(G.ownerBusyNotice({ dropped: 'yes', last: 0, now: 1 }), false, 'only a real true');
ok('owner busy notice');

console.log('mvgate: all passed');
