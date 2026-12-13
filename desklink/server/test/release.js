// What a merge to main publishes (desklink/tools/release.mjs): the version numbers and the two feeds, checked against the REAL update
// handler (server/updates.js) the way an installed app reads them: Windows 0.9.1 (the Tauri updater) and the phone app.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { versions, windowsFeed, androidFeed, stampWindows } from '../../tools/release.mjs';

const ok = (m) => console.log('ok  ' + m);
const here = path.dirname(fileURLToPath(import.meta.url));
const cmp = (a, b) => { const x = a.split('.').map(Number), y = b.split('.').map(Number); for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] - y[i]; return 0; };

// versions: every merge is higher than the one before, for both apps, and higher than what is installed now
for (const bad of [0, 1, 2, -1, 1.5, 'x', NaN, 3_000_000]) assert.throws(() => versions(bad), /count/);
let prev = null;
for (const n of [3, 9, 10, 99, 100, 250, 1234]) {
  const v = versions(n);
  assert.ok(cmp(v.windows, '0.9.1') > 0, `Windows ${v.windows} is above the installed 0.9.1`);
  assert.ok(v.android.build > 2 && cmp(v.android.name, '1.0.1') > 0, 'Android is above 1.0.1+2');
  if (prev) { assert.ok(cmp(v.windows, prev.windows) > 0 && v.android.build > prev.android.build, 'every merge is higher'); }
  prev = v;
}
ok('versions: always higher, for both apps, than what is installed today');

// feeds are strict
const sig = 'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==';
assert.throws(() => windowsFeed({ version: '0.10.5', signature: '', url: 'https://r.example/update/files/a.exe' }), /signature/);
assert.throws(() => windowsFeed({ version: '0.10.5', signature: sig, url: 'http://r.example/update/files/a.exe' }), /url/);
assert.throws(() => windowsFeed({ version: 'x', signature: sig, url: 'https://r.example/update/files/a.exe' }), /version/);
assert.throws(() => androidFeed({ version: '1.1.5', build: 5, file: '../a.apk', size: 10, sha256: 'a'.repeat(64) }), /file/);
assert.throws(() => androidFeed({ version: '1.1.5', build: 5, file: 'a.apk', size: 70 * 1024 * 1024, sha256: 'a'.repeat(64) }), /size/);
assert.throws(() => androidFeed({ version: '1.1.5', build: 5, file: 'a.apk', size: 10, sha256: 'xyz' }), /sha256/);
ok('feeds refuse anything malformed');

// the real update handler, the way the installed apps use it
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zl-rel-'));
const PORT = 18000 + Math.floor(Math.random() * 2000);
const srv = spawn(process.execPath, [path.join(here, '..', 'server.js')], { env: { ...process.env, PORT: String(PORT), DATA_DIR: dir, UPDATE_TOKEN: 'tok' }, stdio: 'ignore' });
const base = `http://127.0.0.1:${PORT}`;
for (let i = 0; i < 50; i++) { try { if ((await fetch(base + '/health')).ok) break; } catch { /* starting */ } await new Promise((r) => setTimeout(r, 100)); }
const put = (name, body) => fetch(`${base}/update/files/${name}`, { method: 'PUT', body, headers: { authorization: 'Bearer tok' } });
try {
  const v = versions(137);
  const w = windowsFeed({ version: v.windows, notes: 'n', signature: sig, url: `https://link.example/update/files/ZakiLink_${v.windows}_x64-setup.exe` });
  assert.equal((await put('latest.json', JSON.stringify(w))).status, 200, 'the relay accepts the Windows feed');
  let r = await fetch(`${base}/update/windows-x86_64/0.9.1`);
  const j = await r.json();
  assert.equal(r.status, 200, 'the installed 0.9.1 is offered the new release');
  assert.equal(j.version, v.windows);
  assert.ok(j.platforms['windows-x86_64'].signature && j.platforms['windows-x86_64'].url.startsWith('https://'), 'the Tauri updater gets url + signature');
  assert.equal((await fetch(`${base}/update/windows-x86_64/${v.windows}`)).status, 204, 'the new release is not offered to itself');
  const newer = versions(138).windows;
  assert.equal((await fetch(`${base}/update/windows-x86_64/${v.windows}`)).status, 204);
  assert.ok(cmp(newer, v.windows) > 0);
  ok('Windows: 0.9.1 is offered the release, the release is not offered to itself');

  const apk = Buffer.alloc(5000, 3);
  const a = androidFeed({ version: v.android.name, build: v.android.build, file: `zakilink-android-${v.android.name}-${v.android.build}.apk`, size: apk.length, sha256: 'b'.repeat(64) });
  assert.equal((await put('android.json', JSON.stringify(a))).status, 200);
  r = await fetch(`${base}/update/files/android.json`);
  const aj = await r.json();
  assert.ok(aj.build > 2 && aj.version === v.android.name, 'the phone sees a build above 1.0.1+2');
  ok('Android: the phone feed is served from the same store');
} finally {
  srv.kill();
  fs.rmSync(dir, { recursive: true, force: true });
}

// the version of the Windows app is written in all three files and nothing else changes
const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zl-app-'));
fs.mkdirSync(path.join(app, 'src-tauri'));
const real = path.join(here, '..', '..', 'app');
const copies = ['package.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml'];
for (const f of copies) fs.copyFileSync(path.join(real, f), path.join(app, f));
stampWindows(app, '0.10.137');
for (const f of copies) {
  const before = fs.readFileSync(path.join(real, f), 'utf8').split('\n'), after = fs.readFileSync(path.join(app, f), 'utf8').split('\n');
  assert.equal(before.length, after.length);
  const changed = before.map((l, i) => [l, after[i]]).filter(([x, y]) => x !== y);
  assert.equal(changed.length, 1, `${f}: exactly one line changes`);
  assert.match(changed[0][1], /0\.10\.137/);
}
fs.rmSync(app, { recursive: true, force: true });
ok('stamping the Windows version touches exactly one line in each of the three files');
console.log('release: all passed');
