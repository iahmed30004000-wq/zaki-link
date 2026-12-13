// "More than one mouse" (app/ui/mv-gate.js): the host's decisions for several viewers on one PC. Pure logic.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const G = createRequire(import.meta.url)('../../app/ui/mv-gate.js');
const ok = (m) => console.log('ok  ' + m);

// defaults: OFF; every number has limits
assert.deepEqual(G.DEFAULTS, { enabled: false, max: 4, pointers: true, mode: 'ask', labels: true });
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

console.log('mvgate: all passed');
