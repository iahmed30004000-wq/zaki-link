//! The SYSTEM service. It starts DISARMED and deliberately has a tiny, authenticated surface:
//!
//! * Disarmed (the default): no agent process exists, so nothing is captured, nothing is injected and
//!   no app-facing pipe exists. At idle the service sleeps in WaitForMultipleObjects (no polling).
//! * It becomes armed only through
//!     - the ADMIN control pipe (`<name>-ctl`, DACL = SYSTEM + Administrators; the caller's token is
//!       checked again with ImpersonateNamedPipeClient: elevated AND Administrators enabled). The only
//!       way to get such a caller is a UAC consent on the secure desktop;
//!     - the USER pipe (`<name>-usr`), which exists ONLY if an administrator chose unattended mode at
//!       install time (machine-wide config in ProgramData, admin-write only).
//! * Arming is bound to the caller's interactive session id (it must be the active console session),
//!   lasts at most 8 hours, and ends on expiry, `--disarm`, logoff / session change, or when the app
//!   disconnects (the agent exits with `EXIT_CLIENT_LEFT`).
//! * While armed it launches/watches ONE child (the session agent) in that session.
//! * The SAS pipe (`<name>-svc`, SYSTEM only) answers the agent's Ctrl+Alt+Del request with a real
//!   result, only for the child PID we spawned, at most once per 3 s.
//!
//! It never reads a path from a pipe, never runs anything a pipe names (the only path that arrives is
//! a client image string handed to the agent for a best-effort comparison), and only ever terminates
//! the child whose handle it owns. It refuses to run at all unless its exe is in the admin-only
//! `Program Files\Zaki Link Helper` directory (real DACL check).

use crate::shared::arm::ArmState;
use crate::shared::ctl::{self, Caller, Ctx, PipeKind};
use crate::shared::netproto;
use crate::shared::proto::{validate_sid, ADMIN_CTL_SDDL, SAS_MIN_GAP_MS, SERVICE_PIPE_SDDL, USER_ARM_SDDL};
use crate::winutil::{console_session, new_named_event, now_ms, pipe_client_identity, token_user_sid, wide, Handle};
use crate::{sas, state, trust, EXIT_CLIENT_LEFT};
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary, TokenSessionId, SECURITY_ATTRIBUTES, TOKEN_ACCESS_MASK,
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::RemoteDesktop::WTSQueryUserToken;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, SetEvent, TerminateProcess, WaitForMultipleObjects,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
};

const WTS_SESSION_LOGOFF: u32 = 6;
/// How long the service waits for the agent to leave on its own before it terminates it.
const GRACE_MS: u32 = 1500;

static SERVICE_NAME: OnceLock<String> = OnceLock::new();
static STATUS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STOP_EV: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static WAKE_EV: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// PID of the one child agent we spawned (0 = none). The SAS pipe only trusts this PID.
static CHILD_PID: AtomicU32 = AtomicU32::new(0);
/// A WTS session event happened since the supervisor last looked (resets the spawn back-off).
static SESSION_EVENT: AtomicBool = AtomicBool::new(false);
static ARM: Mutex<ArmState> = Mutex::new(ArmState::new());
static UNATTENDED: AtomicBool = AtomicBool::new(false);
/// A new helper was put in place and the service is about to restart: nothing new is accepted any more.
static RESTARTING: AtomicBool = AtomicBool::new(false);
static STOP_SEQ: AtomicU32 = AtomicU32::new(0);

/// Entry point for `--service`: hands the thread to the service control manager.
pub fn run_dispatcher(name: &str) -> io::Result<()> {
    let _ = SERVICE_NAME.set(name.to_string());
    let mut wname = wide(name);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(wname.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR::null(), lpServiceProc: None },
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()).map_err(|e| io::Error::other(e.to_string())) }
}

fn set_status(state: SERVICE_STATUS_CURRENT_STATE, accepted: u32, exit_code: u32) {
    let h = STATUS.load(Ordering::SeqCst);
    if h.is_null() {
        return;
    }
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_STOP_PENDING { 5000 } else { 0 },
    };
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(h), &st);
    }
}

