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
use windows::core::PCWSTR;
use windows::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows::Win32::Security::{GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION};

/// SYSTEM + Administrators full control (inherited by files), Users read/execute only.
pub const DATA_DIR_SDDL: &str = "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)";

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub unattended: bool,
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

/// The unattended flag, trusted only when the directory and file are admin-writable only.
/// Anything wrong (missing, unreadable, bad JSON, writable by non-admins) means ATTENDED.
pub fn read_config_trusted() -> Config {
    let (Ok(d), Ok(f)) = (dir(), config_path()) else { return Config::default() };
    if trust::check_path(&d).is_err() || trust::check_path(&f).is_err() {
        return Config::default();
    }
    std::fs::read(&f).ok().and_then(|b| if b.len() <= 4096 { serde_json::from_slice(&b).ok() } else { None }).unwrap_or_default()
}

/// Installer only (elevated): create the data directory with its locked-down DACL and write the config.
pub fn write_config(cfg: &Config) -> io::Result<()> {
    let d = dir()?;
    // a directory somebody else pre-created is never reused
    if d.exists() {
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::create_dir_all(&d)?;
    apply_dir_dacl(&d)?;
    let f = config_path()?;
    std::fs::write(&f, serde_json::to_vec(cfg).map_err(io::Error::other)?)?;
    trust::check_path(&d).map_err(io::Error::other)?;
    Ok(())
}

/// Installer only: remove the machine-wide state.
pub fn remove_all() {
    if let Ok(d) = dir() {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn apply_dir_dacl(d: &std::path::Path) -> io::Result<()> {
    let sd = SecurityDescriptor::from_sddl(DATA_DIR_SDDL)?;
    unsafe {
        let mut present = false.into();
        let mut defaulted = false.into();
        let mut acl: *mut ACL = std::ptr::null_mut();
        GetSecurityDescriptorDacl(sd.raw(), &mut present, &mut acl, &mut defaulted).map_err(|e| io::Error::other(e.to_string()))?;
        let w = wide(&d.to_string_lossy());
        let r = SetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl),
            None,
        );
        if r.0 != 0 {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
    }
    Ok(())
}

/// Service: publish the current state for the UI (best effort).
pub fn write_status(s: &Status) {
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
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap(), Config { unattended: false });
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
