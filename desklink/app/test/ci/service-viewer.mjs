// A phone-like viewer for the real-Windows service check (service-e2e.ps1): connects to the loopback relay the check started, answers the
// host's challenge with the password, and prints ONE JSON line: what the host said, and how many JPEG frames arrived while it held the
// session. Usage: node service-viewer.mjs <ws://relay> <host id> <password> [holdSeconds]
// The password comes from the environment variable ZL_CI_PASSWORD when set (never on a command line a log could show).
import crypto from 'node:crypto';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const WebSocket = createRequire(path.join(here, '../../../server/package.json'))('ws');
const [url, idArg, pwArg, holdArg] = process.argv.slice(2);
const pw = process.env.ZL_CI_PASSWORD || pwArg || '';
const hostId = Number(idArg);
const hold = Number(holdArg || 0) * 1000;
const out = (o) => { console.log(JSON.stringify(o)); process.exit(0); };

const ws = new WebSocket(url);
const myId = 200000000 + Math.floor(Math.random() * 99999999);
const key = crypto.randomBytes(16).toString('hex');
let frames = 0;
let accepted = false;
const give = setTimeout(() => out({ result: 'timeout', frames }), 60000);
const mac = (nonce) => crypto.createHmac('sha256', pw.replace(/\s+/g, '').toUpperCase()).update(nonce).digest('hex');
ws.on('error', (e) => out({ result: 'error', error: String(e.message || e) }));
ws.on('open', () => ws.send(JSON.stringify({ t: 'register', id: myId, key })));
ws.on('message', (d, isBin) => {
  if (isBin) { if (Buffer.from(d)[4] === 1) frames++; return; }
  const m = JSON.parse(d.toString());
  if (m.t === 'registered') ws.send(JSON.stringify({ t: 'connect', to: hostId }));
  else if (m.t === 'challenge') ws.send(JSON.stringify({ t: 'auth', to: hostId, mac: mac(m.nonce) }));
  else if (m.t === 'reject') { clearTimeout(give); out({ result: 'reject', reason: m.reason }); }
  else if (m.t === 'accept') {
    accepted = true;
    if (!hold) { clearTimeout(give); ws.send(JSON.stringify({ t: 'bye', to: hostId, reason: 'closed' })); setTimeout(() => out({ result: 'accept', perms: m.perms, name: m.name, frames }), 300); return; }
    ws.send(JSON.stringify({ t: 'ctrl', to: hostId, op: 'refresh' }));
    clearTimeout(give);
    setTimeout(() => { ws.send(JSON.stringify({ t: 'bye', to: hostId, reason: 'closed' })); setTimeout(() => out({ result: 'accept', perms: m.perms, name: m.name, frames }), 300); }, hold);
  } else if (m.t === 'error' && !accepted) { clearTimeout(give); out({ result: 'error', error: m.reason || m.code || 'relay error' }); }
});