pub(crate) fn wake() {
    let h = WAKE_EV.load(Ordering::SeqCst);
    if !h.is_null() {
        unsafe {
            let _ = SetEvent(HANDLE(h));
        }
    }
}

unsafe extern "system" fn ctrl_handler(ctrl: u32, event_type: u32, data: *mut c_void, _ctx: *mut c_void) -> u32 {
    match ctrl {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            set_status(SERVICE_STOP_PENDING, 0, 0);
            let h = STOP_EV.load(Ordering::SeqCst);
            if !h.is_null() {
                let _ = SetEvent(HANDLE(h));
            }
        }
        SERVICE_CONTROL_SESSIONCHANGE => {
            // logon / logoff / console connect-disconnect / remote connect-disconnect / lock / unlock.
            // WTSSESSION_NOTIFICATION { cbSize: u32, dwSessionId: u32 }
            if event_type == WTS_SESSION_LOGOFF && !data.is_null() {
                let sess = *(data as *const u32).add(1);
                if let Ok(mut a) = ARM.lock() {
                    a.on_session_end(sess);
                }
                crate::netproc::session_ended(); // the person's own app (which may have taken the id from the net process) is gone
            }
            SESSION_EVENT.store(true, Ordering::SeqCst);
            wake(); // the supervisor recomputes which session (if any) should have an agent
        }
        _ => {}
    }
    0
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = SERVICE_NAME.get().cloned().unwrap_or_else(|| crate::DEFAULT_SERVICE.to_string());
    let wname = wide(&name);
    let Ok(h) = RegisterServiceCtrlHandlerExW(PCWSTR(wname.as_ptr()), Some(ctrl_handler), None) else { return };
    STATUS.store(h.0, Ordering::SeqCst);

    // Refuse to run unless the exe sits in an admin-only directory: a SYSTEM service whose image a
    // normal user could replace is a privilege escalation.
    let exe = match std::env::current_exe().map_err(|e| e.to_string()).and_then(|p| trust::verify_trusted_location(&p)) {
        Ok(p) => p,
        Err(_) => {
            set_status(SERVICE_STOPPED, 0, 5 /* ERROR_ACCESS_DENIED */);
            return;
        }
    };
    let (Ok(stop), Ok(wk)) = (crate::winutil::new_event(true), crate::winutil::new_event(false)) else {
        set_status(SERVICE_STOPPED, 0, 1);
        return;
    };
    STOP_EV.store(stop.0 .0, Ordering::SeqCst);
    WAKE_EV.store(wk.0 .0, Ordering::SeqCst);

    crate::shared::upgrade::clean_leftovers(&exe);
    let unattended = state::read_config_trusted().unattended;
    UNATTENDED.store(unattended, Ordering::SeqCst);
    publish_status();
    set_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SESSIONCHANGE | SERVICE_ACCEPT_SHUTDOWN, 0);

    let sas_name = format!("{name}-svc");
    std::thread::Builder::new().name("zakilink-sas-pipe".into()).spawn(move || sas_pipe_thread(&sas_name)).ok();
    let ctl_name = format!("{name}-ctl");
    std::thread::Builder::new()
        .name("zakilink-ctl-pipe".into())
        .spawn(move || line_pipe_thread(&ctl_name, ADMIN_CTL_SDDL, PipeKind::Admin))
        .ok();
    if unattended {
        let usr_name = format!("{name}-usr");
        std::thread::Builder::new()
            .name("zakilink-usr-pipe".into())
            .spawn(move || line_pipe_thread(&usr_name, USER_ARM_SDDL, PipeKind::User))
            .ok();
    }

    // the pre-login host's net process: only if service mode AND the separate switch AND stored credentials; decided once, here
    // (the installer is the only writer of those, and it restarts the service), so a PC that did not opt in has nothing extra running
    if netproto::should_run(unattended, state::read_config_trusted().prelogin, state::read_net_start().is_some()) {
        crate::netproc::start(&name, &exe, stop.0);
    }

    supervise(&name, &exe, stop.0, wk.0);

    if let Ok(mut a) = ARM.lock() {
        a.disarm();
    }
    publish_status();
    set_status(SERVICE_STOPPED, 0, 0);
    STOP_EV.store(std::ptr::null_mut(), Ordering::SeqCst);
    WAKE_EV.store(std::ptr::null_mut(), Ordering::SeqCst);
}

