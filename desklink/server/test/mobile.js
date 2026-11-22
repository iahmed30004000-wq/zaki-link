// Relay static route for the mobile viewer (/m/): headers, allowlist, traversal, methods, and that the old routes are untouched.
import assert from 'node:assert/strict';
import net from 'node:net';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';

process.env.PORT = '0';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-m-'));
const { server, shutdown } = await import('../server.js');
await new Promise((r) => (server.listening ? r() : server.once('listening', r)));
const port = server.address().port;
const base = `http://127.0.0.1:${port}`;
const get = (p, init) => fetch(base + p, { redirect: 'manual', ...init });

// /m/ -> html + CSP
let r = await get('/m/');
assert.equal(r.status, 200);
assert.match(r.headers.get('content-type'), /^text\/html/);
const csp = r.headers.get('content-security-policy');
assert.match(csp, /script-src 'self'/);
assert.match(csp, /default-src 'self'/);
assert.match(csp, /frame-ancestors 'none'/);
assert.ok(!/unsafe-inline|unsafe-eval/.test(csp), 'no unsafe-* in the CSP');
assert.equal(r.headers.get('x-content-type-options'), 'nosniff');
assert.equal(r.headers.get('x-frame-options'), 'DENY');
assert.equal(r.headers.get('referrer-policy'), 'no-referrer');
assert.equal(r.headers.get('cache-control'), 'no-cache');
const html = await r.text();
assert.match(html, /manifest\.webmanifest/);
assert.ok(!/<script(?![^>]*\bsrc=)/i.test(html), 'no inline <script>');
assert.ok(!/\sstyle=/i.test(html) && !/<style/i.test(html), 'no inline style (CSP style-src self)');
assert.ok(!/(src|href)="https?:\/\//i.test(html), 'no external resources');
console.log('ok  /m/ html + CSP');

// redirect without the slash, query strings ignored
r = await get('/m'); assert.equal(r.status, 302); assert.equal(r.headers.get('location'), '/m/');
r = await get('/m/?x=1'); assert.equal(r.status, 200);

// the assets, with the right content types
const types = { 'mobile.js': /javascript/, 'proto.js': /javascript/, 'gestures.js': /javascript/, 'i18n-ar.js': /javascript/,
  'mobile.css': /text\/css/, 'manifest.webmanifest': /^application\/manifest\+json/, 'logo.svg': /image\/svg\+xml/,
  'icon-192.png': /image\/png/, 'icon-512.png': /image\/png/ };
for (const [name, re] of Object.entries(types)) {
  r = await get('/m/' + name);
  assert.equal(r.status, 200, name);
  assert.match(r.headers.get('content-type'), re, name);
  assert.equal(r.headers.get('x-content-type-options'), 'nosniff');
  const body = Buffer.from(await r.arrayBuffer());
  assert.equal(body.length, fs.statSync(new URL('../mobile/' + name, import.meta.url)).size, name + ' served whole');
  if (name.endsWith('.png')) assert.equal(body.subarray(1, 4).toString(), 'PNG');
  if (/\.(js|css|webmanifest)$/.test(name)) assert.equal(r.headers.get('cache-control'), 'no-cache', name);
  else assert.match(r.headers.get('cache-control'), /max-age=86400/);
}
const manifest = JSON.parse(fs.readFileSync(new URL('../mobile/manifest.webmanifest', import.meta.url), 'utf8'));
assert.equal(manifest.display, 'standalone'); assert.equal(manifest.dir, 'rtl'); assert.equal(manifest.lang, 'ar');
for (const ic of manifest.icons) assert.ok(types[ic.src], 'manifest icon is served: ' + ic.src);
console.log('ok  assets + content types');

// HEAD works, no body
r = await get('/m/mobile.js', { method: 'HEAD' });
assert.equal(r.status, 200); assert.equal((await r.text()).length, 0);

// traversal and unknown names never return a file
for (const p of ['/m/../server.js', '/m/%2e%2e%2fserver.js', '/m/%2e%2e/server.js', '/m/..%2fserver.js', '/m/..%5cserver.js', '/m/nope',
  '/m/mobile.js/', '/m/sub/mobile.js', '/m//mobile.js', '/m/%00', '/m/index.html.bak', '/m/MOBILE.JS', '/m/.env', '/m/../package.json']) {
  r = await get(p);
  assert.ok(r.status === 404 || r.status === 400, `${p} -> ${r.status}`);
  const body = await r.text();
  assert.ok(!body.includes('createUpdateHandler') && !body.includes('"zakilink-server"'), p + ' leaked a file');
}
// raw request line (fetch normalises ".."), straight over a socket
async function raw(line) {
  return new Promise((resolve) => {
    const s = net.connect(port, '127.0.0.1', () => s.write(`${line} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n`));
    let buf = ''; s.on('data', (d) => (buf += d)); s.on('close', () => resolve(buf));
  });
}
for (const p of ['/m/../server.js', '/m/../../server.js', '/m/..%2fserver.js', '/m/%2e%2e%2fserver.js', '/m/..\\server.js']) {
  const out = await raw('GET ' + p);
  assert.ok(!/^HTTP\/1\.1 200/.test(out), `${p} must not be 200: ` + out.split('\r\n')[0]);
  assert.ok(!out.includes('createUpdateHandler'), p + ' leaked server.js');
}
// only GET / HEAD
for (const method of ['POST', 'PUT', 'DELETE', 'PATCH']) {
  r = await get('/m/', { method, body: method === 'DELETE' ? undefined : 'x' });
  assert.equal(r.status, 405, method);
  r = await get('/m/mobile.js', { method });
  assert.equal(r.status, 405, method + ' asset');
}
console.log('ok  traversal / methods');

// everything else is unchanged
r = await get('/health');
assert.equal(r.status, 200);
const h = await r.json();
assert.equal(h.ok, true); assert.ok('online' in h && 'sessions' in h && 'rssMB' in h);
r = await get('/'); assert.equal(r.status, 404);
r = await get('/mobile'); assert.equal(r.status, 404);
r = await get('/mx/'); assert.equal(r.status, 404);
r = await get('/update/windows-x86_64/9.9.9'); assert.ok([200, 204, 404].includes(r.status), 'update route still answers: ' + r.status);
r = await get('/update/files/nope.txt'); assert.equal(r.status, 404);
console.log('ok  health / update / 404 unchanged');

console.log('mobile route tests passed');
shutdown(0);
