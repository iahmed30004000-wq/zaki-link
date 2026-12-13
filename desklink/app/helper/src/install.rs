//! `--install-service` / `--uninstall-service` / `--status` (install and uninstall are explicit,
//! elevated, opt-in; the app only ever starts them through a UAC prompt, it never writes system state).
//!
//! The helper exe is only ever installed to `<known Program Files>\Zaki Link Helper` (found with
//! SHGetKnownFolderPath, never `%ProgramFiles%`) and the service always points there, never at a
//! user-writable location, so a normal user cannot swap the binary that runs as SYSTEM. After copying,
//! the REAL DACL of the exe, its directory and Program Files is checked (`trust`), and the service
//! re-checks it every time it starts. The Tauri updater never touches the installed helper.
//!
//! `--unattended` (default OFF) is the administrator's decision to let the app arm the helper without
//! a UAC prompt each time. It is stored in the machine-wide ProgramData config (admin-write only),
//! never in the user's profile.

use crate::sas::{self, POLICY_KEY, POLICY_VALUE};
use crate::shared::{hash, paths};
use crate::state;
use crate::trust;
use crate::winutil::{wide, Handle};
use serde::Serialize;
use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SERVICE_EXISTS, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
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
    /// let the app arm without a UAC prompt (machine-wide, admin-chosen, default OFF)
    pub unattended: bool,
    pub dry_run: bool,
    /// the SHA-256 of the exe the person confirmed in the app: the bytes that get installed must match
    /// (so a swap of the user-writable bundled copy after the confirmation is caught)
    pub expect_sha256: Option<String>,
    /// also install `zakilink-net.exe` (the pre-login host's relay process) from beside this exe, but ONLY if it carries a valid signature of the
    /// release's service key (best effort: without a key / signature it is skipped and the install goes on as before)
    pub with_net: bool,
}

/// `"<path>" --service --name <name>`: the path is always quoted (Program Files has a space).
pub fn service_binpath(path: &Path, name: &str) -> String {
    format!("\"{}\" --service --name {}", path.display(), name)
}

pub fn valid_service_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `<known Program Files>\Zaki Link Helper` (never derived from an environment variable).
pub fn install_dir() -> PathBuf {
    paths::install_dir().unwrap_or_else(|| PathBuf::from(r"C:\Program Files").join(paths::HELPER_DIR_NAME))
}

pub fn installed_exe() -> PathBuf {
    install_dir().join(paths::HELPER_EXE)
}

const DESCRIPTION: &str = "خدمة Zaki Link للشاشة الآمنة: تتيح للمشاهد المصرّح له رؤية شاشة القفل ونوافذ UAC وإرسال Ctrl+Alt+Del بعد موافقة صاحب الجهاز.";

