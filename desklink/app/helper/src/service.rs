//! The SYSTEM service. It deliberately has NO user-reachable surface:
//!
//! * it launches/watches ONE child (the session agent) in the active console session, and
//! * it runs a SYSTEM-only pipe whose only message is "S": the agent asking for Ctrl+Alt+Del.
//!   The request is honoured only when the pipe client's PID is exactly the child we spawned,
//!   at most once per 3 s, and it calls SendSAS(FALSE) (which must come from a service).
//!
//! It never reads a path, never runs anything the pipe names, and only ever terminates the child
//! process whose handle it owns. At idle it sleeps in WaitForMultipleObjects (a few MB, no polling).

use crate::sas;
use crate::shared::proto::{validate_sid, SAS_MIN_GAP_MS, SERVICE_PIPE_SDDL};
use crate::winutil::{token_user_sid, wide, Handle};
use std::ffi::c_void;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary, TokenSessionId, SECURITY_ATTRIBUTES,
    TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, SetEvent, TerminateProcess,
    WaitForMultipleObjects, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
};

const SAS_GAP: Duration = Duration::from_millis(SAS_MIN_GAP_MS);

static SERVICE_NAME: OnceLock<String> = OnceLock::new();
static STATUS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STOP_EV: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static WAKE_EV: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// PID of the one child agent we spawned (0 = none). The SAS pipe only trusts this PID.
static CHILD_PID: AtomicU32 = AtomicU32::new(0);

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

fn set_status(state: SERVICE_STATUS_CURRENT_STATE, accepted: u32) {
    let h = STATUS.load(Ordering::SeqCst);
    if h.is_null() {
        return;
    }
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_STOP_PENDING { 5000 } else { 0 },
    };
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(h), &st);
    }
}

unsafe extern "system" fn ctrl_handler(ctrl: u32, event_type: u32, _data: *mut c_void, _ctx: *mut c_void) -> u32 {
    match ctrl {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            set_status(SERVICE_STOP_PENDING, 0);
            let h = STOP_EV.load(Ordering::SeqCst);
            if !h.is_null() {
                let _ = SetEvent(HANDLE(h));
            }
        }
        SERVICE_CONTROL_SESSIONCHANGE => {
            // logon / logoff / console connect-disconnect / remote connect-disconnect / unlock:
            // the supervisor recomputes which session should have an agent
            let _ = event_type;
            let h = WAKE_EV.load(Ordering::SeqCst);
            if !h.is_null() {
                let _ = SetEvent(HANDLE(h));
            }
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
    let (Ok(stop), Ok(wake)) = (crate::winutil::new_event(true), crate::winutil::new_event(false)) else {
        set_status(SERVICE_STOPPED, 0);
        return;
    };
    STOP_EV.store(stop.0 .0, Ordering::SeqCst);
    WAKE_EV.store(wake.0 .0, Ordering::SeqCst);
    set_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SESSIONCHANGE | SERVICE_ACCEPT_SHUTDOWN);

    let pipe_name = format!("{name}-svc");
    std::thread::Builder::new().name("zakilink-sas-pipe".into()).spawn(move || sas_pipe_thread(&pipe_name)).ok();

    supervise(&name, stop.0, wake.0);

    set_status(SERVICE_STOPPED, 0);
    STOP_EV.store(std::ptr::null_mut(), Ordering::SeqCst);
    WAKE_EV.store(std::ptr::null_mut(), Ordering::SeqCst);
}

/* ------------------------------------------------------------------ supervisor */

struct Child {
    h: Handle,
    session: u32,
    started: Instant,
}

fn console_session() -> Option<u32> {
    let id = unsafe { WTSGetActiveConsoleSessionId() };
    // 0xFFFFFFFF: no console session right now; 0: services session
    if id == 0xFFFF_FFFF || id == 0 { None } else { Some(id) }
}

fn kill(c: Child) {
    CHILD_PID.store(0, Ordering::SeqCst);
    unsafe {
        let _ = TerminateProcess(c.h.0, 0); // our own child, through the handle we got from CreateProcess
    }
}

