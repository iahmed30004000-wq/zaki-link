// Relay static route for the mobile viewer (/m/): headers, allowlist, traversal, methods, and that the old routes are untouched.
import assert from 'node:assert/strict';
import net from 'node:net';
import os from 'node:os';
import fs from 'node:fs';
import path from 'node:path';

process.env.PORT = '0';
process.env.DATA_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'desklink-m-'));
// track every read stream the server opens, to prove none is left open (fd leak) when a client aborts a download
const opened = [];
const realCreateReadStream = fs.createReadStream;
fs.createReadStream = (...a) => { const rs = realCreateReadStream.apply(fs, a); opened.push(rs); return rs; };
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
const types = { 'mobile.js': /javascript/, 'proto.js': /javascript/, 'gestures.js': /javascript/, 'voice.js': /javascript/, 'i18n-ar.js': /javascript/,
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

// a client that aborts mid-download must not leak the file descriptor (server.js /m/ handler and updates.js GET)
{
  const big = path.join(process.env.DATA_DIR, 'updates', 'big.bin');
  fs.writeFileSync(big, Buffer.alloc(48 * 1024 * 1024, 1));
  const abort = (url, afterBytes) => new Promise((resolve) => {
    const sock = net.connect(port, '127.0.0.1', () => sock.write(`GET ${url} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nConnection: close\r\n\r\n`));
    let got = 0;
    sock.on('data', (c) => { got += c.length; if (got >= afterBytes) sock.destroy(); });
    sock.on('close', resolve); sock.on('error', () => {});
  });
  const before = opened.length;
  await abort('/update/files/big.bin', 1024);
  await abort('/m/icon-512.png', 0);
  await abort('/m/mobile.js', 0);
  assert.ok(opened.length - before >= 2, 'the downloads opened read streams');
  for (let i = 0; i < 40 && opened.slice(before).some((rs) => !rs.destroyed); i++) await new Promise((r) => setTimeout(r, 50));
  assert.ok(opened.slice(before).every((rs) => rs.destroyed), 'every read stream is destroyed after the client aborted');
  fs.rmSync(big, { force: true });
  console.log('ok  aborted downloads do not leak read streams');
}

// source-level guarantees of the phone client (it needs a browser to run, so assert on the shipped files)
{
  const src = fs.readFileSync(new URL('../mobile/mobile.js', import.meta.url), 'utf8');
  const i18n = fs.readFileSync(new URL('../mobile/i18n-ar.js', import.meta.url), 'utf8');
  const cfg = src.match(/op: 'cfg'[^\n]*/)[0];
  assert.ok(!/monitor/.test(cfg), "sendCfg must not send a monitor (it would flip the host's shared capture monitor)");
  assert.ok(/sstore\.get\('id'\)/.test(src) && !/[^s]store\.get\('id'\)/.test(src), 'identity comes from sessionStorage (per tab)');
  assert.match(i18n, /arabic_hint:\s*'[^']*مزامنة الحافظة/, 'one-time hint about clipboard sync is in the i18n');
  for (const [, k] of src.matchAll(/\bt\('([a-z0-9_]+)'/g)) assert.ok(new RegExp('\\b' + k + ':').test(i18n), 'missing i18n key: ' + k);
  // the host's lock screen / UAC: a viewer without the grant gets a notice, not a frozen picture
  assert.match(src, /case 'desk': onDesk\(m\)/, 'the phone handles desk messages');
  assert.match(src, /protectedDesk/, 'protected-desktop state');
  assert.ok(/#cv\.protected/.test(fs.readFileSync(new URL('../mobile/mobile.css', import.meta.url), 'utf8')), 'blur style for the protected desktop');
  // voice chat: the phone ships the very same consent logic as the desktop app (one source of truth)
  assert.equal(fs.readFileSync(new URL('../mobile/voice.js', import.meta.url), 'utf8'), fs.readFileSync(new URL('../../app/ui/voice.js', import.meta.url), 'utf8'),
    'server/mobile/voice.js must be a byte-identical copy of app/ui/voice.js (cp ../app/ui/voice.js mobile/voice.js)');
  assert.match(src, /case 'voice': onVoiceMsg\(m\)/, 'the phone handles voice messages');
  assert.match(src, /if \(!voiceOk\(\)\) \{ if \(m\.op === 'req'\)/, 'an unsupported browser declines a voice request instead of leaving the asker waiting');
  console.log('ok  phone client guarantees');
}

console.log('mobile route tests passed');
shutdown(0);
