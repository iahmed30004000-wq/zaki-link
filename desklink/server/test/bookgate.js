// The device book (app/ui/book-gate.js): every device connected to stays, with the person's own name / note / pin, the password they chose to
// keep (only as an opaque protected blob) and the trust key; what is kept survives a start (the page's storage and Rust's file agree). Pure logic.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const B = require('../../app/ui/book-gate.js');
const ok = (s) => console.log('ok ', s);

const A = 111111111, Bn = 222222222, C = 333333333;
const PW = 'ab12cd34', TT = 'ffee00';   // stand-ins for protected blobs (hex)

// ---- 1. every device that was connected to is in the book, with the time
let book = [];
book = B.connected(book, { id: A, name: 'Office', now: 1000 });
book = B.connected(book, { id: Bn, name: 'Home', now: 2000 });
assert.deepEqual(book.map((e) => e.id), [Bn, A], 'the last connection first');
assert.deepEqual(book.find((e) => e.id === A), { id: A, name: 'Office', at: 1000 });
book = B.connected(book, { id: A, name: 'Office PC', now: 3000 });
assert.deepEqual(book.map((e) => e.id), [A, Bn], 'connecting again moves it up and refreshes the time');
assert.equal(book[0].name, 'Office PC');
assert.equal(book.length, 2, 'the same number is never twice');
book = B.connected(book, { id: A, name: '', now: 3100 });
assert.equal(B.find(book, A).name, 'Office PC', 'a device that reports no name keeps the name it had');
ok('every device that was connected to stays, newest first');

// ---- 2. what the person did survives a later connection: own name, note, pin, password, trust key
book = B.put(book, { ...B.find(book, A), label: 'Accounting laptop', note: 'third floor' });
book = B.setPin(book, A, true);
book = B.connected(book, { id: A, name: 'x', now: 4000, pwe: PW, tte: TT });
let a = B.find(book, A);
assert.equal(a.label, 'Accounting laptop'); assert.equal(a.note, 'third floor'); assert.equal(a.pin, true); assert.equal(a.pwe, PW); assert.equal(a.tte, TT);
book = B.connected(book, { id: A, name: 'x', now: 5000 });
a = B.find(book, A);
assert.equal(a.pwe, PW, 'pwe undefined = keep it'); assert.equal(a.tte, TT); assert.equal(a.label, 'Accounting laptop'); assert.equal(a.at, 5000);
ok('own name, note, pin, password and trust key survive every reconnect');

// ---- 3. pinned first, whatever the times are
book = B.connected(book, { id: C, name: 'Newest', now: 9000 });
assert.deepEqual(book.map((e) => e.id), [A, C, Bn], 'the pinned one stays on top although C is newer');
book = B.setPin(book, A, false);
assert.deepEqual(book.map((e) => e.id), [C, A, Bn], 'unpinned: back to the time order');
assert.equal(B.setPin(book, 999999999, true), book, 'an unknown number changes nothing');
ok('pin keeps a device on top');

// ---- 4. the book is bounded, and the oldest device that is not pinned is the one that goes
let big = [];
for (let i = 0; i < B.MAX + 10; i++) big = B.connected(big, { id: 100000000 + i, name: 'd' + i, now: 1000 + i });
assert.equal(big.length, B.MAX);
assert.ok(!B.find(big, 100000000), 'the oldest went');
assert.ok(B.find(big, 100000000 + B.MAX + 9), 'the newest is there');
let pinned = B.connected([], { id: 100000000, name: 'keep', now: 1 });
pinned = B.setPin(pinned, 100000000, true);
for (let i = 1; i < B.MAX + 5; i++) pinned = B.connected(pinned, { id: 100000000 + i, name: 'd' + i, now: 1000 + i });
assert.equal(pinned.length, B.MAX);
assert.ok(B.find(pinned, 100000000), 'a pinned device is never pushed out, however old');
ok('the book is bounded and never drops a pinned device');

// ---- 5. passwords: forget one (the device stays and is not offered again), forget the trust key, remove a device
book = B.connected([], { id: A, name: 'n', now: 1, pwe: PW, tte: TT });
book = B.forgetPassword(book, A);
a = B.find(book, A);
assert.ok(a && !('pwe' in a), 'the password is gone'); assert.equal(a.npw, true, '...and the dialog will not tick «keep» again'); assert.equal(a.tte, TT, 'the trust key is a different thing');
book = B.connected(book, { id: A, name: 'n', now: 2, pwe: PW });
assert.ok(!('npw' in B.find(book, A)), 'the person keeps a password again: «do not keep» no longer applies');
book = B.connected(book, { id: A, name: 'n', now: 3, npw: true });
assert.equal(B.find(book, A).npw, true);
book = B.dropTrust(book, A);
assert.ok(!('tte' in B.find(book, A)));
assert.equal(B.dropTrust(book, A), book, 'nothing to drop: the same list');
book = B.connected(book, { id: A, name: 'n', now: 4, pwe: null });
assert.ok(!('pwe' in B.find(book, A)), 'pwe null = forget');
assert.deepEqual(B.remove(book, A), []);
ok('forget password / trust key / remove');

