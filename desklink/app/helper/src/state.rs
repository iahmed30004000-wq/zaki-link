//! Machine-wide state in `%ProgramData%\ZakiLink` (resolved through the known-folder API):
//!
//!   config.json   { "unattended": bool }  written ONLY by the elevated installer; the service
//!                 reads it and ignores it (= attended, the safe default) unless the directory and
//!                 file pass the admin-only ACL check.
//!   status.json   what the service is doing (armed / until / session / sas_ready), written by the
//!                 service, read by the app (`zakilink-helper --status`) for the UI. Informational
//!                 only: nothing is ever armed because a file says so.
//!
//! The directory's DACL is SYSTEM + Administrators full, Users read-only. It is NOT in the user's
//! profile: anything the user (or malware running as the user) can write must never decide whether
//! SYSTEM drives the secure desktop.

use crate::shared::paths;
use crate::trust;
use crate::winutil::{wide, SecurityDescriptor};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;
use std::os::windows::fs::MetadataExt;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::CreateDirectoryW;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// A real directory (not a junction / symlink / mount point).
fn is_plain_dir(p: &std::path::Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).unwrap_or(false)
}

fn is_plain_file(p: &std::path::Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).unwrap_or(false)
}

/// The data directory is only used when it is a plain directory that passes the admin-only ACL check.
fn dir_trusted(d: &std::path::Path) -> bool {
    is_plain_dir(d) && trust::check_path(d).is_ok()
}

/// SYSTEM + Administrators full control (inherited by files), Users read/execute only.
pub const DATA_DIR_SDDL: &str = "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)";

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub unattended: bool,
    /// the separate «allow before login» switch (8-3): OFF unless the installer wrote it, whatever `unattended` says
    #[serde(default)]
    pub prelogin: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub ver: String,
    pub pid: u32,
    pub armed: bool,
    /// wall clock (unix seconds) at which the arming ends
    pub until_unix: u64,
    pub session: u32,
    pub unattended: bool,
    pub sas_ready: bool,
    pub updated_unix: u64,
    /// the pre-login net process: off | connecting | online | refused | offline (informational)
    #[serde(default)]
    pub net: String,
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn dir() -> io::Result<PathBuf> {
    paths::data_dir().ok_or_else(|| io::Error::other("cannot resolve ProgramData"))
}

pub fn config_path() -> io::Result<PathBuf> {
    Ok(dir()?.join("config.json"))
}

pub fn status_path() -> io::Result<PathBuf> {
    Ok(dir()?.join("status.json"))
}

pub fn pkg_path() -> io::Result<PathBuf> {
    Ok(dir()?.join("pkg.json"))
}

/// The signing time of the installed helper (0 = unknown). Trusted only under the same conditions as the config: a forged
/// small number can only make an upgrade MORE likely to be accepted, and the upgrade is signature-checked anyway.
pub fn read_pkg_ts() -> u64 {
    let (Ok(d), Ok(f)) = (dir(), pkg_path()) else { return 0 };
    if !dir_trusted(&d) || !is_plain_file(&f) || trust::check_path(&f).is_err() {
        return 0;
    }
    std::fs::read(&f).map(|b| crate::shared::upgrade::parse_stored_ts(&b)).unwrap_or(0)
}

/// Installer / service only (the folder is admin-only): remember what was installed, so an older signed file is never put back.
pub fn write_pkg_ts(ts: u64) -> io::Result<()> {
    let d = dir()?;
    if !dir_trusted(&d) {
        return Err(io::Error::other("the data directory is not trusted"));
    }
    std::fs::write(pkg_path()?, crate::shared::upgrade::stored_ts_json(ts))
}

