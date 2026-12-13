// Makes every logo / icon of the project from ONE master drawing: design/logo/zaki-link-rings.svg.
//   node desklink/tools/make-logo.mjs            (needs Chrome / Chromium / Edge; set CHROME=<path> if it is not found)
// It writes: the two web copies of the SVG, the Windows app icons (png, ico, icns), the web page's PNG icons, the Android launcher
// icons (legacy square + adaptive foreground / monochrome in every density), and the in-app logo of the phone.
// Nothing here has a dependency: the browser draws the SVG, the PNG files are assembled by hand (ico / icns hold PNG images).
// desklink/server/test/logo.js checks the result in CI (colours, sizes, the Android safe zone, no old logo left).
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const DL = path.join(ROOT, 'desklink');
const MASTER = path.join(ROOT, 'design', 'logo', 'zaki-link-rings.svg');
const master = fs.readFileSync(MASTER, 'utf8').trim();

function chrome() {
  const c = [process.env.CHROME, process.env.EDGE, '/opt/pw-browsers/chromium/chrome', '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
    'C:/Program Files/Google/Chrome/Application/chrome.exe', 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean);
  for (const p of c) if (fs.existsSync(p)) return p;
  throw new Error('no Chrome / Chromium / Edge found: set CHROME=<path to the browser>');
}
const BROWSER = chrome();
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'zl-logo-'));

/** Draw `svg` at size x size px on a transparent background and return the PNG bytes. */
let n = 0;
function render(svg, size) {
  const id = ++n, svgFile = path.join(tmp, `d${id}.svg`), html = path.join(tmp, `d${id}.html`), out = path.join(tmp, `d${id}.png`);
  fs.writeFileSync(svgFile, svg);
  fs.writeFileSync(html, `<!doctype html><body style="margin:0;background:transparent"><img src="d${id}.svg" width="${size}" height="${size}" style="display:block">`);
  const r = spawnSync(BROWSER, ['--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars', '--default-background-color=00000000',
    `--window-size=${size},${size}`, `--screenshot=${out}`, 'file://' + html.replace(/\\/g, '/').replace(/^([A-Za-z]):/, '/$1:')], { stdio: 'ignore', timeout: 60000 });
  if (!fs.existsSync(out)) throw new Error(`the browser drew nothing for ${size}px (exit ${r.status})`);
  return fs.readFileSync(out);
}

const put = (rel, bytes) => { const p = path.join(ROOT, rel); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, bytes); console.log('wrote', rel); };

// ---- the rings alone (no white tile): for the Android adaptive layers. The drawing is centred and scaled so that its farthest ink
// point (74 units from the centre of the 200-unit master) lands at 31dp from the centre of the 108dp layer: inside the 33dp safe circle.
const RINGS = `<rect x="34" y="72" width="80" height="56" rx="28" fill="none" stroke="#0F2A3D" stroke-width="16"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#FFFFFF" stroke-width="26"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#0E7C7B" stroke-width="16"/>`;
const K = 31 / 74;
const T = `transform="translate(54 54) scale(${K}) translate(-100 -100)"`;
const foreground = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 108"><g ${T}>${RINGS}</g></svg>`;
// the monochrome layer is one colour with transparency: the white gap where the rings interlock must be a real hole, so the first
// ring is masked by the (wider) outline of the second
const monochrome = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 108"><defs><mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="200"><rect width="200" height="200" fill="#fff"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#000" stroke-width="26"/></mask></defs><g ${T}><rect x="34" y="72" width="80" height="56" rx="28" fill="none" stroke="#000" stroke-width="16" mask="url(#m)"/><rect x="86" y="72" width="80" height="56" rx="28" fill="none" stroke="#000" stroke-width="16"/></g></svg>`;

// ---- containers
function ico(images) { // [{size, png}]
  const head = Buffer.alloc(6); head.writeUInt16LE(1, 2); head.writeUInt16LE(images.length, 4);
  let off = 6 + 16 * images.length; const dir = [], data = [];
  for (const { size, png } of images) {
    const e = Buffer.alloc(16); e[0] = size >= 256 ? 0 : size; e[1] = size >= 256 ? 0 : size; e.writeUInt16LE(1, 4); e.writeUInt16LE(32, 6); e.writeUInt32LE(png.length, 8); e.writeUInt32LE(off, 12);
    dir.push(e); data.push(png); off += png.length;
  }
  return Buffer.concat([head, ...dir, ...data]);
}
function icns(entries) { // [{type, png}]
  const parts = entries.map(({ type, png }) => { const h = Buffer.alloc(8); h.write(type, 0, 'latin1'); h.writeUInt32BE(8 + png.length, 4); return Buffer.concat([h, png]); });
  const total = 8 + parts.reduce((a, p) => a + p.length, 0), head = Buffer.alloc(8); head.write('icns', 0, 'latin1'); head.writeUInt32BE(total, 4);
  return Buffer.concat([head, ...parts]);
}

// ---- 1. the SVG copies
put('desklink/app/ui/logo.svg', master + '\n');
put('desklink/server/mobile/logo.svg', master + '\n');

// ---- 2. Windows app icons
const TI = 'desklink/app/src-tauri/icons/';
const cache = new Map(); const at = (s) => { if (!cache.has(s)) cache.set(s, render(master, s)); return cache.get(s); };
for (const [f, s] of [['32x32.png', 32], ['64x64.png', 64], ['128x128.png', 128], ['128x128@2x.png', 256], ['icon.png', 512], ['StoreLogo.png', 50]]) put(TI + f, at(s));
for (const s of [30, 44, 71, 89, 107, 142, 150, 284, 310]) put(`${TI}Square${s}x${s}Logo.png`, at(s));
put(TI + 'icon.ico', ico([16, 24, 32, 48, 64, 128, 256].map((size) => ({ size, png: at(size) }))));
put(TI + 'icon.icns', icns([{ type: 'ic07', png: at(128) }, { type: 'ic08', png: at(256) }, { type: 'ic09', png: at(512) }, { type: 'ic10', png: at(1024) }]));
put('desklink/app/ui/logo-1024.png', at(1024));

// ---- 3. the web page (installable) and the phone's in-app logo
put('desklink/server/mobile/icon-192.png', at(192));
put('desklink/server/mobile/icon-512.png', at(512));
put('desklink/mobile/assets/logo.png', at(128));

// ---- 4. Android
const RES = 'desklink/mobile/android/app/src/main/res/';
const dens = { mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 };
for (const [d, k] of Object.entries(dens)) {
  put(`${RES}mipmap-${d}/ic_launcher.png`, at(48 * k)); // phones older than Android 8: the whole square
  put(`${RES}mipmap-${d}/ic_launcher_foreground.png`, render(foreground, 108 * k));
  put(`${RES}mipmap-${d}/ic_launcher_monochrome.png`, render(monochrome, 108 * k));
}
put(RES + 'mipmap-anydpi-v26/ic_launcher.xml', `<?xml version="1.0" encoding="utf-8"?>
<!-- Adaptive icon (Android 8+): white background + the two rings in the middle 2/3 (the launcher cuts any shape out of it);
     Android 13+ "themed icons" use the monochrome layer. Made by desklink/tools/make-logo.mjs from design/logo/zaki-link-rings.svg. -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background"/>
    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>
</adaptive-icon>
`);
put(RES + 'values/ic_launcher_background.xml', `<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#FFFFFF</color>
</resources>
`);
fs.rmSync(tmp, { recursive: true, force: true });
console.log('done');
