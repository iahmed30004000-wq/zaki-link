//! Ctrl+Alt+Del (the "secure attention sequence").
//!
//! * `RealSas::send` runs ONLY inside the SYSTEM service (SendSAS(FALSE) must be called from a service).
//! * `request_via_service` / `query_via_service` run in the session agent and ask the service, which
//!   answers with a real result (`SasReply`): nothing is reported as sent unless the policy allows
//!   it and the call was actually made.
//! * the policy (SoftwareSASGeneration, value 1 = services, 3 = services + ease-of-access) is only
//!   ever READ here; it is never driven by anything that arrives over a pipe.

use crate::shared::client::byte_request;
use crate::shared::ctl::{policy_allows_service, SasBackend, SasReply};
use crate::winutil::wide;
use std::io;
use std::path::Path;
use std::time::Duration;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};

pub const POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
pub const POLICY_VALUE: &str = "SoftwareSASGeneration";
/// How long the agent waits for the service's answer.
const SERVICE_TIMEOUT: Duration = Duration::from_millis(2500);

/// True when Windows lets a service generate the sequence (policy value 1 or 3).
pub fn sas_ready() -> bool {
    policy_allows_service(read_policy())
}

pub fn read_policy() -> Option<u32> {
    unsafe {
        let key = wide(POLICY_KEY);
        let val = wide(POLICY_VALUE);
        let mut data = 0u32;
        let mut len = 4u32;
        let r = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut len),
        );
        if r.0 == 0 { Some(data) } else { None }
    }
}

/// Agent -> service: 'S' (send). The answer says what really happened.
pub fn request_via_service(service_pipe: &str, server: Option<&Path>) -> Result<SasReply, io::Error> {
    ask(service_pipe, b'S', server)
}

/// Agent -> service: 'Q' (would a request work right now?). Err = the service cannot be reached.
pub fn query_via_service(service_pipe: &str, server: Option<&Path>) -> Result<SasReply, io::Error> {
    ask(service_pipe, b'Q', server)
}

fn ask(pipe: &str, byte: u8, server: Option<&Path>) -> Result<SasReply, io::Error> {
    let b = byte_request(pipe, byte, SERVICE_TIMEOUT, server)?;
    SasReply::from_byte(b).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad SAS answer"))
}

/// The real thing (service only).
pub struct RealSas;

impl SasBackend for RealSas {
    fn policy(&self) -> Option<u32> {
        read_policy()
    }

    fn send(&self) -> Result<(), ()> {
        with_send_sas(|f| unsafe { f(0) }) // AsUser = FALSE: called from a service
    }

    fn available(&self) -> bool {
        with_send_sas(|_| ()).is_ok()
    }
}

/// Load sas.dll from System32 (no hard dependency, no search-path hijack), resolve SendSAS, run `f`.
fn with_send_sas(f: impl FnOnce(unsafe extern "system" fn(i32))) -> Result<(), ()> {
    unsafe {
        let name = wide("sas.dll");
        let lib = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| ())?;
        let r = match GetProcAddress(lib, PCSTR(b"SendSAS\0".as_ptr())) {
            Some(p) => {
                let func: unsafe extern "system" fn(i32) = std::mem::transmute(p);
                f(func);
                Ok(())
            }
            None => Err(()),
        };
        let _ = FreeLibrary(lib);
        r
    }
}
