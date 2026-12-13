// Signs the staged helper with the SERVICE's own key (SERVICE_SIGNING_PRIVATE_KEY, a different key from the app updater's
// TAURI_SIGNING_PRIVATE_KEY), so a running service can verify, before it replaces itself, that a new helper really comes from the
// release process. The key is read from the environment only (content or a path) and never printed or written.
// Without that key an EMPTY placeholder `.sig` is staged (the installer config always lists the file) and the release does not fail:
// nobody accepts an empty signature, so the service simply does not upgrade itself (the button with UAC stays the way).
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';

export function signFile(file, { cwd, env = process.env } = {}) {
  const sig = file + '.sig';
  const key = env.SERVICE_SIGNING_PRIVATE_KEY || '';
  if (!key) {
    writeFileSync(sig, '');
    return { signed: false, sig };
  }
  // the CLI itself reads these two variables as its own options: hand them over explicitly instead (a path and the content conflict)
  const { TAURI_SIGNING_PRIVATE_KEY: _a, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: _b, SERVICE_SIGNING_PRIVATE_KEY: _c, SERVICE_SIGNING_PRIVATE_KEY_PASSWORD: _d, ...clean } = env;
  const isPath = existsSync(key) && statSync(key).isFile();
  // the CLI's own entry script run by node, not through a shell: no quoting, an empty password stays an argument
  const cli = createRequire(join(cwd, 'package.json')).resolve('@tauri-apps/cli/tauri.js');
  const args = [cli, 'signer', 'sign', isPath ? '--private-key-path' : '--private-key', key, '--password', env.SERVICE_SIGNING_PRIVATE_KEY_PASSWORD || '', file];
  const r = spawnSync(process.execPath, args, { cwd, env: clean, stdio: ['ignore', 'ignore', 'inherit'] });
  if (r.status !== 0 || !existsSync(sig) || readFileSync(sig, 'utf8').trim().length < 100) {
    throw new Error('signing the helper failed (the key is never shown; check SERVICE_SIGNING_PRIVATE_KEY and its password)');
  }
  return { signed: true, sig };
}
