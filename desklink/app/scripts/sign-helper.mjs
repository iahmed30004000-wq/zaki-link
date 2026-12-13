// Signs the staged helper with the project's updater key (the same TAURI_SIGNING_PRIVATE_KEY the installer is signed with), so a
// running service can verify, before it replaces itself, that a new helper really comes from the release process.
// The key is read from the environment only (content or a path, as the Tauri bundler accepts) and never printed or written.
// Without a key an EMPTY placeholder `.sig` is staged (the installer config always lists the file): nobody accepts an empty signature.
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs';

export function signFile(file, { cwd, env = process.env } = {}) {
  const sig = file + '.sig';
  const key = env.TAURI_SIGNING_PRIVATE_KEY || '';
  if (!key) {
    writeFileSync(sig, '');
    return { signed: false, sig };
  }
  // the CLI itself reads these two variables as its own options: hand them over explicitly instead (a path and the content conflict)
  const { TAURI_SIGNING_PRIVATE_KEY: _k, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: _p, ...clean } = env;
  const isPath = existsSync(key) && statSync(key).isFile();
  const args = ['--no-install', 'tauri', 'signer', 'sign', isPath ? '--private-key-path' : '--private-key', key, '--password', env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD || '', file];
  const r = spawnSync('npx', args, { cwd, env: clean, stdio: ['ignore', 'ignore', 'inherit'], shell: process.platform === 'win32' });
  if (r.status !== 0 || !existsSync(sig) || readFileSync(sig, 'utf8').trim().length < 100) {
    throw new Error('signing the helper failed (the key is never shown; check TAURI_SIGNING_PRIVATE_KEY and its password)');
  }
  return { signed: true, sig };
}