fn plan(o: &InstallOpts) -> Vec<String> {
    let exe = installed_exe();
    let mut v = vec![
        format!("require an elevated (administrator) process"),
        format!("create directory {}", install_dir().display()),
        format!("copy {} -> {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(), exe.display()),
        "verify the REAL ACL of the exe, its directory and Program Files: owner SYSTEM/TrustedInstaller/Administrators and NO write/delete/change-permission ACE for any other SID".to_string(),
        format!("write the machine-wide config (ProgramData\\ZakiLink, SYSTEM+Administrators full, Users read): unattended = {}", o.unattended),
        format!("create service '{}' (LocalSystem, auto-start delayed)", o.name),
        format!("  binPath = {}", service_binpath(&exe, &o.name)),
        "  failure actions: restart after 5 s, 10 s, 30 s (reset after 86400 s)".to_string(),
        "start the service".to_string(),
    ];
    if o.expect_sha256.is_some() {
        v.push("verify the SHA-256 of the exe being installed against the digest the person confirmed in the app".to_string());
    }
    if o.with_net {
        v.push(format!("also install {NET_EXE} beside it ONLY if its .sig verifies against the service key for exactly that file name (else skipped, the install goes on)"));
    }
    if o.unattended {
        v.push("UNATTENDED MODE: the app can arm the helper without a UAC prompt; any code running as the interactive user could then drive the lock screen / UAC desktop".to_string());
    } else {
        v.push("attended mode (default): every arming needs a UAC consent from an administrator".to_string());
    }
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

pub const NET_EXE: &str = "zakilink-net.exe";

/// Copy `zakilink-net.exe` (beside `me`, in the same user-writable folder as the helper was) into the admin-only install dir: only if its
/// `.sig` verifies against the service key for exactly that file name, and the bytes written are the bytes verified.
fn install_net_exe(me: &Path, dir: &Path) -> Result<(), String> {
    use crate::shared::upgrade::{self, MAX_EXE, MAX_SIG};
    let src = me.with_file_name(NET_EXE);
    let mut sigp = src.as_os_str().to_owned();
    sigp.push(".sig");
    let bytes = std::fs::read(&src).map_err(|_| "not shipped".to_string())?;
    if bytes.len() > MAX_EXE {
        return Err("too large".into());
    }
    let sig = std::fs::read(Path::new(&sigp)).ok().filter(|b| b.len() <= MAX_SIG).ok_or("no signature")?;
    let sig = std::str::from_utf8(&sig).map_err(|_| "bad signature")?;
    upgrade::verify_for_service_file(&bytes, sig, NET_EXE).map_err(|e| e.code().to_string())?;
    let target = dir.join(NET_EXE);
    let _ = std::fs::remove_file(&target);
    std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
    if let Err(e) = trust::verify_trusted_file(&target, NET_EXE) {
        let _ = std::fs::remove_file(&target);
        return Err(e);
    }
    Ok(())
}

/// The signing time of `bytes` according to the `<exe>.sig` that ships beside the file, only if that signature really verifies
/// (anything else: unknown, 0).
fn signed_ts(exe: &Path, bytes: &[u8]) -> Option<u64> {
    use crate::shared::upgrade::{self, MAX_SIG};
    let mut sig = exe.as_os_str().to_owned();
    sig.push(".sig");
    let sig = std::fs::read(Path::new(&sig)).ok().filter(|b| b.len() <= MAX_SIG)?;
    upgrade::verify_for_service(bytes, std::str::from_utf8(&sig).ok()?).ok().map(|v| v.timestamp)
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

    // read the bytes ONCE: what is hashed is exactly what is written (the source may sit in a
    // user-writable folder and could be swapped between a hash and a copy)
    let same_file = me.canonicalize().ok() == exe.canonicalize().ok();
    let payload = if same_file { None } else { Some(std::fs::read(&me)?) };
    if let (Some(want), Some(bytes)) = (&o.expect_sha256, &payload) {
        let got = hash::hex(&hash::sha256(bytes)?);
        if !hash::same_digest(&got, want) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("refusing to install: the helper's SHA-256 is {got}, not the confirmed {want}")));
        }
    } else if o.expect_sha256.is_some() && same_file {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "--expect-sha256 is for installing a copy, not for re-running the installed exe"));
    }

    // an upgrade: the running service holds the file open
    stop_service(&o.name);
    std::fs::create_dir_all(&dir)?;
    // leftovers of a previous uninstall (a running exe cannot be deleted, only renamed away)
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().ends_with(".removed") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let pkg_ts = payload.as_deref().and_then(|b| signed_ts(&me, b));
    if let Some(bytes) = payload {
        std::fs::write(&exe, bytes)?;
    }
    // the copy must really be admin-only (real DACL): otherwise refuse, and do not leave it behind
    if let Err(e) = trust::verify_trusted_location(&exe) {
        let _ = std::fs::remove_file(&exe);
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("refusing to install: {e}")));
    }
    state::write_config(&state::Config { unattended: o.unattended, ..Default::default() })?;
    // remember when the installed file was signed (the signature shipped beside it), so the service never goes back to an older one
    if let Some(ts) = pkg_ts {
        let _ = state::write_pkg_ts(ts);
    }
    if o.with_net && !same_file {
        match install_net_exe(&me, &dir) {
            Ok(()) => println!("installed {NET_EXE} (signature verified)"),
            Err(e) => println!("note: {NET_EXE} was not installed ({e}); the pre-login host stays unavailable, everything else is unaffected"),
        }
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
    println!("  3. remove the machine-wide state in ProgramData\\ZakiLink");
    println!("  4. revert the SoftwareSASGeneration policy only if this installer set it");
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
    // the net process left with the service (its job ended); a running image can only be renamed away
    let net = install_dir().join(NET_EXE);
    if std::fs::remove_file(&net).is_err() && net.exists() {
        let _ = std::fs::rename(&net, install_dir().join(format!("{NET_EXE}.removed")));
    }
    let exe = installed_exe();
    let mut removed = std::fs::remove_file(&exe).is_ok() || !exe.exists();
    if !removed {
        // this very process may BE the installed exe (the app uninstalls from the admin-only copy):
        // a running image cannot be deleted but it can be renamed, which takes it out of service
        let aside = exe.with_extension("exe.removed");
        let _ = std::fs::remove_file(&aside);
        removed = std::fs::rename(&exe, &aside).is_ok();
    }
    let _ = std::fs::remove_dir(install_dir());
    state::remove_all();
    revert_sas_policy();
    if !removed {
        println!("note: could not remove {} (in use?). Delete it manually after a reboot.", exe.display());
    } else if exe.with_extension("exe.removed").exists() {
        println!("note: the running copy was renamed to {} (nothing references it; delete it when convenient).", exe.with_extension("exe.removed").display());
    }
    println!("uninstalled: {name}");
    Ok(())
}

