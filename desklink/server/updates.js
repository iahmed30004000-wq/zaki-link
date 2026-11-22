// Auto-update feed for the desktop app (Tauri updater protocol).
//   GET /update/<target>/<current_version>  -> 200 {version, notes, pub_date, platforms:{...}} when newer, else 204
//   GET /update/files/<name>                -> the installer / signature (public: the installer is signed, the
//                                              app verifies the signature with the public key baked into it)
//   PUT /update/files/<name>                -> publish (needs `Authorization: Bearer $UPDATE_TOKEN`); latest.json is
//                                              the feed, everything else is a release file
// Files live in $DATA_DIR/updates (a Coolify persistent volume), so publishing never needs a redeploy.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { pipeline } from 'node:stream';

const MAX_UPLOAD = 64 * 1024 * 1024;
const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,120}$/;

function cmpVersion(a, b) {
  const pa = String(a).split(/[.+-]/).map((x) => parseInt(x, 10) || 0);
  const pb = String(b).split(/[.+-]/).map((x) => parseInt(x, 10) || 0);
  for (let i = 0; i < 3; i++) if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0);
  return 0;
}

function tokenOk(req, token) {
  if (!token) return false;
  const given = String(req.headers.authorization || '').replace(/^Bearer\s+/i, '');
  const a = crypto.createHash('sha256').update(given).digest();
  const b = crypto.createHash('sha256').update(token).digest();
  return crypto.timingSafeEqual(a, b);
}

export function createUpdateHandler({ dataDir, token = process.env.UPDATE_TOKEN || '' }) {
  const dir = path.join(dataDir, 'updates');
  fs.mkdirSync(dir, { recursive: true });
  const reply = (res, code, body, type = 'application/json') => {
    res.writeHead(code, body === undefined ? {} : { 'content-type': type, 'cache-control': 'no-store' });
    res.end(body);
  };

  return function handle(req, res) {
    const url = new URL(req.url, 'http://x');
    if (!url.pathname.startsWith('/update/')) return false;
    const parts = url.pathname.split('/').filter(Boolean); // ['update', ...]

    // feed
    if (req.method === 'GET' && parts.length === 3 && parts[1] !== 'files') {
      const current = decodeURIComponent(parts[2]);
      try {
        const feed = JSON.parse(fs.readFileSync(path.join(dir, 'latest.json'), 'utf8'));
        if (typeof feed.version === 'string' && cmpVersion(feed.version, current) > 0) reply(res, 200, JSON.stringify(feed));
        else reply(res, 204);
      } catch { reply(res, 204); }
      return true;
    }

    if (parts.length === 3 && parts[1] === 'files') {
      const name = decodeURIComponent(parts[2]);
      if (!NAME_RE.test(name)) { reply(res, 400); return true; }
      const file = path.join(dir, name);

      if (req.method === 'GET') {
        fs.stat(file, (err, st) => {
          if (err || !st.isFile()) return reply(res, 404);
          res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-length': st.size, 'cache-control': 'no-store' });
          pipeline(fs.createReadStream(file), res, () => {});   // closes the fd when the client aborts
        });
        return true;
      }

      if (req.method === 'PUT') {
        if (!tokenOk(req, token)) { reply(res, token ? 401 : 404); req.resume(); return true; }
        const tmp = `${file}.${process.pid}.tmp`;
        const out = fs.createWriteStream(tmp);
        let size = 0, failed = false;
        const fail = (code) => { if (failed) return; failed = true; out.destroy(); fs.rm(tmp, { force: true }, () => {}); reply(res, code); };
        req.on('data', (c) => { size += c.length; if (size > MAX_UPLOAD) { fail(413); req.destroy(); } });
        req.on('error', () => fail(400));
        out.on('error', () => fail(500));
        out.on('finish', () => {
          if (failed) return;
          if (name === 'latest.json') {
            try { const j = JSON.parse(fs.readFileSync(tmp, 'utf8')); if (typeof j.version !== 'string' || !j.platforms) throw new Error('bad'); }
            catch { return fail(422); }
          }
          fs.rename(tmp, file, (err) => (err ? fail(500) : reply(res, 200, JSON.stringify({ ok: true, name, size }))));
        });
        req.pipe(out);
        return true;
      }
    }
    reply(res, 404);
    return true;
  };
}
