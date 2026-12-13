//! The service upgrades ITSELF without a UAC window (step 8-2), and only under these rules (all pure here, tested by tests/upgrade.rs):
//!
//!  * the new file must carry a signature made with the project's updater key (the one whose public half is inside every installed app,
//!    `plugins.updater.pubkey`), for exactly this file name. Anybody can ask; only a file the release process signed is accepted.
//!  * it must be strictly NEWER than what is installed, judged by the signing time inside the signed comment (so an old signed release is
//!    never put back, even though its signature is genuine).
//!  * the bytes that are checked are the bytes that are written (the file is read once into memory), and the caller's own rights are used
//!    to read it (the Windows glue impersonates the caller), so this is not a way to read files the caller cannot read.
//!  * not while a viewer is driving the secure desktop, and only for an elevated administrator or, in the unattended mode, the user.

use super::ctl::PipeKind;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use minisign_verify::{PublicKey, Signature};
use std::io;
use std::path::Path;

/// The service's OWN public key (a different key from the app updater's, so a leaked app-release key is not code execution as SYSTEM).
/// Lives in `helper/service-pubkey.txt` (public, one line, `#` comments allowed); EMPTY until the owner adds it, and then no self-upgrade
/// is ever accepted (the upgrade button with UAC keeps working as before).
const SERVICE_PUBKEY_FILE: &str = include_str!("../../service-pubkey.txt");
/// Largest helper file accepted (the real one is about 1 MB) and largest signature file.
pub const MAX_EXE: usize = 16 * 1024 * 1024;
pub const MAX_SIG: usize = 4 * 1024;
pub const HELPER_EXE_NAME: &str = "zakilink-helper.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeError {
    /// no signature file (or an empty one: an unsigned build)
    NoSignature,
    /// the signature file is not a signature
    BadSignature,
    /// the public key is not a key
    BadKey,
    /// the signature does not match these bytes under this key
    Bad,
    /// genuine, but signed for another file name
    WrongFile,
    /// this build has no service key (the owner has not added one): nothing can be accepted
    NoKey,
}

