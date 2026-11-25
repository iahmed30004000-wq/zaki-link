import fs from 'node:fs';
const list = await (await fetch('http://127.0.0.1:9222/json')).json();
const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const w = new Map(); ws.onmessage = (e) => { const m = JSON.parse(e.data); w.get(m.id)?.(m); };
const call = (method, params) => new Promise((res) => { const i = ++id; w.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
const ev = async (x) => { const r = await call('Runtime.evaluate', { expression: x, awaitPromise: true, returnByValue: true }); if (r.result.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description); return r.result.result.value; };
const must = (c, s) => { if (!c) throw new Error('FAILED: ' + s); console.log('ok  ' + s); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
await ev(`(()=>{ store.set('contacts', [{id:119489971,name:'DESKTOP-5TGEF5Q'},{id:599909204,name:'DESKTOP-TQNJP7B'}]); store.set('recent', [{id:119489971,name:'DESKTOP-5TGEF5Q',ts:1},{id:359255003,name:'PC-3',ts:1}]); renderContacts(); renderRecent(); })()`);
const open = (list, n) => ev(`document.querySelectorAll('#${list} .contact-edit')[${n}].click()`);
const fill = (o) => ev(`(()=>{ for (const [k,v] of Object.entries(${JSON.stringify(o)})) document.querySelector('#'+k).value=v; document.querySelector('#contact-form button[value=save]').click(); })()`);
// name + note + password
await open('contacts', 0);
must(await ev(`document.querySelector('#dlg-contact').open && document.querySelector('#ct-label').placeholder==='DESKTOP-5TGEF5Q'`), 'editor opens with the device name as hint');
await fill({ 'ct-label': 'لابتوب المحاسبة', 'ct-note': 'مكتب أحمد', 'ct-pw': 'abcd2345' });
await sleep(600);
let c = await ev(`store.get('contacts')`);
must(c[0].label === 'لابتوب المحاسبة' && c[0].note === 'مكتب أحمد' && c[0].pwe && !JSON.stringify(c).toUpperCase().includes('ABCD2345'), 'saved; password stored encrypted only');
must((await ev(`invoke('secret_unprotect', { data: store.get('contacts')[0].pwe })`)) === 'ABCD2345', 'password decrypts to what was typed');
must(await ev(`document.querySelector('#contacts').textContent.includes('لابتوب المحاسبة') && document.querySelector('#recent').textContent.includes('لابتوب المحاسبة')`), 'custom name shown in saved and recent lists');
must(!(await ev(`document.querySelector('#dlg-contact').open`)), 'dialog closed');
// a reconnect refresh keeps label + note
await ev(`saveContact(119489971, 'DESKTOP-5TGEF5Q', store.get('contacts')[0].pwe)`);
c = await ev(`store.get('contacts')`);
must(c[0].label === 'لابتوب المحاسبة' && c[0].note === 'مكتب أحمد', 'reconnect keeps the custom name and note');
// empty password field keeps it, checkbox removes it
await open('contacts', 0); await fill({ 'ct-label': 'محاسبة' }); await sleep(400);
must((await ev(`store.get('contacts')[0]`)).pwe === c[0].pwe, 'empty password field keeps the saved one');
await open('contacts', 0); await ev(`document.querySelector('#ct-pw-del').checked = true`); await fill({}); await sleep(400);
must(!(await ev(`store.get('contacts')[0]`)).pwe, 'checkbox removes the saved password');
// naming a device that is only in "recent" creates a contact
await open('recent', 1); await fill({ 'ct-label': 'جهاز المستودع' }); await sleep(400);
must((await ev(`contactOf(359255003)`)).label === 'جهاز المستودع', 'naming a recent device saves it');
// duplicate number refused, number change drops the password
await open('contacts', 0); await fill({ 'ct-id': '119 489 971' }); await sleep(300);
must(await ev(`document.querySelector('#dlg-contact').open`), 'a number that already exists is refused');
await ev(`document.querySelector('#dlg-contact').close('cancel')`);
const before = await ev(`contacts().map(x=>x.id)`);
await open('contacts', 0); await fill({ 'ct-pw': 'zzzz9999' }); await sleep(400);
await open('contacts', 0); await fill({ 'ct-id': '111 222 333' }); await sleep(400);
const after = await ev(`contacts()`);
must(after[0].id === 111222333 && !after[0].pwe && after.length === before.length, 'changing the number moves the row and drops the old password');
await open('contacts', 0);
const shot = await call('Page.captureScreenshot', { format: 'png' }); fs.writeFileSync('ct-dialog.png', Buffer.from(shot.result.data, 'base64'));
await ev(`document.querySelector('#dlg-contact').close('cancel')`);
const s2 = await call('Page.captureScreenshot', { format: 'png' }); fs.writeFileSync('ct-list.png', Buffer.from(s2.result.data, 'base64'));
console.log('CONTACTS PASSED'); process.exit(0);