/* ------------------------------------------------------------------ status file */

fn publish_status() {
    let now = now_ms();
    let unattended = UNATTENDED.load(Ordering::SeqCst);
    let (armed, rem, session) = match ARM.lock() {
        Ok(a) => (a.armed(now).is_some(), a.remaining_ms(now).unwrap_or(0), a.armed(now).map(|x| x.session).unwrap_or(0)),
        Err(_) => (false, 0, 0),
    };
    state::write_status(&state::Status {
        ver: crate::VERSION.to_string(),
        pid: std::process::id(),
        armed,
        until_unix: state::now_unix() + rem / 1000,
        session,
        unattended,
        sas_ready: sas::sas_ready(),
        updated_unix: state::now_unix(),
        net: crate::netproc::state_name().to_string(),
    });
}

/* ------------------------------------------------------------------ supervisor */

pub(crate) struct Child {
    h: Handle,
    session: u32,
    started: Instant,
    /// the arming deadline this child was started for (a re-arm replaces the child)
    until_ms: u64,
    stop_ev: Handle,
}

impl Child {
    /// The process has ended.
    pub(crate) fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.h.0, 0) == WAIT_OBJECT_0 }
    }
}

/// Ask the agent to leave (it releases held input and closes its pipe), then force it.
fn stop_child(c: Child) {
    CHILD_PID.store(0, Ordering::SeqCst);
    stop_proc(c);
}

/// The same for the bridge agent, which has nothing to do with the SAS pipe's trusted pid.
pub(crate) fn stop_proc(c: Child) {
    unsafe {
        let _ = SetEvent(c.stop_ev.0);
        if WaitForSingleObject(c.h.0, GRACE_MS) != WAIT_OBJECT_0 {
            let _ = TerminateProcess(c.h.0, 0); // our own child, through the handle we got from CreateProcess
            let _ = WaitForSingleObject(c.h.0, 1000);
        }
    }
}

