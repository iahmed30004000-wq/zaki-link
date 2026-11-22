//! Starting the helper elevated ("Run as administrator"). This is the ONLY way the app ever gets the
//! helper to change system state: the helper is launched through ShellExecute's `runas` verb, so
//! Windows shows the UAC consent prompt to the person at the PC (on the secure desktop, which
//! programs running as the user cannot click). The app itself never writes the registry, a service or
//! a Program Files path.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elevated {
    /// the elevated process ran and exited with this code
    Exited(u32),
    /// the user declined the UAC prompt
    Declined,
    /// could not start it / did not finish in time
    Failed(String),
}

/// Run `exe args` elevated and wait (up to `wait_ms`) for it. `args` is passed verbatim.
#[cfg(windows)]
pub fn run_elevated(exe: &Path, args: &str, wait_ms: u32) -> Elevated {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params = wide(args);
    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut info) {
            // ERROR_CANCELLED (1223): "The operation was canceled by the user" = UAC declined
            return if (e.code().0 as u32 & 0xFFFF) == 1223 { Elevated::Declined } else { Elevated::Failed(e.to_string()) };
        }
        let h = info.hProcess;
        if h.is_invalid() || h.0.is_null() {
            return Elevated::Failed("no process handle".into());
        }
        let r = if WaitForSingleObject(h, wait_ms) == WAIT_OBJECT_0 {
            let mut code = 1u32;
            let _ = GetExitCodeProcess(h, &mut code);
            Elevated::Exited(code)
        } else {
            Elevated::Failed("timed out waiting for the elevated helper".into())
        };
        let _ = CloseHandle(h);
        r
    }
}

#[cfg(not(windows))]
pub fn run_elevated(_exe: &Path, _args: &str, _wait_ms: u32) -> Elevated {
    Elevated::Failed("Windows only".into())
}

/// Quote one command-line argument (a path) for ShellExecute's parameter string. Paths cannot
/// contain a double quote on Windows; anything that could break out is refused.
pub fn quote_arg(p: &str) -> Option<String> {
    if p.is_empty() || p.contains('"') || p.chars().any(|c| c.is_control()) || p.ends_with('\\') {
        return None;
    }
    Some(format!("\"{p}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_refuses_anything_that_could_break_out() {
        assert_eq!(quote_arg(r"C:\Program Files\X\a.exe").as_deref(), Some("\"C:\\Program Files\\X\\a.exe\""));
        for bad in ["", "a\"b", "a\nb", "C:\\dir\\"] {
            assert!(quote_arg(bad).is_none(), "{bad:?}");
        }
    }
}
