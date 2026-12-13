#!/usr/bin/env node
// What every merge to main publishes (used by .github/workflows/release.yml, tested by server/test/release.js):
//   - the version numbers: one per merge, always higher than the one before (the number of commits on main is the counter), for
//     BOTH apps, and higher than what is installed today (Windows 0.9.1, Android 1.0.1+2);
//   - the two feeds the installed apps read from the relay's update files (server/updates.js):
//       latest.json   the Windows app (Tauri updater protocol, `GET /update/windows-x86_64/<current>` -> 200 {version, platforms}),
//       android.json  the phone app (lib/core/app_update.dart).
// Nothing here talks to the network; the workflow uploads what these commands write.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const WINDOWS_LINE = [0, 10];   // 0.10.<n>: above 0.9.x, which is what is installed today
export const ANDROID_LINE = [1, 1];    // 1.1.<n>+<n>: above 1.0.1+2

export function versions(count) {
  const n = Number(count);
  if (!Number.isInteger(n) || n < 3 || n > 2_000_000) throw new Error('count must be an integer of at least 3, below 2 million (the number of commits on main)');
  return { windows: `${WINDOWS_LINE.join('.')}.${n}`, android: { name: `${ANDROID_LINE.join('.')}.${n}`, build: n } };
}

const iso = (now) => (now ?? new Date()).toISOString().replace(/\.\d+Z$/, 'Z');

export function windowsFeed({ version, notes = '', signature, url, now }) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('bad version');
  if (!signature || !/^[A-Za-z0-9+/=\r\n]+$/.test(signature)) throw new Error('the installer signature is missing or not base64');
  if (!/^https:\/\/[A-Za-z0-9.-]+(:\d+)?\/update\/files\/[A-Za-z0-9][A-Za-z0-9._ %+-]*$/.test(url)) throw new Error('bad installer url');
  return { version, notes: String(notes).slice(0, 300), pub_date: iso(now), platforms: { 'windows-x86_64': { signature: signature.trim(), url } } };
}

export function androidFeed({ version, build, file, size, sha256, notes = '', now }) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('bad version');
  if (!Number.isInteger(build) || build < 1) throw new Error('bad build');
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,120}\.apk$/.test(file)) throw new Error('bad file name');
  if (!Number.isInteger(size) || size < 1 || size > 60 * 1024 * 1024) throw new Error('bad size (the relay accepts uploads up to 64 MB)');
  if (!/^[0-9a-f]{64}$/.test(sha256)) throw new Error('bad sha256');
  return { version, build, file, size, sha256, notes: String(notes).slice(0, 300), pub_date: iso(now) };
}

// the Windows app's version lives in three files; only the first `version` of each is touched
export function stampWindows(appDir, version) {
  const files = [
    ['src-tauri/tauri.conf.json', /("version"\s*:\s*")[^"]+(")/],
    ['package.json', /("version"\s*:\s*")[^"]+(")/],
    ['src-tauri/Cargo.toml', /^(version\s*=\s*")[^"]+(")/m],
  ];
  for (const [rel, re] of files) {
    const p = path.join(appDir, rel);
    const s = fs.readFileSync(p, 'utf8');
    if (!re.test(s)) throw new Error(`no version in ${rel}`);
    fs.writeFileSync(p, s.replace(re, `$1${version}$2`));
  }
}

function cli(argv) {
  const [cmd, ...rest] = argv;
  const arg = (k, d) => { const i = rest.indexOf('--' + k); return i >= 0 ? rest[i + 1] : d; };
  const need = (k) => { const v = arg(k); if (v === undefined) throw new Error(`--${k} is required`); return v; };
  if (cmd === 'versions') {
    const v = versions(need('count'));
    console.log(`WINDOWS_VERSION=${v.windows}\nANDROID_VERSION=${v.android.name}\nANDROID_BUILD=${v.android.build}`);
  } else if (cmd === 'windows-feed') {
    fs.writeFileSync(need('out'), JSON.stringify(windowsFeed({ version: need('version'), notes: arg('notes', ''), signature: fs.readFileSync(need('sig'), 'utf8'), url: need('url') })));
  } else if (cmd === 'android-feed') {
    fs.writeFileSync(need('out'), JSON.stringify(androidFeed({ version: need('version'), build: Number(need('build')), file: need('file'), size: Number(need('size')), sha256: need('sha256'), notes: arg('notes', '') })));
  } else if (cmd === 'stamp-windows') {
    stampWindows(need('app'), need('version'));
  } else {
    console.error('usage: release.mjs versions --count N | windows-feed ... | android-feed ... | stamp-windows --app DIR --version V');
    process.exit(2);
  }
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) cli(process.argv.slice(2));
