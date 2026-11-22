// Static server for the browser harness (not bundled into the app).
//   node app/test/serve.mjs            -> http://127.0.0.1:18471/harness.html
// Serves ../ui (vdec.js, p2p.js under test), this folder, and /out/* from H264_OUT
// (default <temp dir>/zakilink-h264-out: the streams written by `cargo test h264 -- --ignored`).
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const ui = path.resolve(here, '../ui');
const out = path.resolve(process.env.H264_OUT || path.join(os.tmpdir(), 'zakilink-h264-out'));
const PORT = Number(process.env.PORT || 18471);
const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8', '.json': 'application/json' };

function resolveFile(url) {
  const p = decodeURIComponent(new URL(url, 'http://x').pathname);
  const roots = p.startsWith('/out/') ? [[out, p.slice(5)]] : [[here, p === '/' ? 'harness.html' : p.slice(1)], [ui, p.slice(1)]];
  for (const [root, rel] of roots) {
    const f = path.resolve(root, rel);
    if (f.startsWith(root + path.sep) && fs.existsSync(f) && fs.statSync(f).isFile()) return f;
  }
  return null;
}

export const server = http.createServer((req, res) => {
  const f = resolveFile(req.url);
  if (!f) { res.writeHead(404); res.end('not found'); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream', 'cache-control': 'no-store' });
  fs.createReadStream(f).pipe(res);
});

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  server.listen(PORT, '127.0.0.1', () => console.log(`harness server on http://127.0.0.1:${PORT}/harness.html (streams from ${out})`));
}