/// The unattended flag, trusted only when the directory and file are admin-writable only.
/// Anything wrong (missing, unreadable, bad JSON, writable by non-admins) means ATTENDED.
pub fn read_config_trusted() -> Config {
    let (Ok(d), Ok(f)) = (dir(), config_path()) else { return Config::default() };
    if !dir_trusted(&d) || !is_plain_file(&f) || trust::check_path(&f).is_err() {
        return Config::default();
    }
    std::fs::read(&f).ok().and_then(|b| if b.len() <= 4096 { serde_json::from_slice(&b).ok() } else { None }).unwrap_or_default()
}

/* ---- the pre-login host's credentials (8-3c): see shared/prelogin_store.rs ---- */

use crate::shared::netproto::NetStart;
use crate::shared::prelogin_store as ps;

pub fn prelogin_path() -> io::Result<PathBuf> {
    Ok(dir()?.join(ps::STORE_FILE))
}

/// Write the store into `dir`: the secret encrypted with machine-scope DPAPI, the file created with a protected DACL of SYSTEM +
/// Administrators ONLY (written beside it first, then moved into place, so there is no moment where it exists with a wider ACL).
pub fn write_prelogin_in(dir: &std::path::Path, start: &NetStart) -> io::Result<()> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE};
    if !crate::shared::netproto::start_ok(start) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad credentials"));
    }
    let cipher = crate::dpapi::protect_machine(&ps::secret_json(start))?;
    let bytes = ps::encode_store(&ps::StoreFile::new(start, ps::blob_to_b64(&cipher)));
    let tmp = dir.join(format!("{}.new", ps::STORE_FILE));
    let _ = std::fs::remove_file(&tmp);
    let sd = SecurityDescriptor::from_sddl(ps::STORE_SDDL)?;
    let attrs = sd.attributes();
    let w = wide(&tmp.to_string_lossy());
    let h = unsafe { CreateFileW(PCWSTR(w.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_NONE, Some(&attrs), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) }
        .map_err(|e| io::Error::other(e.to_string()))?;
    {
        use std::io::Write;
        let mut f = unsafe { std::fs::File::from_raw_handle(h.0) };
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, dir.join(ps::STORE_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The credentials, or None for anything wrong: no file, not a plain file, an ACL that lets anybody but SYSTEM / Administrators read or
/// change it, a changed or foreign blob, rules not met.
pub fn read_net_start_in(dir: &std::path::Path) -> Option<NetStart> {
    let f = dir.join(ps::STORE_FILE);
    if !is_plain_file(&f) {
        return None;
    }
    crate::shared::aclcheck::check_confidential(&trust::read_acl_view(&f).ok()?).ok()?;
    let file = ps::parse_store(&std::fs::read(&f).ok().filter(|b| b.len() <= ps::MAX_STORE)?).ok()?;
    let plain = crate::dpapi::unprotect_machine(&ps::blob_from_b64(&file.blob)?).ok()?;
    ps::assemble(&file, &plain)
}

pub fn clear_prelogin_in(dir: &std::path::Path) {
    let _ = std::fs::remove_file(dir.join(ps::STORE_FILE));
    let _ = std::fs::remove_file(dir.join(format!("{}.new", ps::STORE_FILE)));
}

/// What the net process is started with. Only from the machine-wide data folder, and only if THAT folder passes the admin-only check too.
pub fn read_net_start() -> Option<NetStart> {
    let d = dir().ok()?;
    if !dir_trusted(&d) {
        return None;
    }
    read_net_start_in(&d)
}

pub fn write_prelogin(start: &NetStart) -> io::Result<()> {
    let d = dir()?;
    if !dir_trusted(&d) {
        return Err(io::Error::other("the data directory is not trusted"));
    }
    write_prelogin_in(&d, start)
}

pub fn clear_prelogin() {
    if let Ok(d) = dir() {
        if dir_trusted(&d) {
            clear_prelogin_in(&d);
        }
    }
}

/// Turn the separate «allow before login» switch on / off in the machine-wide config (the folder is admin-only; the service reads it when it starts).
pub fn set_prelogin_flag(on: bool) -> io::Result<()> {
    let d = dir()?;
    if !dir_trusted(&d) {
        return Err(io::Error::other("the data directory is not trusted"));
    }
    let mut cfg = read_config_trusted();
    cfg.prelogin = on;
    std::fs::write(config_path()?, serde_json::to_vec(&cfg).map_err(io::Error::other)?)
}

/// Installer only (elevated): create the data directory with its locked-down DACL and write the config.
pub fn write_config(cfg: &Config) -> io::Result<()> {
    let d = dir()?;
    // anything already there (a directory somebody else pre-created, a junction ...) is removed WITHOUT
    // following links, then the directory is created fresh
    if let Ok(md) = std::fs::symlink_metadata(&d) {
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            std::fs::remove_dir(&d).or_else(|_| std::fs::remove_file(&d))?;
        } else if md.is_dir() {
            std::fs::remove_dir_all(&d)?;
        } else {
            std::fs::remove_file(&d)?;
        }
    }
    create_locked_dir(&d)?;
    if !is_plain_dir(&d) {
        return Err(io::Error::other("the data directory is a reparse point"));
    }
    let f = config_path()?;
    std::fs::write(&f, serde_json::to_vec(cfg).map_err(io::Error::other)?)?;
    trust::check_path(&d).map_err(io::Error::other)?;
    Ok(())
}

/// Installer only: remove the machine-wide state (a link is removed, never followed).
pub fn remove_all() {
    if let Ok(d) = dir() {
        match std::fs::symlink_metadata(&d) {
            Ok(md) if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                let _ = std::fs::remove_dir(&d);
            }
            Ok(_) => {
                let _ = std::fs::remove_dir_all(d);
            }
            Err(_) => {}
        }
    }
}

/// CreateDirectoryW with the DACL in the SAME call (fails if the name exists): there is no window in
/// which the directory exists with an inherited, wider ACL, and no existing directory is ever adopted.
fn create_locked_dir(d: &std::path::Path) -> io::Result<()> {
    let sd = SecurityDescriptor::from_sddl(DATA_DIR_SDDL)?;
    let attrs = sd.attributes();
    let w = wide(&d.to_string_lossy());
    unsafe { CreateDirectoryW(PCWSTR(w.as_ptr()), Some(&attrs)).map_err(|e| io::Error::other(e.to_string())) }
}

/// Service: publish the current state for the UI (best effort).
pub fn write_status(s: &Status) {
    // never write into a directory that does not pass the same checks the config does
    let Ok(d) = dir() else { return };
    if !dir_trusted(&d) {
        return;
    }
    if let Ok(p) = status_path() {
        if let Ok(b) = serde_json::to_vec(s) {
            let _ = std::fs::write(p, b);
        }
    }
}

/// App side (`--status`): what the service last published. Stale or expired = not armed.
pub fn read_status() -> Option<Status> {
    let b = std::fs::read(status_path().ok()?).ok()?;
    if b.len() > 4096 {
        return None;
    }
    let mut s: Status = serde_json::from_slice(&b).ok()?;
    if s.armed && s.until_unix <= now_unix() {
        s.armed = false;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_strict() {
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap(), Config { unattended: false, prelogin: false });
        assert_eq!(serde_json::from_str::<Config>(r#"{"unattended":true}"#).unwrap().unattended, true);
        assert!(serde_json::from_str::<Config>(r#"{"unattended":true,"x":1}"#).is_err());
    }

    #[test]
    fn data_dir_sddl_is_admin_write_only() {
        assert!(DATA_DIR_SDDL.starts_with("D:PAI"));
        // Users may only read/execute (FRFX); nobody but SY/BA gets more
        for ace in DATA_DIR_SDDL.split('(').skip(1) {
            let sid = ace.trim_end_matches(')').rsplit(';').next().unwrap();
            let rights = ace.split(';').nth(2).unwrap();
            match sid {
                "SY" | "BA" => assert_eq!(rights, "FA"),
                "BU" => assert_eq!(rights, "FRFX"),
                other => panic!("unexpected principal {other}"),
            }
        }
    }
}