fn supervise(name: &str, exe: &std::path::Path, stop: HANDLE, wake_ev: HANDLE) {
    let mut child: Option<Child> = None;
    let mut failures = 0u32;
    let mut not_before = Instant::now();
    // the status file also tells the app how the pre-login net process is doing: publish when that changes (it used to be written only when
    // the arming changed, so "net" stayed at its first value for ever)
    let mut last_net = "";
    loop {
        let wall_left_ms: Option<u64>;
        let now = now_ms();
        let console = console_session();
        let desired = {
            let mut a = ARM.lock().unwrap();
            // both clocks: the monotonic one may not advance while the PC sleeps, the wall one does
            let changed = a.tick(now) | a.expire_wall(state::now_unix()) | a.on_console_session(console);
            let d = a.armed(now).map(|x| (x.session, x.until_ms, x.image.clone(), x.nonce.clone()));
            wall_left_ms = a.remaining_wall_s(state::now_unix()).filter(|_| d.is_some()).map(|s| s.saturating_mul(1000));
            drop(a);
            let net = crate::netproc::state_name();
            if netproto::status_publish_needed(changed, last_net, net) {
                last_net = net;
                publish_status();
            }
            d
        };
        if SESSION_EVENT.swap(false, Ordering::SeqCst) {
            // a logon/logoff/switch just happened: a back-off earned while nobody was logged in
            // (WTSQueryUserToken failing at the sign-in screen) must not delay the next start
            failures = 0;
            not_before = Instant::now();
        }
        if let Some(c) = &child {
            let keep = matches!(&desired, Some((s, u, _, _)) if *s == c.session && *u == c.until_ms);
            if !keep {
                stop_child(child.take().unwrap());
            }
        }
        if child.is_none() {
            if let Some((sess, until, image, nonce)) = &desired {
                if Instant::now() >= not_before {
                    // the agent's own window is the nearer of the two clocks
                    let left = until.saturating_sub(now).min(wall_left_ms.unwrap_or(u64::MAX));
                    match spawn_agent(*sess, name, exe, left, image.as_deref(), nonce.as_deref(), *until) {
                        Ok(c) => child = Some(c),
                        Err(_) => {
                            failures += 1;
                            not_before = Instant::now() + backoff(&mut failures);
                        }
                    }
                }
            }
        }

        let mut handles = vec![stop, wake_ev];
        if let Some(c) = &child {
            handles.push(c.h.0);
        }
        // sleep until something happens; only an arming deadline or a pending back-off needs a timeout
        let mut timeout = INFINITE;
        if let Some((_, until, _, _)) = &desired {
            let mono_left = until.saturating_sub(now_ms());
            timeout = mono_left.min(wall_left_ms.unwrap_or(u64::MAX)).min(u32::MAX as u64 - 2) as u32 + 1;
            if child.is_none() {
                let bo = not_before.saturating_duration_since(Instant::now()).as_millis().min(u32::MAX as u128 - 2) as u32 + 1;
                timeout = timeout.min(bo);
            }
        }
        let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        if r == WAIT_TIMEOUT {
            continue;
        }
        match r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize {
            0 => break,
            1 => {} // wake: arm/disarm request or session change: recompute at the top
            2 => {
                // the agent exited
                let c = child.take().unwrap();
                let mut code = 0u32;
                unsafe {
                    let _ = GetExitCodeProcess(c.h.0, &mut code);
                }
                CHILD_PID.store(0, Ordering::SeqCst);
                if code == EXIT_CLIENT_LEFT {
                    // the app disconnected: the arming ends with it (a new session needs a new consent)
                    if let Ok(mut a) = ARM.lock() {
                        a.disarm();
                    }
                    publish_status();
                    failures = 0;
                } else if c.started.elapsed() > Duration::from_secs(30) {
                    failures = 0; // it ran fine for a while: this is a normal restart
                    not_before = Instant::now() + backoff(&mut failures);
                } else {
                    failures += 1;
                    not_before = Instant::now() + backoff(&mut failures);
                }
            }
            _ => std::thread::sleep(Duration::from_secs(1)), // WAIT_FAILED: never spin
        }
    }
    if let Some(c) = child.take() {
        stop_child(c);
    }
}

/// 1 s, then 5 s, 15 s, 60 s; after 5 rapid failures give up for 5 minutes.
fn backoff(failures: &mut u32) -> Duration {
    match *failures {
        0 => Duration::from_secs(1),
        1 => Duration::from_secs(5),
        2 => Duration::from_secs(15),
        3 | 4 => Duration::from_secs(60),
        _ => {
            *failures = 0;
            Duration::from_secs(300)
        }
    }
}

