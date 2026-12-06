//! "Start with Windows" for a PC nobody sits at (opt-in, OFF by default, switched in Settings).
//!
//! The whole feature is ONE value in the current user's Run key:
//!     HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ZakiLink = "<this exe>" --autostart
//! No administrator rights, no service, no scheduled task. Switching it off (or uninstalling the app, see
//! installer-hooks.nsh) deletes that one value. Windows starts it when this user signs in, so a PC that has to
//! come back after a restart also needs automatic sign-in (which this app neither does nor changes).
//!
//! `--autostart` only means "nobody asked for this window": it opens minimised and does not take the focus.
//! If the app was moved (a portable copy, a different install folder) the stored path no longer matches the
//! running file; at start-up such a value is rewritten to the running file, but only if the person had
//! switched the feature on (a missing value is never created by itself).

use serde::Serialize;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "ZakiLink";
pub const FLAG: &str = "--autostart";

/// The command line stored in the Run key for `exe`.
pub fn command_for(exe: &str) -> Result<String, String> {
    if exe.is_empty() || exe.contains('"') || exe.contains('\0') {
        return Err("bad path".into());
    }
    Ok(format!("\"{exe}\" {FLAG}"))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum State {
    /// no value: nothing starts with Windows
    Off,
    /// the value starts this very file
    On,
    /// a value exists but it starts some other file (the app was moved)
    Stale,
}

pub fn state_of(stored: Option<&str>, exe: &str) -> State {
    let Some(v) = stored else { return State::Off };
    let same = command_for(exe).map(|c| c.to_lowercase() == v.trim().to_lowercase()).unwrap_or(false);   // Windows paths ignore case
    if same {
        State::On
    } else {
        State::Stale
    }
}

/// Was this process started by the Run key (and not by a person)?
pub fn launched_by_autostart<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().skip(1).any(|a| a == FLAG)
}

#[derive(Serialize)]
pub struct Info {
    /// the feature is on (also when the stored path is out of date: it is repaired at start-up)
    pub enabled: bool,
    pub stale: bool,
}

pub fn info(stored: Option<&str>, exe: &str) -> Info {
    let s = state_of(stored, exe);
    Info { enabled: s != State::Off, stale: s == State::Stale }
}

fn current_exe() -> Result<String, String> {
    std::env::current_exe().map_err(|e| e.to_string()).map(|p| p.to_string_lossy().into_owned())
}

pub fn get() -> Info {
    match current_exe() {
        Ok(exe) => info(reg::read().as_deref(), &exe),
        Err(_) => Info { enabled: false, stale: false },
    }
}

pub fn set(on: bool) -> Result<(), String> {
    if on {
        reg::write(&command_for(&current_exe()?)?)
    } else {
        reg::remove()
    }
}

/// At start-up: a value that exists but points elsewhere is made to point at the running file. Never creates one.
pub fn heal() {
    if let Ok(exe) = current_exe() {
        if state_of(reg::read().as_deref(), &exe) == State::Stale {
            if let Ok(cmd) = command_for(&exe) {
                let _ = reg::write(&cmd);
            }
        }
    }
}

