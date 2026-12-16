// The Windows app asks about a new version by itself (a window with two buttons), never in the middle of a session, and «not now» lasts
// until the app is opened next time. The app needs a window to run, so this checks the shipped files.
import assert from 'node:assert/strict';
import fs from 'node:fs';

const ui = (f) => fs.readFileSync(new URL('../../app/ui/' + f, import.meta.url), 'utf8');
const html = ui('index.html'), js = ui('app.js'), i18n = ui('i18n.js');

assert.match(html, /<dialog id="dlg-update"/, 'the window exists');
assert.match(html, /id="upd-later"[^>]*>/, '«not now»');
assert.match(html, /id="upd-install"[^>]*>/, '«download and install»');
for (const k of ['update_dlg_title', 'update_dlg_body', 'update_install', 'update_later']) assert.ok(new RegExp('\\b' + k + ':').test(i18n), k);
assert.match(i18n, /update_install: 'نزّل وثبّت'/);
assert.match(i18n, /update_later: 'مش هلق'/);
assert.match(js, /store\.get\('autoupdate2', true\)/, 'the automatic install is ON unless the person turned it off');
assert.match(js, /setTimeout\(checkUpdate, 3000\)/, 'the first look is a few seconds after the app opens');
assert.match(js, /function maybeAskUpdate\(\)/);
assert.match(js, /d\.open \|\| !updateIdle\(\)\) return/, 'never over another window or in the middle of a session');
assert.match(js, /upd\.askedFor = upd\.found\.version/, '«not now» is kept for this run only (in memory)');
assert.match(js, /setInterval\(checkUpdate, 3600_000\)/, 'looks every hour');
assert.match(js, /if \(rv === 'install'\) return void installUpdate\(\)/);
assert.match(js, /if \(await updatesOff\) return;/, 'a CI build driven by a test never updates itself');
assert.match(js, /invoke\('updates_disabled'\)/);
const rs = fs.readFileSync(new URL('../../app/src-tauri/src/main.rs', import.meta.url), 'utf8');
assert.match(rs, /fn updates_disabled\(\) -> bool/);
assert.match(rs, /#\[cfg\(not\(debug_assertions\)\)\]\s*let off = false;/, 'the shipped build is never switched off');
assert.match(rs, /\n\s+updates_disabled,\r?\n/, 'registered as a command');
console.log('update prompt: all checks passed');