/// A copy of OUR (SYSTEM) token, moved into the given session.
unsafe fn system_token_in_session(session: u32) -> io::Result<Handle> {
    let mut own = HANDLE::default();
    OpenProcessToken(
        GetCurrentProcess(),
        TOKEN_ACCESS_MASK(TOKEN_DUPLICATE.0 | TOKEN_QUERY.0 | TOKEN_ASSIGN_PRIMARY.0 | TOKEN_ADJUST_SESSIONID.0 | TOKEN_ADJUST_DEFAULT.0),
        &mut own,
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    let own = Handle(own);
    let mut dup = HANDLE::default();
    DuplicateTokenEx(own.0, TOKEN_ACCESS_MASK(0xF01FF), None::<*const SECURITY_ATTRIBUTES>, SecurityImpersonation, TokenPrimary, &mut dup)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let dup = Handle(dup);
    SetTokenInformation(dup.0, TokenSessionId, &session as *const u32 as *const c_void, 4).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(dup)
}

/// The bridge agent (8-3d): the same exe as an agent in the console session, but for nobody in particular (no user token is needed: the
/// sign-in screen has none), serving a SYSTEM-only pipe to this very process. Not the arming path: the SAS pipe never trusts it.
pub(crate) fn spawn_bridge_agent(session: u32, service_name: &str, exe: &std::path::Path, expires_secs: u64, nonce: &str) -> io::Result<Child> {
    let exe = trust::verify_trusted_location(exe).map_err(io::Error::other)?;
    if !crate::arm::nonce_ok(nonce) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad nonce"));
    }
    unsafe {
        let dup = system_token_in_session(session)?;
        let mut env: *mut c_void = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut env, Some(dup.0), false).map_err(|e| io::Error::other(e.to_string()))?;
        let stop_name = format!("Global\\ZakiLinkHelper-brgstop-{}-{}-{:016x}", std::process::id(), STOP_SEQ.fetch_add(1, Ordering::SeqCst), crate::winutil::random_u64());
        let stop_ev = new_named_event(&stop_name, SERVICE_PIPE_SDDL)?; // SYSTEM only
        let args = crate::shared::bridge::agent_args(&bridge_pipe_name(service_name), std::process::id(), &stop_name, expires_secs.max(1), nonce, &format!("{service_name}-svc"));
        let mut cmd = wide(&format!("\"{}\" {args}", exe.display()));
        let mut desktop = wide("winsta0\\default");
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(Some(dup.0), PCWSTR::null(), Some(PWSTR(cmd.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, Some(env), PCWSTR::null(), &si, &mut pi);
        let _ = DestroyEnvironmentBlock(env);
        r.map_err(|e| io::Error::other(e.to_string()))?;
        let _ = CloseHandle(pi.hThread);
        Ok(Child { h: Handle(pi.hProcess), session, started: Instant::now(), until_ms: 0, stop_ev })
    }
}

pub(crate) fn bridge_pipe_name(service_name: &str) -> String {
    format!("{service_name}-brg")
}

fn spawn_agent(session: u32, service_name: &str, exe: &std::path::Path, remaining_ms: u64, image: Option<&str>, nonce: Option<&str>, until_ms: u64) -> io::Result<Child> {
    // the image is re-verified at every start, not only when the service started
    let exe = trust::verify_trusted_location(exe).map_err(io::Error::other)?;
    unsafe {
        let mut user_tok = HANDLE::default();
        WTSQueryUserToken(session, &mut user_tok).map_err(|e| io::Error::other(e.to_string()))?;
        let user_tok = Handle(user_tok);
        let sid = token_user_sid(user_tok.0)?;
        if !validate_sid(&sid) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected SID"));
        }

        let dup = system_token_in_session(session)?;

        let mut env: *mut c_void = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut env, Some(dup.0), false).map_err(|e| io::Error::other(e.to_string()))?;

        // unpredictable name; creation FAILS if the name already exists (nobody can pre-create or reuse it)
        let stop_name = format!("Global\\ZakiLinkHelper-stop-{}-{}-{:016x}", std::process::id(), STOP_SEQ.fetch_add(1, Ordering::SeqCst), crate::winutil::random_u64());
        let stop_ev = new_named_event(&stop_name, SERVICE_PIPE_SDDL)?; // SYSTEM only
        let expires = (remaining_ms / 1000).max(1);
        let mut cmdline = format!(
            "\"{}\" --session-helper --user-sid {sid} --pipe {} --sas-pipe {service_name}-svc --stop-event {stop_name} --expires-secs {expires}",
            exe.display(),
            crate::DEFAULT_PIPE
        );
        // ONE token each (`--name=value`), re-validated here although the arm path already did: a value
        // can never be read as a flag, and the mode is always the first argument anyway
        if let Some(i) = image.filter(|i| crate::arm::image_ok(i)) {
            cmdline.push_str(&format!(" \"--client-image={i}\""));
        }
        if let Some(n) = nonce.filter(|n| crate::arm::nonce_ok(n)) {
            cmdline.push_str(&format!(" --nonce={n}"));
        }
        let mut cmd = wide(&cmdline);
        let mut desktop = wide("winsta0\\default");
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(
            Some(dup.0),
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env),
            PCWSTR::null(),
            &si,
            &mut pi,
        );
        let _ = DestroyEnvironmentBlock(env);
        r.map_err(|e| io::Error::other(e.to_string()))?;
        let _ = CloseHandle(pi.hThread);
        CHILD_PID.store(pi.dwProcessId, Ordering::SeqCst);
        Ok(Child { h: Handle(pi.hProcess), session, started: Instant::now(), until_ms, stop_ev })
    }
}

