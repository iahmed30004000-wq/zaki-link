//! The service's half of the pre-login bridge (8-3d): carries out what `shared::bridge::Bridge` decided. While somebody is accepted it runs
//! ONE bridge agent (this same exe, SYSTEM, in the console session, serving a SYSTEM-only pipe to this process alone), connects to it like
//! the app does, and shuttles: pictures of the non-"Default" desktop (sign-in / lock / UAC) agent -> net process, keyboard + mouse net
//! process -> agent. It holds no network and decides nothing: every rule is in the pure policy.
//!
//! The agent leaves when the last viewer does, when the lease lapses (we beat every `BEAT_MS`), when the 8 h window ends, or with us.

use crate::service::{self, Child};
use crate::shared::bridge::Bridge;
use crate::shared::client::{self, Conn, Incoming, FRAME_PREFIX};
use crate::shared::input_event::InputEvent;
use crate::shared::proto::{Cfg, HelperMsg, BEAT_MS};
use crate::winutil::{console_session, now_ms, random_u64};
use std::io;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub enum Cmd {
    Want(bool),
    Inject(InputEvent),
    Refresh,
}

/// 8 hours, then a new agent (a lapsed window just means one restart).
const WINDOW_SECS: u64 = 8 * 3600;
const START_WAIT: Duration = Duration::from_secs(8);
const RETRY: Duration = Duration::from_secs(3);
/// What the viewer sees: modest and steady (the relay drops what a slow viewer cannot take).
fn capture_cfg() -> Cfg {
    Cfg::clamped(10, 60, 100)
}

struct Running {
    child: Child,
    conn: Conn,
    last_beat: Instant,
}

fn nonce() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

fn start(service_name: &str, exe: &Path) -> io::Result<Running> {
    let session = console_session().ok_or_else(|| io::Error::other("no console session"))?;
    let nonce = nonce();
    let child = service::spawn_bridge_agent(session, service_name, exe, WINDOW_SECS, &nonce)?;
    let pipe = service::bridge_pipe_name(service_name);
    let end = Instant::now() + START_WAIT;
    let conn = loop {
        match client::connect(&pipe, Some(exe)) {
            Ok(c) => break c,
            Err(e) => {
                if child.exited() || Instant::now() >= end {
                    service::stop_proc(child);
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let mut r = Running { child, conn, last_beat: Instant::now() };
    let ok = (|| -> io::Result<()> {
        r.conn.hello_with(Some(&nonce))?;
        // the answer must be a real HelloAck of our protocol; anything else is not our agent
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            match r.conn.recv(Duration::from_millis(200))? {
                Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, .. })) if proto == crate::shared::proto::PROTO => break,
                Some(Incoming::Ctrl(HelperMsg::Err { .. })) => return Err(io::ErrorKind::PermissionDenied.into()),
                _ => {}
            }
            if Instant::now() >= end {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        r.conn.enable(capture_cfg())
    })();
    match ok {
        Ok(()) => Ok(r),
        Err(e) => {
            drop(r.conn);
            service::stop_proc(r.child);
            Err(e)
        }
    }
}

fn stop(r: Running) {
    let mut c = r.conn;
    let _ = c.release(); // held keys / buttons up
    let _ = c.disable();
    drop(c);
    service::stop_proc(r.child);
}

/// Runs until `rx` is closed (the net process link ended). Everything it starts it stops before it returns.
pub fn worker(service_name: &str, exe: &Path, pipe: &crate::pipe::ServerPipe, bridge: &Mutex<Bridge>, rx: Receiver<Cmd>) {
    let mut run: Option<Running> = None;
    let mut want = false;
    let mut retry_at = Instant::now();
    loop {
        // commands first
        loop {
            match rx.try_recv() {
                Ok(Cmd::Want(w)) => {
                    want = w;
                    if !w {
                        if let Some(r) = run.take() {
                            stop(r);
                        }
                    }
                }
                Ok(Cmd::Inject(ev)) => {
                    if let Some(r) = run.as_mut() {
                        if r.conn.input(ev).is_err() {
                            if let Some(r) = run.take() {
                                stop(r);
                            }
                            retry_at = Instant::now() + RETRY;
                        }
                    }
                }
                Ok(Cmd::Refresh) => {
                    if let Some(r) = run.as_mut() {
                        let _ = r.conn.refresh();
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if let Some(r) = run.take() {
                        stop(r);
                    }
                    return;
                }
            }
        }
        if want && run.is_none() && Instant::now() >= retry_at {
            match start(service_name, exe) {
                Ok(r) => run = Some(r),
                Err(_) => retry_at = Instant::now() + RETRY,
            }
        }
        let Some(r) = run.as_mut() else {
            // nothing to carry: sleep until a command arrives (or the retry time)
            match rx.recv_timeout(Duration::from_millis(250)) {
                // while there is no agent, only "do we want one" matters (input and refresh have nobody to go to)
                Ok(Cmd::Want(w)) => want = w,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        };
        let mut lost = r.child.exited();
        if !lost && r.last_beat.elapsed() >= Duration::from_millis(BEAT_MS) {
            lost = r.conn.beat().is_err();
            r.last_beat = Instant::now();
        }
        if !lost {
            match r.conn.recv(Duration::from_millis(10)) {
                Ok(Some(Incoming::Frame(buf))) if buf.len() > FRAME_PREFIX => {
                    let line = bridge.lock().ok().and_then(|mut b| b.frame_line_for_net(now_ms(), &buf[FRAME_PREFIX..]));
                    if let Some(line) = line {
                        // a picture that cannot be written in time is dropped, never queued
                        let _ = pipe.write_all(&line, 1500);
                    }
                }
                Ok(_) => {}
                Err(_) => lost = true,
            }
        }
        if lost {
            if let Some(r) = run.take() {
                stop(r);
            }
            retry_at = Instant::now() + RETRY;
        }
    }
}
