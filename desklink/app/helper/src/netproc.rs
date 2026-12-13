//! Service side of the pre-login host (8-3b). The service itself has NO network code: the relay link lives in a separate process
//! (`zakilink-net.exe`, beside this exe in `Program Files\Zaki Link Helper`) which the service starts as **LocalService** (the account of
//! the lowest-privilege built-in service identity: no Administrators / SYSTEM group, no network credentials of its own beyond the machine's),
//! inside a job object (it dies with the service, and it cannot start further processes).
//!
//! The two talk over ONE named pipe (`<service>-net`, DACL = SYSTEM + LocalService only, first instance, no remote clients). The connecting
//! process id must be the child the service just started; the first thing sent is the one `start` message (relay address, id, key, password
//! come from the machine-wide store, never from a command line or an environment variable); from then on the net process may only send
//! `netproto::NetMsg` lines (status / accepted / ended): anything else gets it killed. It can ask the service for nothing.
//!
//! Started only if the administrator chose service mode AND the separate pre-login switch AND the credentials are stored
//! (`netproto::should_run`, decided when the service starts). Nothing writes those yet (8-3c), so today this never runs.

use crate::shared::bridge::{Act, Bridge};
use crate::shared::netproto::{self, NetMsg, NetState, SvcMsg};
use crate::shared::proto::NET_PIPE_SDDL;
use crate::winutil::{wide, Handle};
use crate::{state, trust};
use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{LogonUserW, LOGON32_LOGON_SERVICE, LOGON32_PROVIDER_DEFAULT};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION,
    STARTUPINFOW,
};

pub const NET_EXE: &str = "zakilink-net.exe";

static NET_STATE: AtomicU8 = AtomicU8::new(0);
const NAMES: [&str; 6] = ["off", "connecting", "online", "refused", "offline", "yielded"];
const YIELDED: u8 = 5;
/// The relay told the net process that the person's own app took the id over: it stepped aside and stays away until a session ends.
static YIELD: AtomicBool = AtomicBool::new(false);

/// A user session ended (sign-out): the app that held the id is gone, the net process may come back.
pub fn session_ended() {
    YIELD.store(false, Ordering::SeqCst);
}

fn set_state(i: u8) {
    // the supervisor sleeps until something happens: a change here must wake it so the status file shows it
    if netproto::net_change_wakes(NET_STATE.swap(i, Ordering::SeqCst), i) {
        crate::service::wake();
    }
}

pub fn state_name() -> &'static str {
    NAMES[(NET_STATE.load(Ordering::SeqCst) as usize).min(NAMES.len() - 1)]
}

fn state_index(s: NetState) -> u8 {
    match s {
        NetState::Connecting => 1,
        NetState::Online => 2,
        NetState::Refused => 3,
        NetState::Offline => 4,
    }
}

/// Start the supervisor thread (only called when everything was chosen). `stop` is the service's stop event (manual reset).
pub fn start(service_name: &str, service_exe: &Path, stop: HANDLE) {
    let name = service_name.to_string();
    let dir: PathBuf = service_exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let stop = stop.0 as usize;
    let _ = std::thread::Builder::new().name("zakilink-net-supervisor".into()).spawn(move || supervise(&name, &dir, HANDLE(stop as *mut c_void)));
}

fn stopped(stop: HANDLE) -> bool {
    unsafe { WaitForSingleObject(stop, 0) == WAIT_OBJECT_0 }
}

/// Wait up to `ms` or until stopped (true).
fn wait(stop: HANDLE, ms: u64) -> bool {
    unsafe { WaitForSingleObject(stop, ms.min(u32::MAX as u64 - 1) as u32) == WAIT_OBJECT_0 }
}

fn supervise(name: &str, dir: &Path, stop: HANDLE) {
    let mut failures = 0u32;
    while !stopped(stop) {
        // the person's own app has the id: stay away until somebody signs out (polling one flag once a second, only on a PC that opted in)
        if YIELD.load(Ordering::SeqCst) {
            set_state(YIELDED);
            if wait(stop, 1000) {
                break;
            }
            continue;
        }
        // the credentials are read fresh at every start: they are never kept in memory longer than a run
        let Some(start) = state::read_net_start() else { break };
        let t0 = Instant::now();
        let ok = run_once(name, dir, &start, stop).is_ok();
        set_state(if YIELD.load(Ordering::SeqCst) { YIELDED } else { 0 });
        // a run that lasted a while was a healthy one: the delay starts small again
        if ok && t0.elapsed() > Duration::from_secs(60) {
            failures = 0;
        } else {
            failures = failures.saturating_add(1);
        }
        if wait(stop, netproto::restart_delay_ms(failures)) {
            break;
        }
    }
    set_state(0);
}

fn run_once(name: &str, dir: &Path, start: &netproto::NetStart, stop: HANDLE) -> io::Result<()> {
    // the image is re-verified at every start (admin-only location, real DACL), like the agent's
    let exe = trust::verify_trusted_file(&dir.join(NET_EXE), NET_EXE).map_err(io::Error::other)?;
    let pipe_name = format!("{name}-net");
    let pipe = crate::pipe::ServerPipe::create(&pipe_name, NET_PIPE_SDDL)?;
    let child = spawn_local_service(&exe, &pipe_name)?;
    let result = talk(name, &pipe, &child, start, stop);
    unsafe {
        let _ = TerminateProcess(child.process.0, 1); // our own child (a no-op when it already left); the job also ends with it
    }
    pipe.disconnect();
    result
}

struct NetChild {
    process: Handle,
    pid: u32,
    _job: Handle,
}