/* ------------------------------------------------------------------ SAS pipe */

fn sas_pipe_thread(name: &str) {
    let Ok(pipe) = crate::pipe::ServerPipe::create(name, SERVICE_PIPE_SDDL) else {
        return; // name taken or DACL failed: no Ctrl+Alt+Del, everything else keeps working
    };
    let mut last: Option<u64> = None;
    loop {
        if pipe.connect_signal(None, None).is_err() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let mut pid = 0u32;
        let known = unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid).is_ok() } && pid != 0 && pid == CHILD_PID.load(Ordering::SeqCst);
        let mut b = [0u8; 1];
        let got = pipe.read_exact_timeout(&mut b, 2000).is_ok();
        let reply = if !known || !got {
            ctl::SasReply::Denied
        } else {
            ctl::handle_sas_request(&sas::RealSas, b[0], &mut last, now_ms(), SAS_MIN_GAP_MS)
        };
        let _ = pipe.write_all(&[reply.byte()], 1000);
        std::thread::sleep(Duration::from_millis(30)); // let the peer read before the pipe is reset
        pipe.disconnect();
    }
}

/* ------------------------------------------------------------------ control pipes */

fn line_pipe_thread(name: &str, sddl: &'static str, kind: PipeKind) {
    let Ok(pipe) = crate::pipe::ServerPipe::create(name, sddl) else {
        return; // name squatted: the feature is simply unavailable
    };
    loop {
        if pipe.connect_signal(None, None).is_err() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let resp = handle_line_client(&pipe, kind);
        let _ = pipe.write_all(&ctl::encode_line(&resp), 1000);
        std::thread::sleep(Duration::from_millis(30));
        pipe.disconnect();
    }
}

fn handle_line_client(pipe: &crate::pipe::ServerPipe, kind: PipeKind) -> ctl::CtlResp {
    // read the request line first: the kernel only lets us impersonate a client after a read
    let end = Instant::now() + Duration::from_millis(2000);
    let mut line: Vec<u8> = Vec::new();
    loop {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        if left == 0 {
            return ctl::CtlResp::error("timeout");
        }
        let mut b = [0u8; 256];
        match pipe.read_some_timeout(&mut b, left) {
            Ok(n) => line.extend_from_slice(&b[..n]),
            Err(_) => return ctl::CtlResp::error("read"),
        }
        if line.len() > ctl::MAX_CTL_LINE {
            return ctl::CtlResp::error("bad_request");
        }
        if let Some(i) = line.iter().position(|&x| x == b'\n') {
            line.truncate(i);
            break;
        }
    }
    let id = match pipe_client_identity(pipe.raw()) {
        Ok(i) => i,
        Err(_) => return ctl::CtlResp::error("identity"),
    };
    let req = match ctl::parse_req(&line) {
        Ok(r) => r,
        Err(c) => return ctl::CtlResp::error(c),
    };
    if RESTARTING.load(Ordering::SeqCst) {
        return ctl::CtlResp::error("restarting");
    }
    if let ctl::CtlReq::Upgrade { exe } = &req {
        return handle_upgrade(pipe, kind, id.elevated_admin, exe);
    }
    let caller = Caller { kind, elevated_admin: id.elevated_admin, session: id.session };
    let x = Ctx { now_ms: now_ms(), unix_s: state::now_unix(), console: console_session(), unattended_enabled: UNATTENDED.load(Ordering::SeqCst), sas_ready: sas::sas_ready(), pkg_ts: state::read_pkg_ts() };
    let (resp, changed) = {
        let mut a = ARM.lock().unwrap();
        ctl::dispatch(&mut a, &req, &caller, &x)
    };
    if changed {
        publish_status();
        wake();
    }
    resp
}

