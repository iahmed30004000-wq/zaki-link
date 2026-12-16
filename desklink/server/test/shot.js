// Screenshots of the remote screen (app/ui): a toolbar button that saves AND copies, and a right-click menu that offers each. The app
// needs a window to run, so this checks the shipped files: the elements exist, the words exist, and a right-click that belongs to the
// other screen (control on, not view-only) is not taken for the menu unless Shift is held.
import assert from 'node:assert/strict';
import fs from 'node:fs';

const ui = (f) => fs.readFileSync(new URL('../../app/ui/' + f, import.meta.url), 'utf8');
const html = ui('index.html'), js = ui('app.js'), i18n = ui('i18n.js'), css = ui('style.css');

for (const id of ['btn-shot', 'shot-menu', 'shot-save', 'shot-copy', 'i-shot']) assert.ok(html.includes(`id="${id}"`), 'index.html has #' + id);
assert.ok(/#shot-menu|\.shot-menu/.test(css), 'the menu has its style');
for (const [, k] of js.matchAll(/\bt\('(shot_[a-z_]+)'/g)) assert.ok(new RegExp('\\b' + k + ':').test(i18n), 'missing i18n key: ' + k);
for (const k of ['shot_btn', 'shot_save', 'shot_copy', 'shot_saved', 'shot_copied', 'shot_fail', 'shot_copy_fail', 'shot_none']) assert.ok(new RegExp('\\b' + k + ':').test(i18n), k);
assert.match(js, /takeShot\(a, 'both'\)/, 'the toolbar button saves and copies');
assert.match(js, /if \(!can\(\) \|\| e\.shiftKey\) openShotMenu/, 'the menu opens on a view-only screen or with Shift');
assert.match(js, /e\.button === 2 && e\.shiftKey\) \{ swallowedRight = true; return; \}/, 'Shift + right-click is not sent to the other screen');
assert.match(js, /clip\.seq = await invoke\('clip_seq'\)/, 'the copied picture is noted as ours: the clipboard sync does not send it back to the other screen');
assert.match(js, /s\.deskState === 'protected'\) return res\(null\)/, 'a protected (lock / UAC) screen is never saved or copied');
assert.match(js, /invoke\('file_open_write'/, 'saved through the same safe writer as received files (the Downloads folder)');
assert.ok(!/<script(?![^>]*\bsrc=)/i.test(html), 'still no inline script');
console.log('screenshot: all checks passed');
