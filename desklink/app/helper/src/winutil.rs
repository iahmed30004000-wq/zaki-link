//! Small RAII wrappers and helpers shared by the Windows modules.

use std::io;
use std::sync::OnceLock;
use std::time::Instant;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{
    GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pwstr_to_string(p: PWSTR) -> String {
    unsafe { p.to_string().unwrap_or_default() }
}

/// Monotonic milliseconds since the first call (any origin works for `Gate`).
pub fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// An owned kernel handle, closed on drop.
pub struct Handle(pub HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Handle {
    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid() && !self.0 .0.is_null()
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Auto-reset event.
pub fn new_event(manual_reset: bool) -> io::Result<Handle> {
    unsafe {
        CreateEventW(None, manual_reset, false, PCWSTR::null())
            .map(Handle)
            .map_err(|e| io::Error::other(e.to_string()))
    }
}

/// Security descriptor built from an SDDL string. Freed on drop.
pub struct SecurityDescriptor {
    sd: PSECURITY_DESCRIPTOR,
}
unsafe impl Send for SecurityDescriptor {}
unsafe impl Sync for SecurityDescriptor {}

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<SecurityDescriptor> {
        let w = wide(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), SDDL_REVISION_1, &mut sd, None)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        }
        Ok(SecurityDescriptor { sd })
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0,
            bInheritHandle: false.into(),
        }
    }

    /// Re-serialise the DACL (used by tests to verify what was really applied).
    pub fn dacl_string(&self) -> String {
        unsafe {
            let mut out = PWSTR::null();
            if ConvertSecurityDescriptorToStringSecurityDescriptorW(self.sd, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut out, None).is_err() {
                return String::new();
            }
            let s = pwstr_to_string(out);
            let _ = LocalFree(Some(HLOCAL(out.0 as *mut _)));
            s
        }
    }

    pub fn has_dacl(&self) -> bool {
        unsafe {
            let mut present = false.into();
            let mut defaulted = false.into();
            let mut acl = std::ptr::null_mut();
            GetSecurityDescriptorDacl(self.sd, &mut present, &mut acl, &mut defaulted).is_ok() && present.as_bool() && !acl.is_null()
        }
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.sd.0)));
        }
    }
}

/// String SID (`S-1-5-21-...`) of the user this process runs as.
pub fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).map_err(|e| io::Error::other(e.to_string()))?;
        let tok = Handle(tok);
        token_user_sid(tok.0)
    }
}

/// String SID of the user a token belongs to.
pub fn token_user_sid(tok: HANDLE) -> io::Result<String> {
    unsafe {
        let mut need = 0u32;
        let _ = GetTokenInformation(tok, TokenUser, None, 0, &mut need);
        if need == 0 {
            return Err(io::Error::other("GetTokenInformation size"));
        }
        let mut buf = vec![0u8; need as usize];
        GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut _), need, &mut need)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(tu.User.Sid, &mut s).map_err(|e| io::Error::other(e.to_string()))?;
        let out = pwstr_to_string(s);
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        Ok(out)
    }
}
