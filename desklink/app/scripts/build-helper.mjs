// Builds the secure-desktop helper (release) and stages it as a bundle resource for the NSIS installer:
//   helper/  --cargo build --release-->  <target>/release/zakilink-helper.exe  -->  src-tauri/resources/zakilink-helper.exe
// Fails loudly if the exe is missing or implausibly small, so an installer is never built without it.
// CARGO_TARGET_DIR is honoured (the project builds with a short out-of-tree target dir).
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { signFile } from './sign-helper.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const manifest = join(root, 'helper', 'Cargo.toml');
const netManifest = join(root, 'prelogin', 'Cargo.toml');
const target = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(root, 'helper', 'target');

const r = spawnSync('cargo', ['build', '--release', '-j', '2', '--manifest-path', manifest], {
  stdio: 'inherit', env: { ...process.env, CARGO_TARGET_DIR: target },
});
if (r.status !== 0) { console.error('helper build failed'); process.exit(r.status || 1); }
// the pre-login host's network process (its own crate: the service itself has no network code)
const rn = spawnSync('cargo', ['build', '--release', '-j', '2', '--manifest-path', netManifest, '--bin', 'zakilink-net'], {
  stdio: 'inherit', env: { ...process.env, CARGO_TARGET_DIR: target },
});
if (rn.status !== 0) { console.error('zakilink-net build failed'); process.exit(rn.status || 1); }

const built = join(target, 'release', 'zakilink-helper.exe');
if (!existsSync(built)) { console.error('missing ' + built); process.exit(1); }
const size = statSync(built).size;
if (size < 200 * 1024) { console.error(`${built} is only ${size} bytes: refusing to stage it`); process.exit(1); }

const out = join(root, 'src-tauri', 'resources');
mkdirSync(out, { recursive: true });
copyFileSync(built, join(out, 'zakilink-helper.exe'));
const { signed } = signFile(join(out, 'zakilink-helper.exe'), { cwd: root });
console.log(signed ? 'signed the helper with the service key (the service checks this before it upgrades itself)' : 'no service signing key here: staged an empty signature (the service will not upgrade itself from this build)');

const builtNet = join(target, 'release', 'zakilink-net.exe');
if (!existsSync(builtNet)) { console.error('missing ' + builtNet); process.exit(1); }
const netSize = statSync(builtNet).size;
if (netSize < 200 * 1024) { console.error(`${builtNet} is only ${netSize} bytes: refusing to stage it`); process.exit(1); }
copyFileSync(builtNet, join(out, 'zakilink-net.exe'));
const netSigned = signFile(join(out, 'zakilink-net.exe'), { cwd: root }).signed;
console.log(netSigned ? 'signed zakilink-net.exe with the service key (the installer only takes it if this verifies)' : 'no service signing key here: zakilink-net.exe has an empty signature (the installer will skip it, the pre-login host stays unavailable)');
console.log(`staged ${join(out, 'zakilink-net.exe')} (${(netSize / 1024).toFixed(0)} KB)`);
console.log(`staged ${join(out, 'zakilink-helper.exe')} (${(size / 1024).toFixed(0)} KB)`);
