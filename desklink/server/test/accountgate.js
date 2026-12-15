// User names, the PC side (app/ui/account-gate.js): the same name rule as the relay, the copy text, and reading a pasted name + password.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import crypto from 'node:crypto';

const G = createRequire(import.meta.url)('../../app/ui/account-gate.js');
const ok = (m) => console.log('ok  ' + m);

// the name rule (the relay applies the same one: test/accounts.js)
for (const good of ['ahmad', 'Ahmad-PC', 'a.b_c-d', 'x1y', 'أحمد', 'جهاز-أحمد', 'zaki-ab12c', 'x'.repeat(24)]) assert.ok(G.aliasValid(good), good);
for (const bad of ['1abc', '9lives', 'ab', 'x'.repeat(25), '123456789', '12345', 'has space', 'a/b', '<b>', '.dot', '-dash', '', null, 42, undefined]) assert.ok(!G.aliasValid(bad), String(bad));
assert.equal(G.normalizeAlias('  Ahmad-PC '), 'ahmad-pc');
ok('a name is 3..24 letters/digits/dot/dash/underscore, never digits only, stored lower case');

// a first name for a device
const seen = new Set();
for (let i = 0; i < 50; i++) { const a = G.randomAlias((n) => crypto.randomBytes(n)); assert.match(a, /^zaki-[a-z2-9]{5}$/); assert.ok(G.aliasValid(a)); seen.add(a); }
assert.ok(seen.size > 45, 'not the same name every time');
ok('a generated name is valid and different each time');

// the copy button: name and password together
const text = G.copyText('ahmad-pc', 'AB12CD34');
assert.equal(text, 'اسم المستخدم: ahmad-pc\nكلمة السر: AB12CD34');
assert.deepEqual(G.parseCredentials(text), { target: 'ahmad-pc', password: 'AB12CD34' }, 'what we copy, we can read back');
ok('copy text holds the name and the password and reads back');

// reading what people paste
assert.deepEqual(G.parseCredentials('اسم المستخدم: ahmad-pc\r\nكلمة السر: ab12 cd34'), { target: 'ahmad-pc', password: 'AB12CD34' });
assert.deepEqual(G.parseCredentials('ahmad-pc AB12CD34'), { target: 'ahmad-pc', password: 'AB12CD34' });
assert.deepEqual(G.parseCredentials('123 456 789   ab12cd34'), { target: '123456789', password: 'AB12CD34' }, 'a number works as the user too');
assert.deepEqual(G.parseCredentials('‏اسم المستخدم: ahmad-pc\nكلمة السر: AB12CD34'), { target: 'ahmad-pc', password: 'AB12CD34' }, 'hidden direction marks do not matter');
for (const bad of ['', 'ahmad-pc', 'a b c', 'ahmad-pc !!', 'x'.repeat(400), null, 'اسم المستخدم: ab\nكلمة السر: AB12CD34', 'اسم المستخدم: ahmad-pc']) assert.equal(G.parseCredentials(bad), null, String(bad).slice(0, 30));
ok('pasted name + password: labelled lines, or two words; anything else is not taken');

// the connect box
assert.deepEqual(G.parseTarget('123 456 789'), { kind: 'id', id: 123456789 });
assert.deepEqual(G.parseTarget('123456789'), { kind: 'id', id: 123456789 });
assert.deepEqual(G.parseTarget('Ahmad-PC'), { kind: 'alias', alias: 'ahmad-pc' });
assert.deepEqual(G.parseTarget(text), { kind: 'creds', target: 'ahmad-pc', password: 'AB12CD34', byId: false });
assert.deepEqual(G.parseTarget('123456789 AB12CD34'), { kind: 'creds', target: 123456789, password: 'AB12CD34', byId: true });
for (const bad of ['', '   ', '12 34', 'a b', null, undefined, 5]) assert.equal(G.parseTarget(bad), null, String(bad));
ok('the connect box tells a number, a name and a pasted name + password apart');

// the vectors the phone app (mobile/lib/core/account_gate.dart) is tested against too: both sides must agree
const V = JSON.parse((await import('node:fs')).readFileSync(new URL('../../mobile/test/fixtures/account_vectors.json', import.meta.url), 'utf8'));
for (const [i, o] of V.normalize) assert.equal(G.normalizeAlias(i), o, 'normalize ' + i);
for (const [i, o] of V.parse) assert.deepEqual(G.parseTarget(i), o, 'parse ' + JSON.stringify(i));
assert.equal(G.copyText(V.copy.alias, V.copy.password), V.copy.text);
ok('phone and PC agree on every shared vector');

// no hidden direction-control characters in the sources (Trojan-Source): they are written as \u escapes
const fsx = await import('node:fs');
for (const f of ['../../app/ui/account-gate.js', '../../mobile/lib/core/account_gate.dart', '../mobile/proto.js', '../server.js']) {
  const src = fsx.readFileSync(new URL(f, import.meta.url), 'utf8');
  assert.ok(!/[\u200e\u200f\u202a-\u202e\u2066-\u2069\u00a0]/.test(src), 'no raw bidi / no-break space in ' + f);
}
ok('no raw bidi control characters in the name readers');

console.log('accountgate: all passed');
