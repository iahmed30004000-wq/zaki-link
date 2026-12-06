// Shared helpers of the real-app CI checks (process table, WebView2 debugging port, a tiny check reporter).
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const PORT = 9333;
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const dataDir = path.join(process.env.LOCALAPPDATA || os.tmpdir(), 'ZakiLink');
export const state = { failed: false };
export const check = (ok, what, detail) => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`); if (!ok) { state.failed = true; if (detail !== undefined) console.log('     ' + JSON.stringify(detail)); } return ok; };

export function procs() {
  const r = spawnSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process -Filter \"Name='zakilink.exe'\" | Select-Object ProcessId,ParentProcessId,CommandLine | ConvertTo-Json -Compress"], { encoding: 'utf8' });
  const t = (r.stdout || '').trim();
  if (!t) return [];
  const j = JSON.parse(t);
  return (Array.isArray(j) ? j : [j]).map((p) => ({ pid: p.ProcessId, parent: p.ParentProcessId, cmd: p.CommandLine || '' }));
}
export const apps = () => procs().filter((p) => !p.cmd.includes('--watchdog'));
export const watchers = () => procs().filter((p) => p.cmd.includes('--watchdog'));
export async function until(fn, ms, step = 500) { const t0 = Date.now(); while (Date.now() - t0 < ms) { try { const v = await fn(); if (v) return v; } catch { /* not yet */ } await sleep(step); } return null; }
export function diagnostics(title) {
  console.log(`---- ${title}: processes`);
  console.log(JSON.stringify(procs(), null, 1));
  for (const f of ['audit.log']) { try { console.log(`---- ${f} (tail)`); console.log(fs.readFileSync(path.join(dataDir, f), 'utf8').split('\n').slice(-25).join('\n')); } catch (e) { console.log('(no ' + f + ')'); } }
  try { console.log('---- watchdog dir'); for (const f of fs.readdirSync(path.join(dataDir, 'watchdog'))) console.log(f, JSON.stringify(fs.readFileSync(path.join(dataDir, 'watchdog', f), 'utf8').slice(0, 60))); } catch { console.log('(no watchdog dir)'); }
}

export async function page(port = PORT) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  return list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
}
export async function evalIn(expr, { wait = true, port = PORT } = {}) {
  const t = await page(port);
  if (!t) throw new Error('no page');
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error('ws')); });
  const out = new Promise((res) => { ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id === 1) res(m); }; ws.onclose = () => res(null); });
  ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: expr, returnByValue: true, awaitPromise: wait } }));
  const m = wait ? await Promise.race([out, sleep(8000).then(() => null)]) : (await sleep(300), null);
  try { ws.close(); } catch { /* gone */ }
  return m?.result?.result?.value;
}