/* ------------------------------------------------------------------ self-upgrade (no UAC) */

/// `{"op":"upgrade","exe":"<path>"}`: replace the installed helper by a newer, release-signed one, without a UAC prompt.
/// Order matters: who asks / not while armed -> path shape -> read both files with the CALLER's rights, once, into memory ->
/// signature + name -> strictly newer than the installed one -> write exactly those bytes -> record the signing time -> restart.
fn handle_upgrade(pipe: &crate::pipe::ServerPipe, kind: PipeKind, elevated_admin: bool, exe_path: &str) -> ctl::CtlResp {
    use crate::shared::upgrade::{self, MAX_EXE, MAX_SIG};
    // the arming lock is held for the whole job: nobody can arm while the files are being replaced
    let Ok(arm) = ARM.lock() else { return ctl::CtlResp::error("internal") };
    if let Err(c) = upgrade::gate(kind, elevated_admin, UNATTENDED.load(Ordering::SeqCst), arm.armed(now_ms()).is_some()) {
        return ctl::CtlResp::error(c);
    }
    let Ok(me) = std::env::current_exe().map_err(|e| e.to_string()).and_then(|p| trust::verify_trusted_location(&p)) else {
        return ctl::CtlResp::error("untrusted_install");
    };
    if !upgrade::exe_path_ok(exe_path, &me.to_string_lossy()) {
        return ctl::CtlResp::error("bad_path");
    }
    let p = std::path::Path::new(exe_path);
    let mut sigp = p.as_os_str().to_owned();
    sigp.push(".sig");
    let Ok(bytes) = crate::winutil::read_file_as_pipe_client(pipe.raw(), p, MAX_EXE) else { return ctl::CtlResp::error("read_exe") };
    let Ok(sig) = crate::winutil::read_file_as_pipe_client(pipe.raw(), std::path::Path::new(&sigp), MAX_SIG) else {
        return ctl::CtlResp::error(upgrade::UpgradeError::NoSignature.code());
    };
    let Ok(sig) = String::from_utf8(sig) else { return ctl::CtlResp::error(upgrade::UpgradeError::Bad.code()) };
    let ts = match upgrade::verify_for_service(&bytes, &sig) {
        Ok(v) => v.timestamp,
        Err(e) => return ctl::CtlResp::error(e.code()),
    };
    if !upgrade::is_newer(state::read_pkg_ts(), ts) {
        return ctl::CtlResp::error("not_newer");
    }
    let (Some(dir), Some(name)) = (me.parent(), me.file_name().and_then(|n| n.to_str())) else { return ctl::CtlResp::error("internal") };
    if upgrade::swap_in(dir, name, &bytes).is_err() {
        return ctl::CtlResp::error("swap_failed");
    }
    // the file that now sits there must still be admin-only; if not, put the old one back
    if trust::verify_trusted_location(&me).is_err() {
        upgrade::undo_swap(dir, name);
        return ctl::CtlResp::error("untrusted_install");
    }
    if state::write_pkg_ts(ts).is_err() {
        // without the record the next check would offer the same file again; the new file is already in place, so go on
    }
    RESTARTING.store(true, Ordering::SeqCst);
    // leave WITHOUT reporting STOPPED: the SCM sees the process vanish and its failure actions (restart after 5 s, set up at install)
    // start the new exe. After the answer had time to reach the caller.
    std::thread::Builder::new()
        .name("zakilink-restart".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_millis(700));
            std::process::exit(1);
        })
        .ok();
    let mut r = ctl::CtlResp::default();
    r.ok = true;
    r.pkg_ts = ts;
    r
}