/// `--prelogin-set --handoff=<path>` (elevated): store the credentials the app prepared, switch the separate pre-login switch ON, restart the
/// service so it decides again. Only with service mode (unattended) installed. Never prints what it read.
pub fn prelogin_set(name: &str, handoff: &str) -> io::Result<()> {
    use crate::shared::prelogin_store as ps;
    if !valid_service_name(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad service name"));
    }
    if !is_elevated() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "run from an elevated (administrator) prompt"));
    }
    if !state::read_config_trusted().unattended || !installed_exe().exists() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "service mode is not installed"));
    }
    let lad = paths::local_app_data().ok_or_else(|| io::Error::other("no profile folder"))?;
    if !ps::handoff_path_ok(handoff, &lad.to_string_lossy()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the hand-over file is not at the expected place"));
    }
    let bytes = std::fs::read(handoff).map_err(|_| io::Error::other("cannot read the hand-over file"))?;
    let start = ps::parse_handoff(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    state::write_prelogin(&start)?;
    state::set_prelogin_flag(true)?;
    restart_service(name);
    println!("pre-login credentials stored; the switch is ON");
    Ok(())
}

/// `--prelogin-clear` (elevated): switch OFF and delete the stored secret.
pub fn prelogin_clear(name: &str) -> io::Result<()> {
    if !valid_service_name(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad service name"));
    }
    if !is_elevated() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "run from an elevated (administrator) prompt"));
    }
    state::clear_prelogin();
    let _ = state::set_prelogin_flag(false);
    restart_service(name);
    println!("pre-login credentials removed; the switch is OFF");
    Ok(())
}

fn restart_service(name: &str) {
    stop_service(name);
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else { return };
        let scm = SvcHandle(scm);
        let wname = wide(name);
        if let Ok(h) = OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), SERVICE_START) {
            let h = SvcHandle(h);
            let _ = StartServiceW(h.0, None);
        }
    }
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

/* ---- --status (read-only; the app runs it without elevation) ---- */

#[derive(Serialize, Debug, Default)]
pub struct StatusReport {
    pub ver: String,
    /// the service exists and the installed exe is there
    pub installed: bool,
    pub running: bool,
    /// the installed exe passed the admin-only location / DACL check
    pub trusted: bool,
    pub armed: bool,
    pub remaining_s: u64,
    pub session: u32,
    pub unattended: bool,
    pub sas_ready: bool,
    /// signing time of the installed helper (unix seconds, 0 = unknown)
    pub pkg_ts: u64,
    /// raw SoftwareSASGeneration value, if set
    pub sas_policy: Option<u32>,
    /// this helper has the pre-login bridge (8-3d): older ones do not report it
    pub bridge: bool,
    /// zakilink-net.exe sits beside the installed helper in the admin-only folder (it only gets there signed with the service key)
    pub net_exe: bool,
    /// the separate «allow before sign-in» switch is on (the credentials themselves are admin-only and never reported)
    pub prelogin: bool,
    /// the net process: off | connecting | online | refused | offline | yielded
    pub net: String,
}

/// Is the service installed / running? (SCM, no elevation needed for these two rights.)
fn service_state(name: &str) -> (bool, bool) {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else { return (false, false) };
        let scm = SvcHandle(scm);
        let wname = wide(name);
        let Ok(h) = OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), SERVICE_QUERY_STATUS) else { return (false, false) };
        let h = SvcHandle(h);
        let mut st = SERVICE_STATUS::default();
        let running = QueryServiceStatus(h.0, &mut st).is_ok() && st.dwCurrentState == SERVICE_RUNNING;
        (true, running)
    }
}

pub fn status(name: &str) -> StatusReport {
    let exe = installed_exe();
    let (svc, running) = service_state(name);
    let st = if running { state::read_status() } else { None };
    StatusReport {
        ver: crate::VERSION.to_string(),
        installed: svc && exe.exists(),
        running,
        trusted: exe.exists() && trust::verify_trusted_location(&exe).is_ok(),
        armed: st.as_ref().map(|s| s.armed).unwrap_or(false),
        remaining_s: st.as_ref().filter(|s| s.armed).map(|s| s.until_unix.saturating_sub(state::now_unix())).unwrap_or(0),
        session: st.as_ref().filter(|s| s.armed).map(|s| s.session).unwrap_or(0),
        unattended: st.as_ref().map(|s| s.unattended).unwrap_or(false),
        sas_ready: sas::sas_ready(),
        pkg_ts: state::read_pkg_ts(),
        sas_policy: sas::read_policy(),
        bridge: true,
        net_exe: exe.parent().map(|d| d.join(NET_EXE)).map(|p| p.exists() && trust::verify_trusted_file(&p, NET_EXE).is_ok()).unwrap_or(false),
        prelogin: running && state::read_config_trusted().prelogin,
        net: st.as_ref().map(|s| s.net.clone()).unwrap_or_default(),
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
