// auto-update feed: feed/204 logic, token-protected upload, path safety
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PORT = 18090;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zl-upd-'));
const here = path.dirname(fileURLToPath(import.meta.url));
const srv = spawn(process.execPath, [path.join(here, '..', 'server.js')], {
  env: { ...process.env, PORT: String(PORT), DATA_DIR: dir, UPDATE_TOKEN: 's3cret-token' }, stdio: 'ignore',
});
const base = `http://127.0.0.1:${PORT}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const ok = (c, m) => { console.log((c ? 'ok  ' : 'FAIL ') + m); if (!c) failed++; };
for (let i = 0; i < 50; i++) { try { if ((await fetch(base + '/health')).ok) break; } catch { /* starting */ } await sleep(100); }

const put = (name, body, token = 's3cret-token') => fetch(`${base}/update/files/${name}`, { method: 'PUT', body, headers: token ? { authorization: `Bearer ${token}` } : {} });
const feed = { version: '0.2.0', notes: 'n', pub_date: '2026-01-01T00:00:00Z', platforms: { 'windows-x86_64': { signature: 'sig', url: `${base}/update/files/app.exe` } } };

ok((await fetch(`${base}/update/windows-x86_64/0.1.0`)).status === 204, 'no feed yet -> 204');
ok((await put('latest.json', JSON.stringify(feed), null)).status === 401, 'upload without token refused');
ok((await put('latest.json', JSON.stringify(feed), 'wrong')).status === 401, 'upload with wrong token refused');
ok((await put('latest.json', 'not json')).status === 422, 'broken feed refused');
ok((await put('app.exe', Buffer.alloc(100_000, 7))).status === 200, 'installer upload ok');
ok((await put('latest.json', JSON.stringify(feed))).status === 200, 'feed upload ok');
let r = await fetch(`${base}/update/windows-x86_64/0.1.0`);
ok(r.status === 200 && (await r.json()).version === '0.2.0', 'older client gets the new version');
ok((await fetch(`${base}/update/windows-x86_64/0.2.0`)).status === 204, 'up-to-date client gets 204');
ok((await fetch(`${base}/update/windows-x86_64/0.10.0`)).status === 204, 'semver compare is numeric (0.10.0 > 0.2.0)');
r = await fetch(`${base}/update/files/app.exe`);
ok(r.status === 200 && (await r.arrayBuffer()).byteLength === 100_000, 'installer downloads intact');
ok((await put('..%2Fkeys.json', 'x')).status === 400, 'path traversal refused');
ok((await fetch(`${base}/update/files/..%2Fkeys.json`)).status === 400, 'path traversal on download refused');
ok((await fetch(`${base}/update/files/missing.exe`)).status === 404, 'missing file -> 404');
// the Android app's feed (android.json) and APK live in the same store, with the same token, and never touch the Windows feed
const apkFeed = { version: '1.0.1', build: 2, file: 'zakilink-android-1.0.1-2.apk', size: 70_000, sha256: 'a'.repeat(64) };
ok((await fetch(`${base}/update/files/android.json`)).status === 404, 'android feed: nothing published yet -> 404 (the app reads that as "no update")');
ok((await put('android.json', JSON.stringify(apkFeed), null)).status === 401, 'android feed: upload without token refused');
ok((await put('zakilink-android-1.0.1-2.apk', Buffer.alloc(70_000, 9))).status === 200, 'android apk upload ok');
ok((await put('android.json', JSON.stringify(apkFeed))).status === 200, 'android feed upload ok');
r = await fetch(`${base}/update/files/android.json`);
ok(r.status === 200 && (await r.json()).build === 2, 'android feed downloads (public, as the app reads it)');
r = await fetch(`${base}/update/files/zakilink-android-1.0.1-2.apk`);
ok(r.status === 200 && (await r.arrayBuffer()).byteLength === 70_000, 'android apk downloads intact');
r = await fetch(`${base}/update/windows-x86_64/0.1.0`);
ok(r.status === 200 && (await r.json()).version === '0.2.0', 'the Windows feed is untouched by the android files');
ok(!fs.readdirSync(path.join(dir, 'updates')).some((f) => f.endsWith('.tmp')), 'no temp files left behind');

srv.kill();
fs.rmSync(dir, { recursive: true, force: true });
console.log(failed ? `\n${failed} FAILED` : '\nUPDATE FEED PASSED');
process.exitCode = failed ? 1 : 0;
