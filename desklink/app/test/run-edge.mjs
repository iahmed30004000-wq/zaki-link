// Runs harness.html in headless Edge (same engine/codecs as the app's WebView2) and prints the JSON report.
//   node app/test/run-edge.mjs            (exit code 0 = all passed)
// Env: EDGE (msedge.exe path), H264_OUT (streams), WORK (scratch dir), PORT (static, 18471), CDP (18473).
// Uses the DevTools protocol instead of --dump-dom/--virtual-time-budget: virtual time would fire the
// connect timeouts before the (real-time) ICE handshake finishes. It only ever kills the Edge it spawned.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { server } from './serve.mjs';

const EDGE = process.env.EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const WORK = process.env.WORK || 'C:/Users/LOQ/dlt-h264p2p';
const PORT = Number(process.env.PORT || 18471);
const CDP = Number(process.env.CDP || 18473);
const TIMEOUT_MS = Number(process.env.TIMEOUT_MS || 120000);

await new Promise((r) => server.listen(PORT, '127.0.0.1', r));
fs.mkdirSync(`${WORK}/edge`, { recursive: true });
const edge = spawn(EDGE, [
  '--headless=new', `--remote-debugging-port=${CDP}`, `--user-data-dir=${WORK}/edge`,
  '--disable-features=WebRtcHideLocalIpsWithMdns',      // mirrors the app's flag
  '--no-first-run', '--no-default-browser-check', 'about:blank',
], { stdio: 'ignore' });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let code = 2;
try {
  let target = null;
  for (let i = 0; i < 100 && !target; i++) {
    try { target = (await (await fetch(`http://127.0.0.1:${CDP}/json/list`)).json()).find((t) => t.type === 'page'); } catch { /* not up yet */ }
    if (!target) await sleep(200);
  }
  if (!target) throw new Error('Edge did not start');
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = () => j(new Error('cdp connect failed')); });
  let id = 0; const waiting = new Map();
  ws.onmessage = (ev) => { const m = JSON.parse(ev.data); if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); } };
  const call = (method, params = {}) => new Promise((r) => { const n = ++id; waiting.set(n, r); ws.send(JSON.stringify({ id: n, method, params })); });
  const evalJs = async (expression) => (await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;

  await call('Page.enable');
  await call('Page.navigate', { url: `http://127.0.0.1:${PORT}/harness.html` });
  const t0 = Date.now();
  let done = false;
  while (Date.now() - t0 < TIMEOUT_MS && !done) { await sleep(500); done = (await evalJs('window.__done === true')) === true; }
  const text = await evalJs("document.getElementById('result').textContent");
  console.log(text);
  code = done && JSON.parse(text).pass ? 0 : 1;
  ws.close();
} catch (e) {
  console.error(String(e));
} finally {
  try { edge.kill(); } catch { /* gone */ }
  if (process.platform === 'win32' && edge.pid) spawnSync('taskkill', ['/PID', String(edge.pid), '/T', '/F'], { stdio: 'ignore' });
  server.close();
  setTimeout(() => process.exit(code), 300);
}
