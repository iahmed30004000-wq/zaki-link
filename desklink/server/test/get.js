// Relay static route for the phone app's download page (/get/): headers, allowlist, traversal, methods, no inline code, honest wording.
import assert from 'node:assert/strict';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';

process.env.PORT = '0';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-get-'));
const { server } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const base = `http://127.0.0.1:${server.address().port}`;
const get = (p, init) => fetch(base + p, { redirect: 'manual', ...init });

let r = await get('/get/');
assert.equal(r.status, 200);
assert.match(r.headers.get('content-type'), /^text\/html/);
const csp = r.headers.get('content-security-policy');
assert.match(csp, /script-src 'self'/);
assert.match(csp, /frame-ancestors 'none'/);
assert.ok(!/unsafe-inline|unsafe-eval/.test(csp), 'no unsafe-* in the CSP');
assert.equal(r.headers.get('x-content-type-options'), 'nosniff');
assert.equal(r.headers.get('x-frame-options'), 'DENY');
const html = await r.text();
assert.ok(!/<script(?![^>]*\bsrc=)/i.test(html), 'no inline <script>');
assert.ok(!/\sstyle=/i.test(html) && !/<style/i.test(html), 'no inline style');
assert.ok(!/\son[a-z]+=/i.test(html), 'no inline event handler');
assert.ok(!/(src|href)="https?:\/\//i.test(html), 'no external resources');
// the guide explains the real messages, in the order a person meets them
const order = ['مزيد من التفاصيل', 'التثبيت على أي حال', 'السماح بالإعدادات المقيّدة', 'إمكانية الوصول'];
let at = -1;
for (const w of order) { const i = html.indexOf(w, at + 1); assert.ok(i > at, 'step wording in order: ' + w); at = i; }
assert.equal((html.match(/<svg /g) || []).length, 4, 'four pictures');
for (const bad of ['Hide', 'bypass', 'تجاوز الحماية', 'عطّل Play Protect', 'تعطيل Play Protect']) assert.ok(!html.includes(bad), 'never advises getting around the protection: ' + bad);
assert.match(html, /ما في طريقة لتخطّي/, 'says honestly that nothing is bypassed');
console.log('ok  /get/ html + CSP + guide');

r = await get('/get'); assert.equal(r.status, 302); assert.equal(r.headers.get('location'), '/get/');
for (const [name, re] of [['get.js', /javascript/], ['get.css', /text\/css/], ['logo.svg', /image\/svg\+xml/]]) {
  r = await get('/get/' + name);
  assert.equal(r.status, 200, name);
  assert.match(r.headers.get('content-type'), re, name);
  assert.equal(Buffer.from(await r.arrayBuffer()).length, fs.statSync(new URL('../get/' + name, import.meta.url)).size);
}
// the page reads only the same-origin feed and checks the file name before linking it
const js = fs.readFileSync(new URL('../get/get.js', import.meta.url), 'utf8');
assert.ok(!/https?:\/\//.test(js), 'no external URL in get.js');
assert.match(js, /\/update\/files\/android\.json/);
assert.match(js, /\\\.apk/);
r = await get('/health'); const hh = await r.json();
assert.ok(Array.isArray(hh.features) && hh.features.includes('lookup') && hh.features.includes('get'), '/health says what this relay understands');
assert.ok(hh.commit === null || /^[0-9a-f]{1,12}$/.test(hh.commit), 'commit is hex or null');
console.log('ok  health features');
console.log('ok  assets');

for (const p of ['/get/../server.js', '/get/%2e%2e%2fserver.js', '/get/..%2fserver.js', '/get/nope', '/get/get.js/', '/get//get.js', '/get/%00', '/get/.env', '/get/GET.JS', '/get/sub/get.js']) {
  r = await get(p);
  assert.ok(r.status === 404 || r.status === 400, `${p} -> ${r.status}`);
  assert.ok(!(await r.text()).includes('createUpdateHandler'), p + ' leaked a file');
}
for (const method of ['POST', 'PUT', 'DELETE']) { r = await get('/get/', { method, body: 'x' }); assert.equal(r.status, 405, method); }
r = await get('/getx/'); assert.equal(r.status, 404);
r = await get('/m/'); assert.equal(r.status, 200);
console.log('ok  traversal / methods / neighbours');

// the stable «latest» links follow the feeds
{
  const upd = path.join(process.env.DATA_DIR, 'updates');
  fs.mkdirSync(upd, { recursive: true });
  r = await get('/get/android.apk'); assert.equal(r.status, 404, 'no feed yet -> 404');
  r = await get('/get/android.apk'); assert.equal(r.status, 404, 'no feed yet -> 404');
  fs.writeFileSync(path.join(upd, 'android.json'), JSON.stringify({ version: '1.1.5', build: 5, file: 'zakilink-android-1.1.5-5.apk' }));
  r = await get('/get/android.apk'); assert.equal(r.status, 404, 'the feed names a file that is not there -> 404');
  fs.writeFileSync(path.join(upd, 'zakilink-android-1.1.5-5.apk'), 'x');
  fs.writeFileSync(path.join(upd, 'ZakiLink_0.10.5_x64-setup.exe'), 'x');
  fs.writeFileSync(path.join(upd, 'android.json'), JSON.stringify({ version: '1.1.5', build: 5, file: 'zakilink-android-1.1.5-5.apk' }));
  r = await get('/get/android.apk');
  assert.equal(r.status, 302); assert.equal(r.headers.get('location'), '/update/files/zakilink-android-1.1.5-5.apk');
  fs.writeFileSync(path.join(upd, 'android.json'), JSON.stringify({ file: '../../server.js.apk' }));
  r = await get('/get/android.apk'); assert.equal(r.status, 404, 'a bad name in the feed is never followed');
  fs.writeFileSync(path.join(upd, 'latest.json'), JSON.stringify({ version: '0.10.5', platforms: { 'windows-x86_64': { signature: 'x', url: 'https://link.example/update/files/ZakiLink_0.10.5_x64-setup.exe' } } }));
  r = await get('/get/windows.exe');
  assert.equal(r.status, 302); assert.equal(r.headers.get('location'), '/update/files/ZakiLink_0.10.5_x64-setup.exe');
  fs.writeFileSync(path.join(upd, 'latest.json'), JSON.stringify({ pad: 'x'.repeat(70 * 1024) }));
  r = await get('/get/windows.exe'); assert.equal(r.status, 404, 'an oversized feed is not parsed');
  fs.writeFileSync(path.join(upd, 'latest.json'), JSON.stringify({ version: '0.10.5', platforms: { 'windows-x86_64': { signature: 'x', url: 'https://link.example/update/files/ZakiLink_0.10.5_x64-setup.exe' } } }));
  r = await get('/get/windows.exe', { method: 'HEAD' }); assert.equal(r.status, 405, 'HEAD is not offered (the update files do not answer it)');
  fs.writeFileSync(path.join(upd, 'android.json'), JSON.stringify({ file: 'x.exe' }));
  r = await get('/get/android.apk'); assert.equal(r.status, 404, 'wrong extension');
  fs.writeFileSync(path.join(upd, 'latest.json'), JSON.stringify({ platforms: { 'windows-x86_64': { url: 'https://link.example/update/files/Zaki%20Link.exe' } } }));
  r = await get('/get/windows.exe'); assert.equal(r.status, 404, 'a name with a space is never followed');
  r = await get('/get/windows.exe', { method: 'POST', body: 'x' }); assert.equal(r.status, 405);
  r = await get('/get/android.apk/'); assert.equal(r.status, 404);
  console.log('ok  latest links');
}

server.close(); setTimeout(() => process.exit(0), 50);
