//! `--install-service` / `--uninstall-service` (explicit, elevated, opt-in; never run by the app).
//!
//! The helper exe is only ever installed to `%ProgramFiles%\ZakiLink` (admin-writable only) and the
//! service always points there, never at a user-writable location, so a normal user cannot swap
//! the binary that runs as SYSTEM. The Tauri updater never touches it.

use crate::sas::{self, POLICY_KEY, POLICY_VALUE};
use crate::winutil::{wide, Handle};
use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SERVICE_EXISTS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    BuildTrusteeWithSidW, ConvertStringSidToSidW, GetEffectiveRightsFromAclW, GetNamedSecurityInfoW, SE_FILE_OBJECT, TRUSTEE_W,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const MARKER_KEY: &str = r"SOFTWARE\ZakiLink";
const MARKER_VALUE: &str = "SasPolicySetByInstaller";
const PREV_VALUE: &str = "SasPolicyPrevious";

pub struct InstallOpts {
    pub name: String,
    pub enable_sas_policy: bool,
    pub dry_run: bool,
}

/// `"<path>" --service --name <name>`: the path is always quoted (Program Files has a space).
pub fn service_binpath(path: &Path, name: &str) -> String {
    format!("\"{}\" --service --name {}", path.display(), name)
}

pub fn valid_service_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn install_dir() -> PathBuf {
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    pf.join("ZakiLink")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("zakilink-helper.exe")
}

const DESCRIPTION: &str = "خدمة Zaki Link للشاشة الآمنة: تتيح للمشاهد المصرّح له رؤية شاشة القفل ونوافذ UAC وإرسال Ctrl+Alt+Del بعد موافقة صاحب الجهاز.";

fn plan(o: &InstallOpts) -> Vec<String> {
    let exe = installed_exe();
    let mut v = vec![
        format!("require an elevated (administrator) process"),
        format!("create directory {}", install_dir().display()),
        format!("copy {} -> {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(), exe.display()),
        "verify the directory is not writable by Users / Authenticated Users / Everyone".to_string(),
        format!("create service '{}' (LocalSystem, auto-start delayed)", o.name),
        format!("  binPath = {}", service_binpath(&exe, &o.name)),
        "  failure actions: restart after 5 s, 10 s, 30 s (reset after 86400 s)".to_string(),
        "start the service".to_string(),
    ];
    if o.enable_sas_policy {
        v.push(format!("set HKLM\\{POLICY_KEY}\\{POLICY_VALUE} = 1 (only if not already 1 or 3) and record it under HKLM\\{MARKER_KEY} for uninstall"));
    } else {
        v.push("registry: NOT touched (pass --enable-sas-policy to let services send Ctrl+Alt+Del)".to_string());
    }
    v
}

fn io_err(e: windows::core::Error) -> io::Error {
    io::Error::other(e.to_string())
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let tok = Handle(tok);
        let mut el = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        GetTokenInformation(tok.0, TokenElevation, Some(&mut el as *mut _ as *mut c_void), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut ret).is_ok()
            && el.TokenIsElevated != 0
    }
}