fn supervise(name: &str, stop: HANDLE, wake: HANDLE) {
    let mut child: Option<Child> = None;
    let mut failures = 0u32;
    let mut not_before = Instant::now();
    loop {
        let desired = console_session();
        if let Some(c) = &child {
            if Some(c.session) != desired {
                kill(child.take().unwrap());
            }
        }
        if child.is_none() {
            if let Some(sess) = desired {
                if Instant::now() >= not_before {
                    match spawn_agent(sess, name) {
                        Ok(c) => child = Some(c),
                        Err(_) => {
                            failures += 1;
                            not_before = Instant::now() + backoff(&mut failures);
                        }
                    }
                }
            }
        }

        let mut handles = vec![stop, wake];
        if let Some(c) = &child {
            handles.push(c.h.0);
        }
        // sleep until something happens; only a pending back-off needs a timeout
        let timeout = if child.is_none() && desired.is_some() {
            not_before.saturating_duration_since(Instant::now()).as_millis().min(u32::MAX as u128 - 1) as u32 + 1
        } else {
            INFINITE
        };
        let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        if r == WAIT_TIMEOUT {
            continue;
        }
        let idx = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        match idx {
            0 => break,
            1 => {} // session change: recompute at the top
            2 => {
                // the agent exited
                let c = child.take().unwrap();
                let mut code = 0u32;
                unsafe {
                    let _ = GetExitCodeProcess(c.h.0, &mut code);
                }
                CHILD_PID.store(0, Ordering::SeqCst);
                if c.started.elapsed() > Duration::from_secs(30) {
                    failures = 0; // it ran fine for a while: this is a normal restart
                } else {
                    failures += 1;
                }
                not_before = Instant::now() + backoff(&mut failures);
            }
            _ => std::thread::sleep(Duration::from_secs(1)), // WAIT_FAILED: never spin
        }
    }
    if let Some(c) = child.take() {
        kill(c);
    }
}

/// 5 s, then 15 s, then 60 s; after 5 rapid failures give up for 5 minutes.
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

fn spawn_agent(session: u32, service_name: &str) -> io::Result<Child> {
    unsafe {
        let mut user_tok = HANDLE::default();
        WTSQueryUserToken(session, &mut user_tok).map_err(|e| io::Error::other(e.to_string()))?;
        let user_tok = Handle(user_tok);
        let sid = token_user_sid(user_tok.0)?;
        if !validate_sid(&sid) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected SID"));
        }

        // a copy of OUR (SYSTEM) token, moved into the user's session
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

        let mut env: *mut c_void = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut env, Some(dup.0), false).map_err(|e| io::Error::other(e.to_string()))?;

        let exe = std::env::current_exe()?;
        let cmdline = format!(
            "\"{}\" --session-helper --user-sid {sid} --pipe {} --sas-pipe {service_name}-svc",
            exe.display(),
            crate::DEFAULT_PIPE
        );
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
        Ok(Child { h: Handle(pi.hProcess), session, started: Instant::now() })
    }
}

/* ------------------------------------------------------------------ SAS pipe */

fn sas_pipe_thread(name: &str) {
    let Ok(pipe) = crate::pipe::ServerPipe::create(name, SERVICE_PIPE_SDDL) else {
        return; // name taken or DACL failed: no Ctrl+Alt+Del, everything else keeps working
    };
    let never = AtomicBool::new(false);
    let mut last: Option<Instant> = None;
    loop {
        if pipe.connect(&never).is_err() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let mut pid = 0u32;
        let known = unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid).is_ok() }
            && pid != 0
            && pid == CHILD_PID.load(Ordering::SeqCst);
        if known {
            let mut b = [0u8; 1];
            let got = pipe.read_exact_timeout(&mut b, 2000).is_ok() && b[0] == b'S';
            let gap_ok = last.map(|t| t.elapsed() >= SAS_GAP).unwrap_or(true);
            if got && gap_ok {
                last = Some(Instant::now());
                let _ = sas::send_sas();
            }
        }
        pipe.disconnect();
    }
}