fn talk(service_name: &str, pipe: &crate::pipe::ServerPipe, child: &NetChild, start: &netproto::NetStart, stop: HANDLE) -> io::Result<()> {
    // wait for the net process to connect, but not for ever and not past a stop
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if stopped(stop) {
            return Ok(());
        }
        match pipe.connect_signal(None, Some(Instant::now() + Duration::from_millis(500))) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted && Instant::now() < deadline => continue,
            Err(e) => return Err(e),
        }
    }
    // who connected? exactly the process we started, nobody else
    let mut pid = 0u32;
    unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid) }.map_err(|e| io::Error::other(e.to_string()))?;
    if pid != child.pid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the pipe client is not the process we started"));
    }
    pipe.write_all(&netproto::encode_line(&SvcMsg::Start(start.clone())), 2000)?;

    // the bridge: what the viewers the net process accepted may see and do on the sign-in / lock / UAC desktop (shared::bridge decides,
    // bridgerun carries it out in a worker that lives exactly as long as this link)
    let exe = std::env::current_exe().ok();
    let policy = Mutex::new(Bridge::new());
    let (tx, rx) = channel();
    std::thread::scope(|sc| {
        if let Some(exe) = exe.as_deref() {
            let (policy, pipe) = (&policy, pipe);
            sc.spawn(move || crate::bridgerun::worker(service_name, exe, pipe, policy, rx));
        }
        let r = relay_loop(pipe, child, stop, &policy, &tx);
        drop(tx); // the worker stops its agent and leaves
        r
    })
}

fn relay_loop(pipe: &crate::pipe::ServerPipe, child: &NetChild, stop: HANDLE, policy: &Mutex<Bridge>, tx: &std::sync::mpsc::Sender<crate::bridgerun::Cmd>) -> io::Result<()> {
    use crate::bridgerun::Cmd;
    let mut buf: Vec<u8> = Vec::new();
    let mut scanned = 0usize;
    loop {
        if stopped(stop) {
            let _ = pipe.write_all(&netproto::encode_line(&SvcMsg::Stop), 500);
            unsafe {
                let _ = WaitForSingleObject(child.process.0, 3000);
            }
            return Ok(());
        }
        if unsafe { WaitForSingleObject(child.process.0, 0) } == WAIT_OBJECT_0 {
            return Ok(()); // it left by itself (refused, replaced, or a crash): the supervisor decides when to start it again
        }
        let mut tmp = [0u8; 256];
        match pipe.read_some_timeout(&mut tmp, 1000) {
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(e),
        }
        while let Some(i) = buf[scanned..].iter().position(|&b| b == b'\n').map(|i| i + scanned) {
            let line: Vec<u8> = buf.drain(..=i).take(i).collect();
            scanned = 0;
            // only the closed list of messages; anything else and the process is ended
            let m = netproto::parse_net(&line).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the net process spoke out of turn"))?;
            if let NetMsg::Status { state, code } = &m {
                set_state(state_index(*state));
                if netproto::yields_to_app(code.as_deref()) {
                    // the person's own app took the id over: stay away until somebody signs out (it would be taken back and forth otherwise)
                    YIELD.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                continue;
            }
            let acts = match policy.lock() {
                Ok(mut p) => p.on_net(crate::winutil::now_ms(), &m),
                Err(_) => return Err(io::Error::other("policy")),
            };
            for a in acts {
                let _ = tx.send(match a {
                    Act::AgentWanted(w) => Cmd::Want(w),
                    Act::Inject(ev) => Cmd::Inject(ev),
                    Act::Refresh => Cmd::Refresh,
                });
            }
        }
        scanned = buf.len();
        if buf.len() > netproto::MAX_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
    }
}

/// `zakilink-net.exe --pipe <name> --service-pid <our pid>` under a LocalService token, in a job that kills it with us and lets it
/// start nothing else.
fn spawn_local_service(exe: &Path, pipe_name: &str) -> io::Result<NetChild> {
    unsafe {
        let user = wide("LocalService");
        let domain = wide("NT AUTHORITY");
        let mut tok = HANDLE::default();
        // LocalService has no password: for a service account the logon type "service" works from SYSTEM without one
        LogonUserW(PCWSTR(user.as_ptr()), PCWSTR(domain.as_ptr()), PCWSTR::null(), LOGON32_LOGON_SERVICE, LOGON32_PROVIDER_DEFAULT, &mut tok)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let tok = Handle(tok);

        let job = CreateJobObjectW(None, PCWSTR::null()).map(Handle).map_err(|e| io::Error::other(e.to_string()))?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, std::mem::size_of_val(&info) as u32)
            .map_err(|e| io::Error::other(e.to_string()))?;

        let mut env: *mut c_void = std::ptr::null_mut();
        CreateEnvironmentBlock(&mut env, Some(tok.0), false).map_err(|e| io::Error::other(e.to_string()))?;
        let mut cmd = wide(&format!("\"{}\" --pipe {pipe_name} --service-pid {}", exe.display(), std::process::id()));
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(
            Some(tok.0),
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            Some(env),
            PCWSTR::null(),
            &si,
            &mut pi,
        );
        let _ = DestroyEnvironmentBlock(env);
        r.map_err(|e| io::Error::other(e.to_string()))?;
        let process = Handle(pi.hProcess);
        // in the job BEFORE it runs a single instruction
        if let Err(e) = AssignProcessToJobObject(job.0, process.0) {
            let _ = TerminateProcess(process.0, 1);
            let _ = CloseHandle(pi.hThread);
            return Err(io::Error::other(e.to_string()));
        }
        ResumeThread(pi.hThread);
        let _ = CloseHandle(pi.hThread);
        Ok(NetChild { process, pid: pi.dwProcessId, _job: job })
    }
}