// ---- 6. nothing but clean data is ever kept
const junk = B.normalize([
  { id: 'x' }, { id: 12 }, null, 7, { id: A, name: 'a\u0000b', at: -5, label: '   ', note: 'n'.repeat(500), pwe: 'not hex!', tte: 'zz', pin: 'yes' },
  { id: A, name: 'dup' }, { id: Bn, pwe: 'AB12', at: 5.7 },
]);
assert.deepEqual(junk.map((e) => e.id), [Bn, A]);
const j = B.find(junk, A);
assert.equal(j.name, 'a b', 'control characters are replaced'); assert.equal(j.at, 0); assert.ok(!('label' in j)); assert.equal(j.note.length, 200);
assert.ok(!('pwe' in j) && !('tte' in j) && !('pin' in j), 'a blob that is not hex, a pin that is not true: dropped');
assert.equal(B.find(junk, Bn).pwe, 'AB12'); assert.equal(B.find(junk, Bn).at, 5);
assert.deepEqual(B.normalize('nope'), []); assert.deepEqual(B.normalize(undefined), []);
const huge = 'a'.repeat(9000);
assert.ok(!('pwe' in B.find(B.normalize([{ id: A, pwe: huge }]), A)), 'an absurd blob is not kept');
ok('junk is cleaned out');

// ---- 7. «last connected»
const T = 10_000_000_000;
assert.deepEqual(B.ago(0, T), { key: 'none', n: 0 });
assert.deepEqual(B.ago(T - 5000, T), { key: 'now', n: 0 });
assert.deepEqual(B.ago(T - 5 * 60_000, T), { key: 'min', n: 5 });
assert.deepEqual(B.ago(T - 3 * 3600_000 - 5000, T), { key: 'hour', n: 3 });
assert.deepEqual(B.ago(T - 2 * 86400_000, T), { key: 'day', n: 2 });
assert.deepEqual(B.ago(T + 99999, T), { key: 'now', n: 0 }, 'a clock that went back is not «in the future»');
ok('last connection text');

// ---- 8. the file and the start: which copy is believed
const list1 = B.connected([], { id: A, name: 'one', now: 10 });
const file1 = B.parseFile(B.serialize(list1, 100));
assert.deepEqual(file1, { at: 100, list: list1 });
assert.equal(B.parseFile(''), null); assert.equal(B.parseFile('{'), null); assert.equal(B.parseFile(null), null);
assert.equal(B.parseFile(JSON.stringify({ v: 2, at: 1, list: [] })), null, 'a format we do not know is not read');
assert.equal(B.parseFile(JSON.stringify({ v: 1, at: 'x', list: [] })), null);
// nothing anywhere
assert.deepEqual(B.reconcile({ file: null, local: null, localAt: 0 }), { list: [], at: 0, toFile: false, toLocal: false });
// the page has it, the file has not (first start after this version): the file gets it
let r = B.reconcile({ file: null, local: list1, localAt: 0 });
assert.deepEqual(r.list, list1); assert.equal(r.toFile, true); assert.equal(r.toLocal, false);
// the page's storage was wiped, the file has it: the page gets it back
r = B.reconcile({ file: file1, local: null, localAt: 0 });
assert.deepEqual(r.list, list1); assert.equal(r.toLocal, true); assert.equal(r.toFile, false); assert.equal(r.at, 100);
r = B.reconcile({ file: file1, local: [], localAt: 0 });
assert.equal(r.toLocal, true, 'an empty page with no time = wiped');
// both, the same: nothing to write
r = B.reconcile({ file: file1, local: list1, localAt: 100 });
assert.equal(r.toFile, false); assert.equal(r.toLocal, false);
// the file is newer (the app was killed before the page saved): the file wins
const list2 = B.connected(list1, { id: Bn, name: 'two', now: 20 });
r = B.reconcile({ file: { at: 200, list: list2 }, local: list1, localAt: 100 });
assert.deepEqual(r.list, list2); assert.equal(r.toLocal, true);
// the page is newer (the file could not be written): the page wins and the file is rewritten
r = B.reconcile({ file: file1, local: list2, localAt: 300 });
assert.deepEqual(r.list, list2); assert.equal(r.toFile, true);
// «clear all» is newer than the devices: the empty book wins, nothing comes back
r = B.reconcile({ file: { at: 400, list: [] }, local: list2, localAt: 300 });
assert.deepEqual(r.list, []); assert.equal(r.toLocal, true);
ok('start: the newer copy wins, a wiped side is restored, a clear-all stays cleared');

// ---- 9. the book never holds a plain password: only opaque blobs pass through, and whatever else is in the text is dropped
const sneaky = B.serialize(B.normalize([{ id: A, name: 'n', pw: 'hunter2', password: 'hunter2', pwe: 'aabb' }]), 1);
assert.ok(!sneaky.includes('hunter2'), 'an entry with a plain `pw` field never reaches the file');
ok('no plain password field survives');

console.log('bookgate: all passed');