pub fn install(o: &InstallOpts) -> io::Result<()> {
    if !valid_service_name(&o.name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "service name must be 1-64 chars of A-Z a-z 0-9 _ -"));
    }
    println!("zakilink-helper install plan{}:", if o.dry_run { " (dry run, nothing is changed)" } else { "" });
    for (i, l) in plan(o).iter().enumerate() {
        println!("  {}. {l}", i + 1);
    }
    if o.dry_run {
        return Ok(());
    }
    if !is_elevated() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "run from an elevated (administrator) prompt"));
    }
    let dir = install_dir();
    let exe = installed_exe();
    let me = std::env::current_exe()?;

    // an upgrade: the running service holds the file open
    stop_service(&o.name);
    std::fs::create_dir_all(&dir)?;
    if let Err(e) = check_not_user_writable(&dir) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("refusing to install: {e}")));
    }
    if me.canonicalize().ok() != exe.canonicalize().ok() {
        std::fs::copy(&me, &exe)?;
    }

    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CREATE_SERVICE | SC_MANAGER_CONNECT).map_err(io_err)?;
        let scm = SvcHandle(scm);
        let wname = wide(&o.name);
        let wdisp = wide("Zaki Link secure desktop helper");
        let wbin = wide(&service_binpath(&exe, &o.name));
        let svc = match CreateServiceW(
            scm.0,
            PCWSTR(wname.as_ptr()),
            PCWSTR(wdisp.as_ptr()),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(wbin.as_ptr()),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(), // LocalSystem
            PCWSTR::null(),
        ) {
            Ok(h) => h,
            Err(e) if e.code() == ERROR_SERVICE_EXISTS.to_hresult() => {
                // upgrade in place: re-point the existing service at the (new) installed exe
                let h = OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), SERVICE_ALL_ACCESS).map_err(io_err)?;
                ChangeServiceConfigW(
                    h,
                    ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                    SERVICE_START_TYPE(SERVICE_NO_CHANGE),
                    SERVICE_ERROR(SERVICE_NO_CHANGE),
                    PCWSTR(wbin.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                )
                .map_err(io_err)?;
                h
            }
            Err(e) => return Err(io_err(e)),
        };
        let svc = SvcHandle(svc);

        let mut desc = wide(DESCRIPTION);
        let d = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(desc.as_mut_ptr()) };
        ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_DESCRIPTION, Some(&d as *const _ as *const c_void)).map_err(io_err)?;
        let delayed = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: true.into() };
        ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&delayed as *const _ as *const c_void)).map_err(io_err)?;
        let mut acts = [
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 10_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 30_000 },
        ];
        let fa = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: PWSTR::null(),
            lpCommand: PWSTR::null(),
            cActions: acts.len() as u32,
            lpsaActions: acts.as_mut_ptr(),
        };
        ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&fa as *const _ as *const c_void)).map_err(io_err)?;

        if o.enable_sas_policy {
            enable_sas_policy()?;
        }
        StartServiceW(svc.0, None).map_err(io_err)?;
    }
    println!("installed and started: {}", o.name);
    Ok(())
}

pub fn uninstall(name: &str, dry_run: bool) -> io::Result<()> {
    if !valid_service_name(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad service name"));
    }
    println!("zakilink-helper uninstall plan{}:", if dry_run { " (dry run, nothing is changed)" } else { "" });
    println!("  1. stop and delete service '{name}'");
    println!("  2. remove {}", installed_exe().display());
    println!("  3. revert the SoftwareSASGeneration policy only if this installer set it");
    if dry_run {
        return Ok(());
    }
    if !is_elevated() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "run from an elevated (administrator) prompt"));
    }
    stop_service(name);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map_err(io_err)?;
        let scm = SvcHandle(scm);
        let wname = wide(name);
        if let Ok(h) = OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), 0x10000 /* DELETE */) {
            let h = SvcHandle(h);
            DeleteService(h.0).map_err(io_err)?;
        }
    }
    let exe = installed_exe();
    let removed = std::fs::remove_file(&exe).is_ok() || !exe.exists();
    let _ = std::fs::remove_dir(install_dir());
    revert_sas_policy();
    if !removed {
        println!("note: could not delete {} (in use?). Delete it manually after a reboot.", exe.display());
    }
    println!("uninstalled: {name}");
    Ok(())
}

struct SvcHandle(SC_HANDLE);
impl Drop for SvcHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

