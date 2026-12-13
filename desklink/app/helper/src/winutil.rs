//! Small RAII wrappers and helpers shared by the Windows modules.

use std::io;
use std::sync::OnceLock;
use std::time::Instant;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, SDDL_REVISION_1};
use windows::Win32::Security::{
    CheckTokenMembership, GetSecurityDescriptorDacl, GetTokenInformation, RevertToSelf, TokenElevation, TokenSessionId, TokenUser,
    DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, OpenProcessToken, OpenThreadToken};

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

    pub fn raw(&self) -> PSECURITY_DESCRIPTOR {
        self.sd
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

/// Session id of a process, if it can be determined.
pub fn process_session(pid: u32) -> Option<u32> {
    let mut sid = 0u32;
    unsafe { ProcessIdToSessionId(pid, &mut sid).ok().map(|_| sid) }
}

pub fn own_session() -> Option<u32> {
    process_session(unsafe { GetCurrentProcessId() })
}

/// The active console session, or None (no console session / the services session 0).
pub fn console_session() -> Option<u32> {
    let id = unsafe { WTSGetActiveConsoleSessionId() };
    if id == 0xFFFF_FFFF || id == 0 { None } else { Some(id) }
}

/// Who is on the other end of a named pipe, according to the kernel: briefly impersonates the
/// client, reads its token, reverts. `elevated_admin` = the token is elevated (UAC consent given)
/// AND the Administrators group is enabled in it (a non-elevated admin token has it deny-only,
/// which `CheckTokenMembership` reports as "not a member").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeClient {
    pub elevated_admin: bool,
    pub session: u32,
}

pub fn pipe_client_identity(pipe: HANDLE) -> io::Result<PipeClient> {
    unsafe {
        ImpersonateNamedPipeClient(pipe).map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        let r = (|| -> io::Result<PipeClient> {
            let mut tok = HANDLE::default();
            OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut tok).map_err(|e| io::Error::other(e.to_string()))?;
            let tok = Handle(tok);
            let mut el = TOKEN_ELEVATION::default();
            let mut ret = 0u32;
            GetTokenInformation(tok.0, TokenElevation, Some(&mut el as *mut _ as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut ret)
                .map_err(|e| io::Error::other(e.to_string()))?;
            let mut session = 0u32;
            GetTokenInformation(tok.0, TokenSessionId, Some(&mut session as *mut _ as *mut _), 4, &mut ret).map_err(|e| io::Error::other(e.to_string()))?;
            let w = wide("S-1-5-32-544");
            let mut admins = PSID::default();
            ConvertStringSidToSidW(PCWSTR(w.as_ptr()), &mut admins).map_err(|e| io::Error::other(e.to_string()))?;
            let mut member = false.into();
            let ok = CheckTokenMembership(Some(tok.0), admins, &mut member);
            let _ = LocalFree(Some(HLOCAL(admins.0)));
            ok.map_err(|e| io::Error::other(e.to_string()))?;
            Ok(PipeClient { elevated_admin: el.TokenIsElevated != 0 && member.as_bool(), session })
        })();
        let _ = RevertToSelf(); // never stay impersonating, whatever happened above
        r
    }
}

/// Read a file with the RIGHTS OF THE PIPE CLIENT (impersonated), so the service can never be used to read something the caller
/// could not read itself. At most `max` bytes; larger or not a plain file is an error. Always reverts.
pub fn read_file_as_pipe_client(pipe: HANDLE, path: &std::path::Path, max: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    unsafe {
        ImpersonateNamedPipeClient(pipe).map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        let r = (|| -> io::Result<Vec<u8>> {
            let f = std::fs::File::open(path)?;
            let md = f.metadata()?;
            if !md.is_file() || md.len() as usize > max {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file or too large"));
            }
            let mut v = Vec::with_capacity(md.len() as usize);
            f.take(max as u64 + 1).read_to_end(&mut v)?;
            if v.len() > max {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "too large"));
            }
            Ok(v)
        })();
        let _ = RevertToSelf();
        r
    }
}

/// A named, manual-reset event with the given DACL (the service's "stop your agent" signal: SYSTEM only).
pub fn new_named_event(name: &str, sddl: &str) -> io::Result<Handle> {
    let sd = SecurityDescriptor::from_sddl(sddl)?;
    let attrs = sd.attributes();
    let w = wide(name);
    unsafe {
        let h = CreateEventW(Some(&attrs), true, false, PCWSTR(w.as_ptr())).map(Handle).map_err(|e| io::Error::other(e.to_string()))?;
        // the name already existed (somebody pre-created it, or a stale one): never reuse it
        if windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "named event already exists"));
        }
        Ok(h)
    }
}

/// 64 unpredictable bits (RandomState is seeded by the OS).
pub fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(now_ms());
    h.finish()
}

/// Open an existing named event for waiting.
pub fn open_event_for_wait(name: &str) -> io::Result<Handle> {
    use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
    let w = wide(name);
    unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(w.as_ptr())).map(Handle).map_err(|e| io::Error::other(e.to_string())) }
}

/// A stop request that can be both polled and waited on (no 250 ms wake-ups): the flag for cheap
/// checks, a manual-reset event for `WaitForMultipleObjects`.
pub struct StopSignal {
    flag: std::sync::atomic::AtomicBool,
    ev: Handle,
}

impl StopSignal {
    pub fn new() -> StopSignal {
        StopSignal { flag: std::sync::atomic::AtomicBool::new(false), ev: new_event(true).expect("create stop event") }
    }

    pub fn set(&self) {
        self.flag.store(true, std::sync::atomic::Ordering::SeqCst);
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.ev.0);
        }
    }

    pub fn is_set(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn event(&self) -> HANDLE {
        self.ev.0
    }
}

impl Default for StopSignal {
    fn default() -> Self {
        StopSignal::new()
    }
}
