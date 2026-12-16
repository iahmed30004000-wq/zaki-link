// Unit tests for mobile/proto.js (handshake MAC, char->key table, JPEG size guard, accept validation).
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import vm from 'node:vm';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const dir = path.dirname(fileURLToPath(import.meta.url));
const sandbox = { crypto: crypto.webcrypto, TextEncoder };
vm.createContext(sandbox);
vm.runInContext(fs.readFileSync(path.join(dir, '..', 'mobile', 'proto.js'), 'utf8'), sandbox, { filename: 'proto.js' });
const P = sandbox.ZProto;
const plain = (x) => JSON.parse(JSON.stringify(x));

// the desktop app's own definition (app.js): HMAC-SHA256(key = normPw(pw), msg = nonce) as hex
const desktopNorm = (s) => s.replace(/\s+/g, '').toUpperCase();
for (const pw of ['ABCD2345', 'abcd2345', ' ab cd\t23 45 ', 'xk7mq9tz', 'Zz Yy 99 88', 'A']) {
  const nonce = crypto.randomBytes(16).toString('hex');
  assert.equal(P.normPw(pw), desktopNorm(pw));
  const expect = crypto.createHmac('sha256', desktopNorm(pw)).update(nonce).digest('hex');
  assert.equal(await P.hmacHex(P.normPw(pw), nonce), expect, 'mac for ' + JSON.stringify(pw));
}
console.log('ok  hmac matches node:crypto (and the desktop normPw)');

// char table: every printable US-keyboard ASCII char has a key, capitals/symbols are shifted
for (let c = 32; c < 127; c++) assert.ok(P.CHAR_CODES[String.fromCharCode(c)], 'missing ' + String.fromCharCode(c));
assert.deepEqual(plain(P.textToKeys('a')), [{ k: 'kd', code: 'KeyA' }, { k: 'ku', code: 'KeyA' }]);
assert.deepEqual(plain(P.textToKeys('A')), [
  { k: 'kd', code: 'ShiftLeft' }, { k: 'kd', code: 'KeyA' }, { k: 'ku', code: 'KeyA' }, { k: 'ku', code: 'ShiftLeft' }]);
assert.deepEqual(plain(P.textToKeys('1!')).map((e) => e.k + ':' + e.code),
  ['kd:Digit1', 'ku:Digit1', 'kd:ShiftLeft', 'kd:Digit1', 'ku:Digit1', 'ku:ShiftLeft']);
assert.equal(P.CHAR_CODES['?'].code, 'Slash'); assert.equal(P.CHAR_CODES['?'].shift, true);
assert.equal(P.CHAR_CODES[' '].code, 'Space');
assert.equal(P.textToKeys('سلام'), null, 'Arabic has no key: must be pasted');
assert.equal(P.isAscii('hello'), true); assert.equal(P.isAscii('hس'), false);
for (const c of Object.values(P.CHAR_CODES)) assert.ok(c.code.length <= P.KEY_CODE_MAX);
console.log('ok  char table');

