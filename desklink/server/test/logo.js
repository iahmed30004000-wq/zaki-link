// The logo / icons of every app (Windows, Android, the web page): all come from ONE master drawing, design/logo/zaki-link-rings.svg,
// through desklink/tools/make-logo.mjs. This test reads the files as they are in the repo (nothing is rendered here):
//   - the master is the two interlocked rings (navy #0F2A3D + teal #0E7C7B) and the two SVG copies are identical to it;
//   - no file in the repo is still one of the OLD logos (the Z / dolphin drawings and the icons made from them), by SHA-256;
//   - every PNG icon has its size, contains the two ring colours, and the Android adaptive foreground keeps its ink inside the
//     safe zone (a circle of 66dp across, in a 108dp square) so no launcher mask can cut it;
//   - the Windows .ico / .icns hold real PNG images up to 256 / 1024 px.
//   node server/test/logo.js
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const DL = path.join(ROOT, 'desklink');
let failed = 0;
const check = (name, ok, detail) => { console.log((ok ? 'ok   ' : 'FAIL ') + name + (ok ? '' : ' :: ' + (detail instanceof Error ? detail.message : JSON.stringify(detail)))); if (!ok) failed++; };
const rd = (p) => fs.readFileSync(path.join(ROOT, p));
const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');

// SHA-256 of every file that was the OLD logo or an icon made from it (taken from the repo before the change)
const OLD_LOGO_SHA256 = new Set([
  '75bd221b4f19c44d3f487cfa1446195e7bc05cb0c34b5e30b7385ad82dd66bb4', // design/logo-options/logo-a.svg
  '4ee9263548f4bf7f7ece7b2d09884dce4499f255ea6164d7b91e4b71f5cfc15d', // design/logo-options/logo-b.svg
  '59a993d56a1f112ca591432883fdc2ea43fa2b71f876e35d2bb7ee5f8c96f17f', // design/logo-options/logo-c.svg
  '6228637fe5e7b13a967515ee08a8b4f340994a21bb2247a1166b62e6a771ceff', // design/logo-options/logo-z-v1.svg
  '5d691fc2d8cb372f10da62f79fcd765e1066a5d50bca3859cf6000972ddcd294', // design/logo-options/logo-z-v2.svg
  'eb27c81fe43f2cc585ecee49a2216887738043fc68a32de0244f9dc6e68cd5a2', // design/logo-options/preview-z-dolphin.png
  '141dd4ec43c8a85e40e6c50a49351d0ed0a411f3eae33a16c286cb575e3fadbd', // design/logo-options/preview.png
  '9dc0fbdf3bd2e107cf83f3ce89b72e5eed40d1976509c6ec77ff98f2156323cc', // design/logo-options/preview.svg
  'e565fecdbd23254bc8773e22a6a18834c9bfd0e8ac8ae14d30e227804d100542', // desklink/app/src-tauri/icons/128x128.png
  'c307ca61847ce6c26df69c5b30977048c1043b15d2d42c07ceefd60c9d617a0c', // desklink/app/src-tauri/icons/128x128@2x.png
  '69ab3114421afd26b76a8f087f45270971228b30c02801a2eccb96af94f332a2', // desklink/app/src-tauri/icons/32x32.png
  'b17afd33560fe4d34a083cc492e29628fb8893baa2aa0e5d0882389ffc5ed7e0', // desklink/app/src-tauri/icons/64x64.png
  'e424d772e32cb3c8e7ed47cf4a42d16a2f89288c21436f51b1be735d137aa8d8', // desklink/app/src-tauri/icons/Square107x107Logo.png
  'b37304155829d259416ad7df81e25fe65ab384c6182b2227f7a946928c4f3dec', // desklink/app/src-tauri/icons/Square142x142Logo.png
  '12dda2a3cf00c4f8dff159eed36d79e778dc67160ea695264466e47b1b163962', // desklink/app/src-tauri/icons/Square150x150Logo.png
  'ba9c307a24a76bdf1a54fe702d7b1e295a889730ce4ddcff0b43914426fb874f', // desklink/app/src-tauri/icons/Square284x284Logo.png
  '86910b5d7b399a2c0f0d6ca203daa7fa8cdcb4897e28618b5f1eb8258fee4125', // desklink/app/src-tauri/icons/Square30x30Logo.png
  'e847fa77e2a72c43f9b351186ac30b21f5e9173518b2d8af0ccd60eea5d7f8ce', // desklink/app/src-tauri/icons/Square310x310Logo.png
  '13714342961984dff526991dc9a976f3e2e2d8eed1fce501f71560e0f3038eb5', // desklink/app/src-tauri/icons/Square44x44Logo.png
  'fbe676fcb2f21e044a37abde45943c5b9d3f81bdffe2274d7a48e70fd22b7356', // desklink/app/src-tauri/icons/Square71x71Logo.png
  '8ebba50f3b0ce4127d5591a0a262e94d529f7d34eb41368048274ddc35aa49d1', // desklink/app/src-tauri/icons/Square89x89Logo.png
  '08139b6204cb2e7d2b78f9fe46571df2342f2e1b67a3881c3f811bd815ad8b38', // desklink/app/src-tauri/icons/StoreLogo.png
  '1a68832ebd2f2bf7ab8c4a8a1353468fdef1bde92a907bca781c298ecc223715', // desklink/app/src-tauri/icons/icon.icns
  '602f67b7a0109076d9cfd52c6244489835ff5276a76d3af5c040a79eeede9bc5', // desklink/app/src-tauri/icons/icon.ico
  'da06669c124d5a7f8fbd900ef4c6556a79e8898162e207731c91a25bf7783980', // desklink/app/src-tauri/icons/icon.png
  '046805bf4193f3241ef5ebd3b4dc5cbf4e8a288958657b562dc7c76828d93404', // desklink/app/ui/logo-1024.png
  '5d691fc2d8cb372f10da62f79fcd765e1066a5d50bca3859cf6000972ddcd294', // desklink/app/ui/logo.svg
  '71fe4c954f93ce587a8f3cb32edd947fa200dc4bf6806a8b38c6d2e84fa6b58c', // desklink/mobile/android/app/src/main/res/mipmap-hdpi/ic_launcher.png
  '54e575ce53cfd6b5fb98a3df42f65325cefbaa62c4658afdea58c8d98b171c52', // desklink/mobile/android/app/src/main/res/mipmap-mdpi/ic_launcher.png
  'a7ac91310008d1ddb33e2293d750e00c71ff9409e8281e0395d0bff693901828', // desklink/mobile/android/app/src/main/res/mipmap-xhdpi/ic_launcher.png
  '400c7a563f74851a2c87bec950887923e301d4b82ef84c3a891c39bfe516fabd', // desklink/mobile/android/app/src/main/res/mipmap-xxhdpi/ic_launcher.png
  '19aa74bd56c40d4c6be334920273422f48306339b45b024a5c48592e38533596', // desklink/mobile/android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png
  '25275557036c336232379c9886633b6a37315ad8a86cd79c8b4c30af8d6d4f95', // desklink/mobile/assets/logo.png
  '5491482e7431b1c8ae35e86753bc35f5779302efcd5e0094a30af07057dc1af5', // desklink/server/mobile/icon-192.png
  '2dd837470caefec74a0501e2fdb92f9e9c020c4c03683d0fadbbb4d488e40287', // desklink/server/mobile/icon-512.png
  '5d691fc2d8cb372f10da62f79fcd765e1066a5d50bca3859cf6000972ddcd294', // desklink/server/mobile/logo.svg
].map((l) => l.replace(/\s*\/\/.*/, '').replace(/[', ]/g, '')).filter(Boolean));

const MASTER = 'design/logo/zaki-link-rings.svg';
const MASTER_SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200"><rect width="200" height="200" rx="46" fill="#FFFFFF"/><rect x="34" y="72" width="80" height="56" rx="28" fill="none" stroke="#0F2A3D" stroke-width="16"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#FFFFFF" stroke-width="26"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#0E7C7B" stroke-width="16"/></svg>';
const NAVY = [0x0f, 0x2a, 0x3d], TEAL = [0x0e, 0x7c, 0x7b];

// ---- a small PNG reader (8-bit RGB / RGBA, not interlaced: what the generator writes)
function png(buf) {
  if (buf.length < 33 || buf.readUInt32BE(0) !== 0x89504e47) throw new Error('not a PNG');
  const w = buf.readUInt32BE(16), h = buf.readUInt32BE(20), depth = buf[24], ctype = buf[25], interlace = buf[28];
  if (depth !== 8 || (ctype !== 6 && ctype !== 2) || interlace) throw new Error('PNG kind ' + depth + '/' + ctype + '/' + interlace + ' is not read here');
  const idat = [];
  for (let o = 8; o < buf.length;) { const len = buf.readUInt32BE(o), type = buf.toString('latin1', o + 4, o + 8); if (type === 'IDAT') idat.push(buf.subarray(o + 8, o + 8 + len)); o += 12 + len; }
  const raw = zlib.inflateSync(Buffer.concat(idat)), bpp = ctype === 6 ? 4 : 3, stride = w * bpp, px = Buffer.alloc(w * h * 4);
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < h; y++) {
    const f = raw[y * (stride + 1)], line = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= bpp ? line[i - bpp] : 0, b = prev[i], c = i >= bpp ? prev[i - bpp] : 0;
      let add = 0;
      if (f === 1) add = a; else if (f === 2) add = b; else if (f === 3) add = (a + b) >> 1;
      else if (f === 4) { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); add = pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
      line[i] = (line[i] + add) & 255;
    }
    for (let x = 0; x < w; x++) { px[(y * w + x) * 4] = line[x * bpp]; px[(y * w + x) * 4 + 1] = line[x * bpp + 1]; px[(y * w + x) * 4 + 2] = line[x * bpp + 2]; px[(y * w + x) * 4 + 3] = ctype === 6 ? line[x * bpp + 3] : 255; }
    prev = line;
  }
  return { w, h, px };
}
const near = (px, i, c, tol = 40) => px[i + 3] > 200 && Math.abs(px[i] - c[0]) <= tol && Math.abs(px[i + 1] - c[1]) <= tol && Math.abs(px[i + 2] - c[2]) <= tol;
const has = (img, c) => { for (let i = 0; i < img.px.length; i += 4) if (near(img.px, i, c)) return true; return false; };

// ---- 1. the master and its copies
let master = '';
try { master = rd(MASTER).toString('utf8').trim(); } catch { /* reported below */ }
check('the master drawing exists and is the two interlocked rings (navy + teal)', master === MASTER_SVG, master.slice(0, 80));
for (const p of ['desklink/app/ui/logo.svg', 'desklink/server/mobile/logo.svg']) {
  let t = ''; try { t = rd(p).toString('utf8').trim(); } catch { /* reported */ }
  check(p + ' is the master', t === MASTER_SVG);
}

// ---- 2. no old logo anywhere
const tracked = execFileSync('git', ['-C', ROOT, 'ls-files'], { encoding: 'utf8' }).split('\n').filter(Boolean);
const old = tracked.filter((f) => { try { return OLD_LOGO_SHA256.has(sha(fs.readFileSync(path.join(ROOT, f)))); } catch { return false; } });
check('no file in the repo is still one of the old logos / icons made from them', old.length === 0, old);
check('the old logo options folder is gone', !tracked.some((f) => /^design\/logo-options\//.test(f) || /logo-z-v\d/.test(f)), tracked.filter((f) => /logo-options|logo-z-v/.test(f)));

// ---- 3. PNG icons: size + the two colours
const T = 'desklink/app/src-tauri/icons/';
const sizes = {
  [T + '32x32.png']: 32, [T + '64x64.png']: 64, [T + '128x128.png']: 128, [T + '128x128@2x.png']: 256, [T + 'icon.png']: 512, [T + 'StoreLogo.png']: 50,
  'desklink/app/ui/logo-1024.png': 1024, 'desklink/mobile/assets/logo.png': 128, 'desklink/server/mobile/icon-192.png': 192, 'desklink/server/mobile/icon-512.png': 512,
};
for (const n of [30, 44, 71, 89, 107, 142, 150, 284, 310]) sizes[T + 'Square' + n + 'x' + n + 'Logo.png'] = n;
const RES = 'desklink/mobile/android/app/src/main/res/';
const dens = { mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 };
for (const [d, k] of Object.entries(dens)) sizes[RES + 'mipmap-' + d + '/ic_launcher.png'] = 48 * k;
for (const [f, s] of Object.entries(sizes)) {
  try { const im = png(rd(f)); check(f + ' is ' + s + 'x' + s + ' with both ring colours', im.w === s && im.h === s && has(im, NAVY) && has(im, TEAL), { w: im.w, h: im.h }); }
  catch (e) { check(f + ' is ' + s + 'x' + s + ' with both ring colours', false, e); }
}

// ---- 4. Android adaptive icon: foreground in the safe zone, background, monochrome, the XML that ties them
const xml = (p) => { try { return rd(p).toString('utf8'); } catch { return ''; } };
const ad = xml(RES + 'mipmap-anydpi-v26/ic_launcher.xml');
check('the adaptive icon XML names a background, a foreground and a monochrome layer', /<adaptive-icon/.test(ad) && /<background android:drawable="@color\/ic_launcher_background"/.test(ad) && /<foreground android:drawable="@mipmap\/ic_launcher_foreground"/.test(ad) && /<monochrome android:drawable="@mipmap\/ic_launcher_monochrome"/.test(ad), ad.slice(0, 200));
check('the adaptive background is white', /<color name="ic_launcher_background">#FFFFFF<\/color>/i.test(xml(RES + 'values/ic_launcher_background.xml')));
check('the manifest uses the launcher icon', /android:icon="@mipmap\/ic_launcher"/.test(xml('desklink/mobile/android/app/src/main/AndroidManifest.xml')));
for (const [d, k] of Object.entries(dens)) {
  const s = 108 * k;
  for (const layer of ['foreground', 'monochrome']) {
    const f = RES + 'mipmap-' + d + '/ic_launcher_' + layer + '.png';
    try {
      const im = png(rd(f));
      let ok = im.w === s && im.h === s, inkMax = 0, ink = 0;
      for (let y = 0; y < im.h; y++) for (let x = 0; x < im.w; x++) if (im.px[(y * im.w + x) * 4 + 3] > 8) { ink++; inkMax = Math.max(inkMax, Math.hypot(x + 0.5 - s / 2, y + 0.5 - s / 2)); }
      const safe = 33 * k + 1; // the launcher's guaranteed circle is 66dp across
      ok = ok && ink > 100 && inkMax <= safe && (layer === 'monochrome' || (has(im, NAVY) && has(im, TEAL)));
      check(f + ' is ' + s + 'px, has the rings, and all its ink is inside the 66dp safe circle', ok, { w: im.w, inkMax: +inkMax.toFixed(1), safe });
    } catch (e) { check(f + ' is ' + s + 'px, has the rings, and all its ink is inside the 66dp safe circle', false, e); }
  }
}

// ---- 5. Windows .ico and macOS .icns
try {
  const ico = rd(T + 'icon.ico'), n = ico.readUInt16LE(4), got = [];
  for (let i = 0; i < n; i++) { const e = 6 + i * 16, w = ico[e] || 256, off = ico.readUInt32LE(e + 12), len = ico.readUInt32LE(e + 8); const im = png(ico.subarray(off, off + len)); if (im.w === w && has(im, NAVY) && has(im, TEAL)) got.push(w); }
  check('icon.ico holds real PNG images 16..256 px with the ring colours', ico.readUInt16LE(2) === 1 && [16, 32, 48, 256].every((w) => got.includes(w)), got);
} catch (e) { check('icon.ico holds real PNG images 16..256 px with the ring colours', false, e); }
try {
  const icns = rd(T + 'icon.icns'), kinds = [];
  for (let o = 8; o < icns.length;) { kinds.push(icns.toString('latin1', o, o + 4)); o += icns.readUInt32BE(o + 4); }
  check('icon.icns is an icns file with the 128..1024 px images', icns.toString('latin1', 0, 4) === 'icns' && ['ic07', 'ic08', 'ic09', 'ic10'].every((k) => kinds.includes(k)), kinds);
} catch (e) { check('icon.icns is an icns file with the 128..1024 px images', false, e); }

console.log(failed ? '\n' + failed + ' check(s) FAILED' : '\nall logo checks passed');
process.exit(failed ? 1 : 0);
