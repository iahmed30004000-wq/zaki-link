//! Ctrl+Alt+Del (the "secure attention sequence").
//!
//! * `send_sas` runs ONLY inside the SYSTEM service (SendSAS(FALSE) must be called from a service).
//! * `request_via_service` runs in the session agent and asks the service to do it.
//! * `sas_ready` reads the (fixed) SoftwareSASGeneration policy once at agent start; it is never
//!   driven by anything that arrives over the pipe.

use crate::winutil::wide;
use std::fs::OpenOptions;
use std::io::{self, Write};
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};

pub const POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
pub const POLICY_VALUE: &str = "SoftwareSASGeneration";

/// True when Windows lets a service generate the sequence (policy value 1 = services, 3 = both).
pub fn sas_ready() -> bool {
    matches!(read_policy(), Some(1) | Some(3))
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

/// Agent -> service: one byte, 'S'. The service verifies who is asking.
pub fn request_via_service(service_pipe: &str) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).open(format!(r"\\.\pipe\{service_pipe}"))?;
    f.write_all(b"S")
}

/// Service only. Loaded dynamically from System32 so the binary has no hard dependency on sas.dll.
pub fn send_sas() -> io::Result<()> {
    unsafe {
        let name = wide("sas.dll");
        let lib = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| io::Error::other(e.to_string()))?;
        let r = match GetProcAddress(lib, PCSTR(b"SendSAS\0".as_ptr())) {
            Some(p) => {
                let f: unsafe extern "system" fn(i32) = std::mem::transmute(p);
                f(0); // AsUser = FALSE: called from a service
                Ok(())
            }
            None => Err(io::Error::other("SendSAS not found")),
        };
        let _ = FreeLibrary(lib);
        r
    }
}
