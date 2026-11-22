// The pure secure-desktop gates used by the host UI (app/ui/secure-gate.js): who may see the lock screen / UAC
// pixels, drive them, send Ctrl+Alt+Del, and what each viewer is told about the host's desktop.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const G = createRequire(import.meta.url)('../../app/ui/secure-gate.js');

const viewerOnly = { control: false, files: true, secure: false };
const controlNoSecure = { control: true, files: true, secure: false };
const full = { control: true, files: true, secure: true };
const secureWithoutControl = { control: false, files: false, secure: true };   // never valid, must not count

// frames of the secure desktop: ONLY viewers holding control + secure
assert.equal(G.canSeeSecureFrame(full), true);
for (const p of [viewerOnly, controlNoSecure, secureWithoutControl, null, undefined, {}]) assert.equal(G.canSeeSecureFrame(p), false, JSON.stringify(p));

const sessions = [{ id: 1, perms: full }, { id: 2, perms: controlNoSecure }, { id: 3, perms: viewerOnly }, { id: 4, perms: full }];
assert.deepEqual(G.frameRecipients(sessions, true).map((s) => s.id), [1, 4], 'secure frames go to grant holders only');
assert.deepEqual(G.frameRecipients(sessions, false).map((s) => s.id), [1, 2, 3, 4], 'normal frames go to everyone');
assert.deepEqual(G.frameRecipients([], true), []);
assert.deepEqual(G.frameRecipients([{ id: 9, perms: viewerOnly }], true), [], 'nobody entitled: nobody gets it');

// input
assert.equal(G.canDriveSecure(full), true);
assert.equal(G.canDriveSecure(controlNoSecure), false);
assert.equal(G.canDriveSecure(secureWithoutControl), false);

// Ctrl+Alt+Del needs the grant AND a connected helper
assert.equal(G.canSendSas(full, true), true);
assert.equal(G.canSendSas(full, false), false, 'no connected helper: it must fail, not pretend');
assert.equal(G.canSendSas(controlNoSecure, true), false);

// what each viewer is told
assert.equal(G.deskStateFor(full, false), 'user');
assert.equal(G.deskStateFor(viewerOnly, false), 'user');
assert.equal(G.deskStateFor(full, true), 'secure');
assert.equal(G.deskStateFor(controlNoSecure, true), 'protected');
assert.equal(G.deskStateFor(viewerOnly, true), 'protected');
assert.equal(G.deskStateFor(null, true), 'protected');

console.log('ok  secure-gate: frame recipients, input, SAS and desk-state gates');