impl UpgradeError {
    /// Stable code in the answer to the app.
    pub fn code(self) -> &'static str {
        match self {
            UpgradeError::NoSignature => "no_signature",
            UpgradeError::BadSignature | UpgradeError::BadKey | UpgradeError::Bad => "bad_signature",
            UpgradeError::WrongFile => "wrong_file",
            UpgradeError::NoKey => "no_key",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verified {
    /// when the release process signed it (unix seconds, from the signed trusted comment)
    pub timestamp: u64,
}

fn b64_text(s: &str) -> Option<String> {
    String::from_utf8(STANDARD.decode(s.trim()).ok()?).ok()
}

/// `timestamp:<unix>\tfile:<name>` (what `tauri signer sign` writes as the trusted comment).
fn parse_comment(c: &str) -> (Option<u64>, Option<&str>) {
    let mut ts = None;
    let mut file = None;
    for part in c.split('\t') {
        if let Some(v) = part.strip_prefix("timestamp:") {
            ts = v.trim().parse::<u64>().ok();
        } else if let Some(v) = part.strip_prefix("file:") {
            file = Some(v.trim());
        }
    }
    (ts, file)
}

pub fn verify(bytes: &[u8], sig_b64: &str, pubkey_b64: &str, expected_name: &str) -> Result<Verified, UpgradeError> {
    if sig_b64.trim().is_empty() {
        return Err(UpgradeError::NoSignature);
    }
    let pk = b64_text(pubkey_b64).and_then(|t| PublicKey::decode(&t).ok()).ok_or(UpgradeError::BadKey)?;
    let sig = b64_text(sig_b64).and_then(|t| Signature::decode(&t).ok()).ok_or(UpgradeError::BadSignature)?;
    if bytes.is_empty() {
        return Err(UpgradeError::Bad);
    }
    pk.verify(bytes, &sig, true).map_err(|_| UpgradeError::Bad)?;
    let (ts, file) = parse_comment(sig.trusted_comment());
    if file != Some(expected_name) {
        return Err(UpgradeError::WrongFile);
    }
    Ok(Verified { timestamp: ts.ok_or(UpgradeError::BadSignature)? })
}

/// The first line of the key file that is neither empty nor a `#` comment, if it looks like a key (no spaces inside).
pub fn parse_pubkey_file(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
    if line.chars().any(char::is_whitespace) {
        return None;
    }
    Some(line.to_string())
}

/// The service's public key of this build, if the owner added one.
pub fn service_pubkey() -> Option<&'static str> {
    static KEY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    KEY.get_or_init(|| parse_pubkey_file(SERVICE_PUBKEY_FILE)).as_deref()
}

/// `verify` with the service's own key and the helper's file name (the only thing the service and the installer ever accept).
pub fn verify_for_service(bytes: &[u8], sig_b64: &str) -> Result<Verified, UpgradeError> {
    verify_for_service_file(bytes, sig_b64, HELPER_EXE_NAME)
}

/// The same for another file the release signs with the service key (the net process, `zakilink-net.exe`): the name inside the signature must match.
pub fn verify_for_service_file(bytes: &[u8], sig_b64: &str, file_name: &str) -> Result<Verified, UpgradeError> {
    let key = service_pubkey().ok_or(UpgradeError::NoKey)?;
    verify(bytes, sig_b64, key, file_name)
}

/// The signing time written in a signature file, WITHOUT checking the signature (the app uses it only to decide whether to ask; the
/// service checks for real).
pub fn sig_timestamp(sig_b64: &str) -> Option<u64> {
    let sig = Signature::decode(&b64_text(sig_b64)?).ok()?;
    parse_comment(sig.trusted_comment()).0
}

/// Only a strictly newer signature is an upgrade; an unsigned file (0) never is.
pub fn is_newer(installed_ts: u64, candidate_ts: u64) -> bool {
    candidate_ts > 0 && candidate_ts > installed_ts
}

/// The signing time of the installed helper as the service keeps it (`{"ts":N}` in its admin-only data folder). Junk means 0.
pub fn parse_stored_ts(b: &[u8]) -> u64 {
    if b.len() > 4096 {
        return 0;
    }
    serde_json::from_slice::<serde_json::Value>(b).ok().and_then(|v| v.get("ts").and_then(|t| t.as_u64())).unwrap_or(0)
}

pub fn stored_ts_json(ts: u64) -> String {
    format!("{{\"ts\":{ts}}}")
}

fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// May this path be offered as the new helper? An absolute drive or share path to a file named exactly `zakilink-helper.exe`.
pub fn exe_path_ok(path: &str, installed: &str) -> bool {
    if path.is_empty() || path.len() > 260 || path.chars().any(|c| c.is_control()) {
        return false;
    }
    let p = path.replace('/', "\\");
    if p.starts_with("\\\\?\\") || p.starts_with("\\\\.\\") {
        return false; // device / extended-length paths
    }
    let b = p.as_bytes();
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = p.starts_with("\\\\") && p.len() > 4;
    if !drive && !unc {
        return false;
    }
    // a colon is only the drive's (no alternate data streams), no parent hops, no trailing space or dot
    if p[if drive { 2 } else { 0 }..].contains(':') || p.split('\\').any(|s| s == "..") || p.ends_with(' ') || p.ends_with('.') {
        return false;
    }
    let name = p.rsplit('\\').next().unwrap_or("");
    name.eq_ignore_ascii_case(HELPER_EXE_NAME) && norm(&p) != norm(installed)
}

/// Who may ask, and when. `Err` is the code in the answer.
pub fn gate(kind: PipeKind, elevated_admin: bool, unattended_enabled: bool, armed: bool) -> Result<(), &'static str> {
    match kind {
        PipeKind::Admin if !elevated_admin => return Err("not_admin"),
        PipeKind::User if !unattended_enabled => return Err("unattended_off"),
        _ => {}
    }
    if armed {
        return Err("busy");
    }
    Ok(())
}

/// Put `bytes` in place of `dir\name`: written beside it first, the old file (a running exe can be renamed, never deleted) kept as
/// `name.removed`, and undone if the last step fails. Nothing is changed when the folder cannot be written.
pub fn swap_in(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if name.is_empty() || name.contains(['\\', '/', ':']) || name == "." || name == ".." {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad file name"));
    }
    let cur = dir.join(name);
    let new = dir.join(format!("{name}.new"));
    let old = dir.join(format!("{name}.removed"));
    let _ = std::fs::remove_file(&new);
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&new)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let _ = std::fs::remove_file(&old);
    let had = cur.exists();
    if had {
        if let Err(e) = std::fs::rename(&cur, &old) {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&new, &cur) {
        if had {
            let _ = std::fs::rename(&old, &cur);
        }
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}

/// Files a previous upgrade left beside the exe (the old exe was renamed away because it was running; a half-written new one).
pub fn clean_leftovers(exe: &Path) {
    let Some(dir) = exe.parent() else { return };
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.ends_with(".removed") || n.ends_with(".new") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Undo a `swap_in` whose result was refused afterwards: the old file comes back.
pub fn undo_swap(dir: &Path, name: &str) {
    let cur = dir.join(name);
    let _ = std::fs::remove_file(&cur);
    let _ = std::fs::rename(dir.join(format!("{name}.removed")), &cur);
}
