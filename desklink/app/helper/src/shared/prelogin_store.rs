//! Where the pre-login host's credentials live (8-3c), pure parts: the formats, the limits, the rules.
//!
//!  * `ProgramData\ZakiLink\prelogin.json`: the address, id, name and session limit in the clear (not secret), and the key + password
//!    encrypted with MACHINE-scope DPAPI (the service reads it before anybody logs in). Machine-scope DPAPI can be decrypted by any local
//!    process that can read the blob, so the FILE is created with a protected DACL of SYSTEM + Administrators only (`STORE_SDDL`) and is
//!    refused by the reader unless its real ACL says so (`aclcheck::check_confidential`).
//!  * written ONLY by the elevated helper (`--prelogin-set`), from a hand-over file the app prepares in the user's own folder
//!    (`handoff_path_ok`); removed with the service mode (uninstall wipes the whole folder) or by `--prelogin-clear`.

use super::netproto::{start_ok, NetStart};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const HANDOFF_FILE: &str = "prelogin-handoff.json";
pub const STORE_FILE: &str = "prelogin.json";
/// Owned by the Administrators group (not by whichever admin account created it), SYSTEM + Administrators only, nothing inherited (the folder
/// lets Users read).
pub const STORE_SDDL: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";
pub const MAX_HANDOFF: usize = 2048;
pub const MAX_STORE: usize = 8192;
const MAX_SECRET: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreFile {
    pub v: u32,
    pub relay: String,
    pub id: u32,
    pub name: String,
    pub max_sessions: usize,
    /// base64 of the machine-scope DPAPI ciphertext of `secret_json`
    pub blob: String,
}

impl StoreFile {
    pub fn new(s: &NetStart, blob_b64: String) -> StoreFile {
        StoreFile { v: 1, relay: s.relay.clone(), id: s.id, name: s.name.clone(), max_sessions: s.max_sessions, blob: blob_b64 }
    }
}

fn only_keys(v: &Value, keys: &[&str]) -> bool {
    v.as_object().map(|o| o.keys().all(|k| keys.contains(&k.as_str()))).unwrap_or(false)
}

/// The app's hand-over file: exactly the start message's fields, valid.
pub fn parse_handoff(bytes: &[u8]) -> Result<NetStart, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_HANDOFF {
        return Err("bad_handoff");
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "bad_handoff")?;
    if !only_keys(&v, &["relay", "id", "key", "password", "name", "max_sessions"]) {
        return Err("bad_handoff");
    }
    let s: NetStart = serde_json::from_value(v).map_err(|_| "bad_handoff")?;
    if start_ok(&s) {
        Ok(s)
    } else {
        Err("bad_handoff")
    }
}

/// What gets encrypted: only the two secrets.
pub fn secret_json(s: &NetStart) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"key": s.key, "password": s.password})).unwrap_or_default()
}

pub fn encode_store(f: &StoreFile) -> Vec<u8> {
    serde_json::to_vec(f).unwrap_or_default()
}

pub fn parse_store(bytes: &[u8]) -> Result<StoreFile, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_STORE {
        return Err("bad_store");
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "bad_store")?;
    if !only_keys(&v, &["v", "relay", "id", "name", "max_sessions", "blob"]) {
        return Err("bad_store");
    }
    let f: StoreFile = serde_json::from_value(v).map_err(|_| "bad_store")?;
    let ok = f.v == 1
        && super::netproto::relay_url_ok(&f.relay)
        && (100_000_000..=999_999_999).contains(&f.id)
        && f.name.chars().count() <= 64
        && (1..=8).contains(&f.max_sessions)
        && !f.blob.is_empty()
        && f.blob.len() <= MAX_STORE;
    if ok {
        Ok(f)
    } else {
        Err("bad_store")
    }
}

pub fn blob_to_b64(blob: &[u8]) -> String {
    STANDARD.encode(blob)
}

pub fn blob_from_b64(s: &str) -> Option<Vec<u8>> {
    STANDARD.decode(s.trim()).ok()
}

/// The credentials the net process starts with, from the file and the decrypted secret (strict: exactly key + password, all rules met).
pub fn assemble(f: &StoreFile, secret: &[u8]) -> Option<NetStart> {
    if secret.is_empty() || secret.len() > MAX_SECRET {
        return None;
    }
    let v: Value = serde_json::from_slice(secret).ok()?;
    if !only_keys(&v, &["key", "password"]) {
        return None;
    }
    let s = NetStart {
        relay: f.relay.clone(),
        id: f.id,
        key: v.get("key")?.as_str()?.to_string(),
        password: v.get("password")?.as_str()?.to_string(),
        name: f.name.clone(),
        max_sessions: f.max_sessions,
    };
    start_ok(&s).then_some(s)
}

fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// The hand-over file is exactly `<the user's LocalAppData>\ZakiLink\prelogin-handoff.json`: the elevated helper never reads (or deletes)
/// any other path a caller names.
pub fn handoff_path_ok(path: &str, local_app_data: &str) -> bool {
    if path.is_empty() || local_app_data.trim().is_empty() || path.chars().any(|c| c.is_control()) {
        return false;
    }
    norm(path) == norm(&format!("{}\\ZakiLink\\{}", local_app_data.trim_end_matches(['\\', '/']), HANDOFF_FILE))
}