// JPEG SOF parsing + size guard
const jpg = Buffer.from('/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDABsSFBcUERsXFhceHBsgKEIrKCUlKFE6PTBCYFVlZF9VXVtqeJmBanGQc1tdhbWGkJ6jq62rZ4C8ybqmx5moq6T/2wBDARweHigjKE4rK06kbl1upKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKT/wAARCAAoAEADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwCvRRRXoHAFFFFABRRRQAUUUUAFFFFABRRRQAUUUUAFFFFABRRRQAUUUUAFFFFABRRRQB//2Q==', 'base64');
assert.deepEqual(plain(P.jpegSize(new Uint8Array(jpg))), { w: 64, h: 40 });
const framed = Buffer.concat([Buffer.from([0, 0, 0, 1, 1]), jpg]);   // relay frame: [u32 peer][u8 kind][jpeg]
assert.deepEqual(plain(P.jpegSize(new Uint8Array(framed), 5)), { w: 64, h: 40 });
assert.equal(P.frameSizeOk(P.jpegSize(new Uint8Array(jpg))), true);
function withSize(w, h) {
  const b = Buffer.from(jpg); const i = b.indexOf(Buffer.from([0xff, 0xc0]));
  b.writeUInt16BE(h, i + 5); b.writeUInt16BE(w, i + 7); return new Uint8Array(b);
}
assert.equal(P.frameSizeOk(P.jpegSize(withSize(9000, 100))), false, 'side > 8192');
assert.equal(P.frameSizeOk(P.jpegSize(withSize(100, 8193))), false);
assert.equal(P.frameSizeOk(P.jpegSize(withSize(5000, 4000))), false, '20 Mpx');
assert.equal(P.frameSizeOk(P.jpegSize(withSize(3840, 2160))), true, '4K is fine');
assert.equal(P.frameSizeOk(P.jpegSize(withSize(0, 10))), false);
assert.equal(P.jpegSize(new Uint8Array([1, 2, 3, 4, 5, 6])), null);
assert.equal(P.jpegSize(new Uint8Array(jpg.subarray(0, 30))), null, 'truncated before SOF');
assert.equal(P.frameSizeOk(null), false);
console.log('ok  jpeg size guard');

// reject reasons
for (const r of ['bad_password', 'busy', 'locked', 'denied', 'timeout', 'offline', 'rate_limited', 'host_off', 'no_answer']) assert.ok(P.REJECT_KEYS[r], r);
assert.equal(P.rejectKey('bad_password'), 'err_bad_password');
assert.equal(P.rejectKey('whatever'), 'err_rejected');
assert.equal(P.shouldRetryUpdate('updating', 0), true);
assert.equal(P.shouldRetryUpdate('updating', P.UPDATE_TRIES - 1), true);
assert.equal(P.shouldRetryUpdate('updating', P.UPDATE_TRIES), false, 'gives up after the last try');
assert.equal(P.shouldRetryUpdate('bad_password', 0), false, 'only an update is waited for');
assert.equal(P.shouldRetryUpdate('busy', 0), false);
assert.equal(P.shouldRetryUpdate('denied', 0), false);
assert.ok(P.UPDATE_TRIES * P.UPDATE_RETRY_MS >= 90_000 && P.UPDATE_TRIES * P.UPDATE_RETRY_MS <= 180_000, 'waits about two minutes');
console.log('ok  reject map + update retry');

// accept validation: primary monitor, caps on screens, boolean perms
const a = plain(P.parseAccept({ perms: { control: true, files: 'yes' }, screens: [
  { index: 0, width: 1920, height: 1080, primary: false }, { index: 1, width: 2560, height: 1440, primary: true }], name: 'PC' }));
assert.equal(a.monitor, 1); assert.equal(a.perms.control, true); assert.equal(a.perms.files, false);
const many = P.parseAccept({ perms: {}, screens: Array.from({ length: 100 }, (_, i) => ({ index: i, primary: false })), name: 'x'.repeat(500) });
assert.equal(many.screens.length, 16); assert.equal(many.name.length, 60); assert.equal(many.monitor, 0);
assert.equal(P.parseAccept({}).monitor, 0); assert.equal(P.parseAccept({ perms: { control: 1 } }).perms.control, false);
console.log('ok  accept validation');
console.log('proto tests passed');

// user names (6b): the phone page reads a name exactly as the PC app and the phone app do (one shared set of vectors)
const V = JSON.parse(fs.readFileSync(path.join(dir, '..', '..', 'mobile', 'test', 'fixtures', 'account_vectors.json'), 'utf8'));
for (const [i, o] of V.normalize) assert.equal(P.normalizeAlias(i), o, 'normalize ' + i);
for (const [i, o] of V.parse) assert.deepEqual(plain(P.parseTarget(i)), o, 'parse ' + JSON.stringify(i));
console.log('ok  the phone page reads user names like the PC app (shared vectors)');