/// Stop the service (if it exists and runs) and wait up to 15 s for it to be gone.
fn stop_service(name: &str) {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else { return };
        let scm = SvcHandle(scm);
        let wname = wide(name);
        let Ok(h) = OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), SERVICE_STOP | SERVICE_QUERY_STATUS) else { return };
        let h = SvcHandle(h);
        let mut st = SERVICE_STATUS::default();
        let _ = ControlService(h.0, SERVICE_CONTROL_STOP, &mut st);
        for _ in 0..30 {
            if QueryServiceStatus(h.0, &mut st).is_err() || st.dwCurrentState == SERVICE_STOPPED {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}

/// Fails if Users / Authenticated Users / Everyone could write into `dir`.
fn check_not_user_writable(dir: &Path) -> Result<(), String> {
    const BAD: u32 = 0x2 /* ADD_FILE / WRITE_DATA */ | 0x4 /* ADD_SUBDIR / APPEND */ | 0x10000 /* DELETE */ | 0x40000 /* WRITE_DAC */ | 0x80000 /* WRITE_OWNER */ | 0x4000_0000 | 0x1000_0000;
    unsafe {
        let w = wide(&dir.to_string_lossy());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetNamedSecurityInfoW(PCWSTR(w.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut dacl), None, &mut sd);
        if r.0 != 0 {
            return Err(format!("cannot read the directory ACL (error {})", r.0));
        }
        let mut result = Ok(());
        for (sid_str, label) in [("S-1-5-32-545", "Users"), ("S-1-5-11", "Authenticated Users"), ("S-1-1-0", "Everyone")] {
            let ws = wide(sid_str);
            let mut sid = PSID::default();
            if ConvertStringSidToSidW(PCWSTR(ws.as_ptr()), &mut sid).is_err() {
                continue;
            }
            let mut trustee = TRUSTEE_W::default();
            BuildTrusteeWithSidW(&mut trustee, Some(sid));
            let mut mask = 0u32;
            let rr = GetEffectiveRightsFromAclW(dacl, &trustee, &mut mask);
            let _ = LocalFree(Some(HLOCAL(sid.0)));
            if rr.0 == 0 && mask & BAD != 0 {
                result = Err(format!("{label} can write to {}", dir.display()));
                break;
            }
        }
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        result
    }
}

/* ---- the only registry writes in the whole helper: explicit, behind --enable-sas-policy ---- */

fn set_dword(subkey: &str, name: &str, val: u32) -> io::Result<()> {
    unsafe {
        let k = wide(subkey);
        let n = wide(name);
        let mut hk = HKEY::default();
        let r = RegCreateKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut hk, None);
        if r.0 != 0 {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
        let r = RegSetValueExW(hk, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&val.to_le_bytes()));
        let _ = RegCloseKey(hk);
        if r.0 != 0 { Err(io::Error::from_raw_os_error(r.0 as i32)) } else { Ok(()) }
    }
}

fn delete_value(subkey: &str, name: &str) {
    unsafe {
        let k = wide(subkey);
        let n = wide(name);
        let mut hk = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), None, KEY_SET_VALUE, &mut hk).0 == 0 {
            let _ = RegDeleteValueW(hk, PCWSTR(n.as_ptr()));
            let _ = RegCloseKey(hk);
        }
    }
}

fn get_dword(subkey: &str, name: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_DWORD};
    unsafe {
        let k = wide(subkey);
        let n = wide(name);
        let mut data = 0u32;
        let mut len = 4u32;
        let r = RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut c_void), Some(&mut len));
        if r.0 == 0 { Some(data) } else { None }
    }
}

fn enable_sas_policy() -> io::Result<()> {
    match sas::read_policy() {
        Some(1) | Some(3) => Ok(()), // already allowed by someone else: leave it alone, record nothing
        prev => {
            if let Some(p) = prev {
                set_dword(MARKER_KEY, PREV_VALUE, p)?;
            }
            set_dword(MARKER_KEY, MARKER_VALUE, 1)?;
            set_dword(POLICY_KEY, POLICY_VALUE, 1)
        }
    }
}

fn revert_sas_policy() {
    if get_dword(MARKER_KEY, MARKER_VALUE) != Some(1) {
        return; // we never set it: not ours to remove
    }
    match get_dword(MARKER_KEY, PREV_VALUE) {
        Some(p) => {
            let _ = set_dword(POLICY_KEY, POLICY_VALUE, p);
        }
        None => delete_value(POLICY_KEY, POLICY_VALUE),
    }
    unsafe {
        let k = wide(MARKER_KEY);
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()));
    }
}