#[cfg(windows)]
mod reg {
    use super::{RUN_KEY, VALUE_NAME};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn read() -> Option<String> {
        unsafe {
            let (k, n) = (wide(RUN_KEY), wide(VALUE_NAME));
            let mut len = 0u32;
            let r = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, None, Some(&mut len));
            if r.0 != 0 || len == 0 || len > 64 * 1024 {
                return None;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
            let mut got = (buf.len() * 2) as u32;
            let r = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut got),
            );
            if r.0 != 0 {
                return None;
            }
            let units = ((got as usize) / 2).min(buf.len());
            Some(String::from_utf16_lossy(&buf[..units]).trim_end_matches('\0').to_string())
        }
    }

    pub fn write(cmd: &str) -> Result<(), String> {
        unsafe {
            let (k, n, v) = (wide(RUN_KEY), wide(VALUE_NAME), wide(cmd));
            let mut hk = HKEY::default();
            let r = RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut hk, None);
            if r.0 != 0 {
                return Err(format!("registry error {}", r.0));
            }
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let r = RegSetValueExW(hk, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hk);
            if r.0 != 0 {
                Err(format!("registry error {}", r.0))
            } else {
                Ok(())
            }
        }
    }

    pub fn remove() -> Result<(), String> {
        unsafe {
            let (k, n) = (wide(RUN_KEY), wide(VALUE_NAME));
            let mut hk = HKEY::default();
            let r = RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, KEY_SET_VALUE, &mut hk);
            if r.0 != 0 {
                return Ok(()); // no Run key at all: nothing starts with Windows
            }
            let r = RegDeleteValueW(hk, PCWSTR(n.as_ptr()));
            let _ = RegCloseKey(hk);
            // 2 = ERROR_FILE_NOT_FOUND: it was not there, which is what was asked for
            if r.0 != 0 && r.0 != 2 {
                Err(format!("registry error {}", r.0))
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(not(windows))]
mod reg {
    pub fn read() -> Option<String> {
        None
    }
    pub fn write(_cmd: &str) -> Result<(), String> {
        Err("Windows only".into())
    }
    pub fn remove() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Lina\AppData\Local\Zaki Link\zakilink.exe";

    #[test]
    fn the_command_quotes_the_path_and_carries_the_flag() {
        assert_eq!(command_for(EXE).unwrap(), format!("\"{EXE}\" --autostart"));
        assert!(command_for("").is_err());
        assert!(command_for("C:\\a\"b.exe").is_err(), "a quote would break out of the quoting");
        assert!(command_for("C:\\a\0b.exe").is_err());
    }

    #[test]
    fn the_state_follows_what_is_stored() {
        let cmd = command_for(EXE).unwrap();
        assert_eq!(state_of(None, EXE), State::Off);
        assert_eq!(state_of(Some(&cmd), EXE), State::On);
        assert_eq!(state_of(Some(&format!("  {cmd}  ")), EXE), State::On, "surrounding spaces do not matter");
        assert_eq!(state_of(Some(&cmd.to_uppercase()), EXE), State::On, "Windows paths ignore case");
        assert_eq!(state_of(Some(r#""D:\Portable\zakilink.exe" --autostart"#), EXE), State::Stale, "another file");
        assert_eq!(state_of(Some(&format!("\"{EXE}\"")), EXE), State::Stale, "same file without the flag: repaired");
        assert_eq!(state_of(Some(""), EXE), State::Stale, "an empty value is not 'off': somebody set something");
    }

    #[test]
    fn info_says_enabled_for_both_on_and_stale() {
        let cmd = command_for(EXE).unwrap();
        let (a, b, c) = (info(None, EXE), info(Some(&cmd), EXE), info(Some("x"), EXE));
        assert_eq!((a.enabled, a.stale), (false, false));
        assert_eq!((b.enabled, b.stale), (true, false));
        assert_eq!((c.enabled, c.stale), (true, true));
    }

    #[test]
    fn only_the_flag_after_the_program_name_counts() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(launched_by_autostart(v(&["zakilink.exe", "--autostart"])));
        assert!(launched_by_autostart(v(&["zakilink.exe", "--other", "--autostart"])));
        assert!(!launched_by_autostart(v(&["zakilink.exe"])));
        assert!(!launched_by_autostart(v(&["--autostart"])), "that is the program name, not an argument");
        assert!(!launched_by_autostart(v(&["zakilink.exe", "--autostart=1"])));
        assert!(!launched_by_autostart(Vec::<String>::new()));
    }
}

/// The real registry, on a Windows machine: `cargo test autostart_registry -- --ignored`. It is ignored by default because it
/// writes the current user's real Run key (the CI job runs it on a throw-away runner); it puts back whatever was there.
#[cfg(all(test, windows))]
mod registry_tests {
    use super::*;

    #[test]
    #[ignore]
    fn autostart_registry_round_trip() {
        let before = reg::read();
        let exe = current_exe().unwrap();
        reg::remove().unwrap();
        assert_eq!(get().enabled, false, "off after remove");
        assert_eq!(reg::read(), None);
        set(true).unwrap();
        let stored = reg::read().expect("written");
        assert_eq!(stored, command_for(&exe).unwrap(), "stored exactly what the Run key must hold");
        assert_eq!(state_of(Some(&stored), &exe), State::On);
        let i = get();
        assert!(i.enabled && !i.stale);
        // an out-of-date path is repaired by heal(), a missing value is never created by it
        reg::write(r#""D:\Somewhere\else\zakilink.exe" --autostart"#).unwrap();
        assert!(get().stale);
        heal();
        assert_eq!(reg::read().unwrap(), command_for(&exe).unwrap(), "healed to the running file");
        set(false).unwrap();
        assert_eq!(reg::read(), None, "off deletes the value");
        set(false).unwrap(); // deleting what is not there is fine
        heal();
        assert_eq!(reg::read(), None, "heal never creates it");
        match before {
            Some(v) => reg::write(&v).unwrap(),
            None => reg::remove().unwrap(),
        }
    }
}
