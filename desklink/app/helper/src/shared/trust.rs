//! (Shared with the app, which checks the helper's location in-process before it ever elevates it.)
//! Windows glue for the trusted-location rule: the helper exe must live in a directory that only
//! administrators can write, found through the real known-folder API (never `%ProgramFiles%`), and
//! verified against the REAL DACL (`aclcheck` holds the pure decision logic).

use super::aclcheck::{check_admin_only, Ace, AclView};
use super::paths;
use std::io;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID,
};

const ACE_ALLOWED: u8 = 0;
const ACE_DENIED: u8 = 1;
const ACE_ALLOWED_CALLBACK: u8 = 9;
const ACE_DENIED_CALLBACK: u8 = 10;
const ACE_DENIED_OBJECT: u8 = 6;
const ACE_DENIED_CALLBACK_OBJECT: u8 = 12;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn sid_string(sid: PSID) -> Option<String> {
    let mut s = PWSTR::null();
    ConvertSidToStringSidW(sid, &mut s).ok()?;
    let out = s.to_string().unwrap_or_default();
    let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
    Some(out)
}

/// Owner + DACL of a file or directory, as the pure checker sees it.
pub fn read_acl_view(path: &Path) -> io::Result<AclView> {
    unsafe {
        let w = wide(&path.to_string_lossy());
        let mut owner = PSID::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        );
        if r.0 != 0 {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
        let mut view = AclView { owner: sid_string(owner).unwrap_or_default(), has_dacl: !dacl.is_null(), aces: Vec::new(), unknown_ace: false };
        if !dacl.is_null() {
            let mut info = ACL_SIZE_INFORMATION::default();
            if GetAclInformation(dacl, &mut info as *mut _ as *mut _, std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation).is_err() {
                view.unknown_ace = true;
            } else {
                for i in 0..info.AceCount {
                    let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
                    if GetAce(dacl, i, &mut ace).is_err() || ace.is_null() {
                        view.unknown_ace = true;
                        continue;
                    }
                    let kind = *(ace as *const u8);
                    match kind {
                        ACE_ALLOWED | ACE_ALLOWED_CALLBACK | ACE_DENIED | ACE_DENIED_CALLBACK => {
                            // ACE_HEADER (4 bytes), Mask (u32), then the SID
                            let mask = *((ace as *const u8).add(4) as *const u32);
                            let sid = PSID((ace as *mut u8).add(8) as *mut _);
                            match sid_string(sid) {
                                Some(s) => view.aces.push(Ace { sid: s, allow: kind == ACE_ALLOWED || kind == ACE_ALLOWED_CALLBACK, mask }),
                                None => view.unknown_ace = true,
                            }
                        }
                        ACE_DENIED_OBJECT | ACE_DENIED_CALLBACK_OBJECT => {} // a deny never grants
                        _ => view.unknown_ace = true, // object allow ACEs etc.: cannot be judged, so fail closed
                    }
                }
            }
        }
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        Ok(view)
    }
}

/// Check one path (file or directory) against the admin-only rule.
pub fn check_path(path: &Path) -> Result<(), String> {
    let v = read_acl_view(path).map_err(|e| format!("cannot read the ACL of {} ({e})", path.display()))?;
    check_admin_only(&v).map_err(|e| format!("{}: {e}", path.display()))
}

/// `exe` is acceptable as a SYSTEM service image only if
///  * its directory is exactly `<known Program Files>\Zaki Link Helper`, and
///  * the exe, that directory and Program Files itself are all admin-only (owner + every ACE).
pub fn verify_trusted_location(exe: &Path) -> Result<PathBuf, String> {
    verify_trusted_file(exe, paths::HELPER_EXE)
}

/// The same rule for another file of the service's own, by its exact name (the pre-login net process `zakilink-net.exe`, which lives beside
/// the helper): the name was fixed to the helper's, so the net process could never be installed, listed as installed or started.
pub fn verify_trusted_file(exe: &Path, expected_name: &str) -> Result<PathBuf, String> {
    let want_dir = paths::install_dir().ok_or("cannot resolve the Program Files folder")?;
    let exe = exe.canonicalize().map_err(|e| format!("cannot resolve the helper path ({e})"))?;
    let dir = exe.parent().ok_or("helper has no directory")?.to_path_buf();
    let want = want_dir.canonicalize().map_err(|_| format!("{} does not exist", want_dir.display()))?;
    if !paths::same_path(&dir.to_string_lossy(), &want.to_string_lossy()) {
        return Err(format!("the helper must run from {} (it runs from {})", want_dir.display(), dir.display()));
    }
    let fname = exe.file_name().map(|n| n.to_string_lossy().into_owned());
    if !super::aclcheck::trusted_name_ok(fname.as_deref(), expected_name) {
        return Err("unexpected file name".into());
    }
    check_path(&exe)?;
    check_path(&dir)?;
    if let Some(pf) = paths::program_files() {
        check_path(&pf)?;
    }
    Ok(strip_verbatim(exe))
}

/// `canonicalize` returns the verbatim form (a `\\?\` prefix); the command line and path comparisons want the plain one.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}
