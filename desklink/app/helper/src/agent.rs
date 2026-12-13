//! The session agent: runs as SYSTEM inside the active console session (launched by the service ONLY
//! while an administrator has armed it), owns the app-facing named pipe, and does the actual work on
//! the secure desktop.
//!
//! Service mode (`one_shot`): the pipe serves one client at a time, only a client of the same session
//! (and, best effort, the app image recorded at arm time); when that client's session ends the agent
//! exits (`EXIT_CLIENT_LEFT`, which disarms the service), and it also exits when the arming window
//! runs out or the service signals stop. Held input is always released on the way out.
//!
//! States (per connected app):
//!   Idle      capture not enabled: nothing polls, no DIB, no desktop handle.
//!   Watching  armed, input desktop == "Default": wakes every 250 ms to compare the desktop name.
//!   Secure    input desktop != "Default": captures the primary monitor and injects input.
//!
//! Threads per connection: the connection thread (reader: parses frames through `Gate`), a worker
//! (the only thread that ever calls SetThreadDesktop / captures / injects) and a 1 s watchdog that
//! tears everything down when the app's lease expires, so a hung app can never wedge the agent.
//! Every loop is wrapped in `catch_unwind`.

use crate::gdi::{self, Capture, Desktop};
use crate::inject::{Counters, Injector};
use crate::pipe::ServerPipe;
use crate::sas;
use crate::shared::input_event::InputEvent;
use crate::shared::client::process_image_path;
use crate::shared::ctl::SasReply;
use crate::shared::paths::same_path;
use crate::shared::proto::{self, Action, Cfg, Gate, HelperMsg, KIND_CTRL};
use crate::winutil::{now_ms, own_session, process_session};
use std::path::PathBuf;
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use crate::winutil::StopSignal;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A connection that is not armed and sends nothing for this long is dropped (it holds the only pipe instance).
const IDLE_DROP_MS: u64 = 10_000;
const WRITE_TIMEOUT_MS: u32 = 5_000;
const DESK_POLL: Duration = Duration::from_millis(250);
/// Heartbeat while capture is enabled (the app treats ~5 s of silence as a dead helper).
const ALIVE_EVERY: Duration = Duration::from_millis(2000);

pub struct ServerCfg {
    pub pipe_name: String,
    pub sddl: String,
    /// false = count/log input instead of calling SendInput (`--no-inject`, tests)
    pub inject: bool,
    /// pretend the desktop is never "Default" (dev: capture the real, current desktop)
    pub force_secure: bool,
    pub sas_pipe: String,
    /// the service's image (the SAS pipe must be served by it); None in dev/tests
    pub server_exe: Option<PathBuf>,
    /// service mode: exit after the first client session ends
    pub one_shot: bool,
    /// service mode: the client must be in this agent's session
    pub verify_client: bool,
    /// best-effort: the client's image must be this path (the app that asked for the arming)
    pub client_image: Option<String>,
    /// the bridge agent (8-3d): the only client is this process (the service that started us)
    pub client_pid: Option<u32>,
    /// the arming window: the agent stops serving when it runs out
    pub expires: Option<Duration>,
    /// the secret every Hello must carry (given by the app that asked for the arming); None = not required
    pub nonce: Option<String>,
    /// service mode: if no verified client has connected within this long, the agent leaves (and the
    /// service disarms): one consent cannot leave a window open for a process that never shows up
    pub first_client_within: Option<Duration>,
    /// print `[dev] ...` lines to stderr for every input event / SAS request
    pub log_events: bool,
    pub counters: Arc<Counters>,
}

/// SDDL for dev/test pipes: the current user only.
pub fn dev_sddl(sid: &str) -> io::Result<String> {
    if !proto::validate_sid(sid) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad sid"));
    }
    Ok(format!("D:P(A;;GRGW;;;{sid}){}", proto::PIPE_LABEL_SACL))
}

/// Why `serve_ext` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeEnd {
    /// `stop` was set (the service asked us to leave)
    Stopped,
    /// one_shot: the (verified) client's session ended
    ClientLeft,
    /// the arming window ran out
    Expired,
    /// one_shot: nobody (verified) connected in time
    NoClient,
}

/// Serve the pipe until `stop` is set. Fails right away if the pipe name is already taken.
pub fn serve(cfg: &ServerCfg, stop: &StopSignal) -> io::Result<()> {
    serve_ext(cfg, stop).map(|_| ())
}

fn client_ok(pipe: &ServerPipe, cfg: &ServerCfg) -> bool {
    if !cfg.verify_client && cfg.client_image.is_none() && cfg.client_pid.is_none() {
        return true;
    }
    let mut pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid) }.is_err() || pid == 0 {
        return false;
    }
    if !crate::shared::bridge::bridge_client_ok(cfg.client_pid, pid) {
        return false;
    }
    if cfg.verify_client && (process_session(pid).is_none() || process_session(pid) != own_session()) {
        return false;
    }
    if let Some(img) = &cfg.client_image {
        match process_image_path(pid) {
            Some(actual) if same_path(&actual, img) => {}
            _ => return false,
        }
    }
    true
}

pub fn serve_ext(cfg: &ServerCfg, stop: &StopSignal) -> io::Result<ServeEnd> {
    let pipe = ServerPipe::create(&cfg.pipe_name, &cfg.sddl)?;
    let deadline = cfg.expires.map(|d| Instant::now() + d);
    let first_deadline = cfg.first_client_within.map(|d| Instant::now() + d);
    loop {
        if stop.is_set() {
            return Ok(ServeEnd::Stopped);
        }
        let now = Instant::now();
        if deadline.map(|d| now >= d).unwrap_or(false) {
            return Ok(ServeEnd::Expired);
        }
        if first_deadline.map(|d| now >= d).unwrap_or(false) {
            return Ok(ServeEnd::NoClient);
        }
        // sleeps on the connect + stop events; wakes only for a client, a stop, or the nearer deadline
        let wake_at = match (deadline, first_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match pipe.connect_signal(Some(stop), wake_at) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue, // stop / deadline: decided at the top
            Err(_) => {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        }
        if !client_ok(&pipe, cfg) {
            // not the app we were armed for (another session, or another program): say so and move on.
            // It does not count as a session, so it cannot end the arming.
            let _ = send_msg(&pipe, &HelperMsg::Err { code: "client_rejected".into() });
            std::thread::sleep(Duration::from_millis(60));
            pipe.disconnect();
            continue;
        }
        let rejected = AtomicBool::new(false);
        if catch_unwind(AssertUnwindSafe(|| serve_conn(&pipe, cfg, stop, deadline, &rejected))).is_err() {
            eprintln!("zakilink-helper: connection handler panicked; restarting");
        }
        // DisconnectNamedPipe discards unread data: give the peer a moment to read a final Err message
        std::thread::sleep(Duration::from_millis(60));
        pipe.disconnect();
        if rejected.load(Ordering::SeqCst) {
            continue; // wrong nonce: not a session, cannot end the arming (and does not extend the first-client wait)
        }
        if cfg.one_shot {
            return Ok(if stop.is_set() {
                ServeEnd::Stopped
            } else if deadline.map(|d| Instant::now() >= d).unwrap_or(false) {
                ServeEnd::Expired
            } else {
                ServeEnd::ClientLeft
            });
        }
    }
}

enum Cmd {
    Arm(Cfg),
    Disarm,
    Refresh,
    Release,
    Input(InputEvent),
}

fn send_msg(pipe: &ServerPipe, m: &HelperMsg) -> io::Result<()> {
    let frame = proto::encode_helper(m).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    pipe.write_all(&frame, WRITE_TIMEOUT_MS)
}

fn serve_conn(pipe: &ServerPipe, cfg: &ServerCfg, stop: &StopSignal, deadline: Option<Instant>, rejected: &AtomicBool) {
    let dead = AtomicBool::new(false);
    let gate = Mutex::new(Gate::with_nonce(now_ms(), cfg.nonce.clone()));
    let (tx, rx) = sync_channel::<Cmd>(256);
    let (dead, gate) = (&dead, &gate);
    std::thread::scope(|sc| {
        let wd = sc.spawn(move || watchdog(pipe, gate, dead, stop, deadline));
        sc.spawn(move || worker_main(pipe, cfg, dead, rx));
        match catch_unwind(AssertUnwindSafe(|| reader(pipe, cfg, gate, dead, &tx))) {
            Ok(Err("bad_nonce")) => rejected.store(true, Ordering::SeqCst),
            Ok(_) => {}
            Err(_) => eprintln!("zakilink-helper: reader panicked"),
        }
        dead.store(true, Ordering::SeqCst);
        drop(tx);
        pipe.cancel_all(); // a worker blocked in WriteFile must give up now
        wd.thread().unpark();
    });
}

fn watchdog(pipe: &ServerPipe, gate: &Mutex<Gate>, dead: &AtomicBool, stop: &StopSignal, deadline: Option<Instant>) {
    while !dead.load(Ordering::SeqCst) {
        std::thread::park_timeout(Duration::from_millis(1000));
        if dead.load(Ordering::SeqCst) {
            break;
        }
        let now = now_ms();
        let (expired, idle) = {
            let mut g = gate.lock().unwrap();
            (g.tick(now), g.idle_too_long(now, IDLE_DROP_MS))
        };
        let window_over = deadline.map(|d| Instant::now() >= d).unwrap_or(false);
        if expired || idle || window_over || stop.is_set() {
            dead.store(true, Ordering::SeqCst);
            pipe.cancel_all();
            pipe.disconnect();
            break;
        }
    }
}

fn reader(pipe: &ServerPipe, cfg: &ServerCfg, gate: &Mutex<Gate>, dead: &AtomicBool, tx: &SyncSender<Cmd>) -> Result<(), &'static str> {
    reader_loop(pipe, cfg, gate, dead, tx)
}

fn reader_loop(pipe: &ServerPipe, cfg: &ServerCfg, gate: &Mutex<Gate>, dead: &AtomicBool, tx: &SyncSender<Cmd>) -> Result<(), &'static str> {
    loop {
        let mut hdr = [0u8; proto::HEADER_LEN];
        pipe.read_exact(&mut hdr).map_err(|_| "read")?;
        if dead.load(Ordering::SeqCst) {
            return Err("dead");
        }
        // length checked against the cap BEFORE the buffer exists
        let (kind, len) = proto::parse_header(&hdr).map_err(|_| "bad_frame")?;
        if kind != KIND_CTRL {
            let _ = send_msg(pipe, &HelperMsg::Err { code: "bad_kind".into() });
            return Err("bad_kind");
        }
        let mut payload = vec![0u8; len];
        pipe.read_exact(&mut payload).map_err(|_| "read")?;
        let msg = match proto::decode_app(&payload) {
            Ok(m) => m,
            Err(_) => {
                let _ = send_msg(pipe, &HelperMsg::Err { code: "bad_message".into() });
                return Err("bad_message");
            }
        };
        let now = now_ms();
        let (expired, action) = {
            let mut g = gate.lock().unwrap();
            if g.tick(now) { (true, Action::Nothing) } else { (false, g.on_msg(now, msg)) }
        };
        if expired {
            return Err("lease");
        }
        // truthful: ask the service whether a Ctrl+Alt+Del request would work right now (policy + sas.dll)
        let hello_ack = || HelperMsg::HelloAck {
            proto: proto::PROTO,
            ver: crate::VERSION.to_string(),
            sas_ready: matches!(sas::query_via_service(&cfg.sas_pipe, cfg.server_exe.as_deref()), Ok(SasReply::Sent)),
        };
        match action {
            Action::Ack => send_msg(pipe, &hello_ack()).map_err(|_| "write")?,
            Action::AckMismatch => {
                let _ = send_msg(pipe, &hello_ack());
                return Err("proto");
            }
            Action::Arm(c) => tx.send(Cmd::Arm(c)).map_err(|_| "worker")?,
            Action::Disarm => tx.send(Cmd::Disarm).map_err(|_| "worker")?,
            Action::Refresh => tx.send(Cmd::Refresh).map_err(|_| "worker")?,
            Action::Release => tx.send(Cmd::Release).map_err(|_| "worker")?,
            Action::Inject(ev) => {
                let _ = tx.try_send(Cmd::Input(ev)); // a full queue drops input rather than blocking the reader
            }
            Action::Sas => {
                cfg.counters.sas.fetch_add(1, Ordering::SeqCst);
                if cfg.log_events {
                    eprintln!("[dev] sas");
                }
                // the real outcome, never a guess: the service answers after it checked the policy and called SendSAS
                let (ok, code) = match sas::request_via_service(&cfg.sas_pipe, cfg.server_exe.as_deref()) {
                    Ok(SasReply::Sent) => (true, SasReply::Sent.code()),
                    Ok(r) => (false, r.code()),
                    Err(_) => (false, "service"),
                };
                send_msg(pipe, &HelperMsg::Sas { ok, code: code.into() }).map_err(|_| "write")?;
            }
            Action::Nothing | Action::Ignored => {}
            Action::Violation(code) => {
                let _ = send_msg(pipe, &HelperMsg::Err { code: code.into() });
                return Err(code);
            }
        }
    }
}

/* ------------------------------------------------------------------ worker */

/// State that must survive a worker restart after a panic.
struct Persist {
    armed: bool,
    cfg: Cfg,
    injector: Injector,
}

fn worker_main(pipe: &ServerPipe, cfg: &ServerCfg, dead: &AtomicBool, rx: Receiver<Cmd>) {
    let mut p = Persist {
        armed: false,
        cfg: Cfg::default(),
        injector: Injector::new(cfg.inject, cfg.log_events, cfg.counters.clone()),
    };
    loop {
        let r = catch_unwind(AssertUnwindSafe(|| Worker::new(pipe, cfg, dead, &mut p).run(&rx)));
        match r {
            Ok(()) => break,
            Err(_) => {
                eprintln!("zakilink-helper: worker panicked; restarting");
                if dead.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    p.injector.release_all();
}

struct Worker<'a> {
    pipe: &'a ServerPipe,
    cfg: &'a ServerCfg,
    dead: &'a AtomicBool,
    p: &'a mut Persist,
    orig: Option<windows::Win32::System::StationsAndDesktops::HDESK>,
    cur: Option<Desktop>,
    cap: Option<Capture>,
    secure: bool,
    reported: Option<bool>,
    hashes: Vec<u64>,
    scratch_hashes: Vec<u64>,
    prev_dims: (i32, i32),
    scaled: Vec<u8>,
    out: Vec<u8>,
    force: bool,
    idle_streak: u32,
    next_poll: Instant,
    next_frame: Instant,
    next_alive: Instant,
    /// 0 = as configured; 1..=3 = progressively smaller/lower quality after a frame was too big
    degrade: u8,
}

impl<'a> Worker<'a> {
    fn new(pipe: &'a ServerPipe, cfg: &'a ServerCfg, dead: &'a AtomicBool, p: &'a mut Persist) -> Self {
        let now = Instant::now();
        Worker {
            pipe,
            cfg,
            dead,
            p,
            orig: gdi::thread_original_desktop(),
            cur: None,
            cap: None,
            secure: false,
            reported: None,
            hashes: Vec::new(),
            scratch_hashes: Vec::new(),
            prev_dims: (0, 0),
            scaled: Vec::new(),
            out: Vec::new(),
            force: true,
            idle_streak: 0,
            next_poll: now,
            next_frame: now,
            next_alive: now,
            degrade: 0,
        }
    }

    fn run(&mut self, rx: &Receiver<Cmd>) {
        loop {
            if self.dead.load(Ordering::SeqCst) {
                break;
            }
            let wake = if !self.p.armed {
                // idle: nothing to poll. A command or the end of the connection wakes us at once.
                Duration::from_secs(30)
            } else {
                let t = if self.secure { self.next_poll.min(self.next_frame) } else { self.next_poll };
                t.min(self.next_alive).saturating_duration_since(Instant::now())
            };
            match rx.recv_timeout(wake) {
                Ok(c) => self.handle(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            for _ in 0..64 {
                match rx.try_recv() {
                    Ok(c) => self.handle(c),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if !self.p.armed {
                continue;
            }
            let now = Instant::now();
            if now >= self.next_poll {
                self.poll_desktop();
                self.next_poll = Instant::now() + DESK_POLL;
            }
            if self.secure && Instant::now() >= self.next_frame {
                self.frame();
            }
            if Instant::now() >= self.next_alive {
                // a static lock screen sends no frames: this tells the app the helper is alive
                if send_msg(self.pipe, &HelperMsg::Alive).is_err() {
                    self.fail_conn();
                }
                self.next_alive = Instant::now() + ALIVE_EVERY;
            }
        }
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Arm(cfg) => {
                if !self.p.armed {
                    self.p.armed = true;
                    self.reported = None;
                    self.next_poll = Instant::now();
                    self.next_alive = Instant::now();
                }
                if self.p.cfg != cfg {
                    self.degrade = 0; // new settings: try them as asked again
                }
                self.p.cfg = cfg;
                self.force = true;
            }
            Cmd::Disarm => {
                self.p.armed = false;
                self.go_idle();
            }
            Cmd::Refresh => self.force = true,
            Cmd::Release => self.p.injector.release_all(),
            Cmd::Input(ev) => {
                // input only ever goes to the secure desktop; the app uses its own SendInput otherwise
                if self.p.armed && self.secure {
                    self.p.injector.apply(ev);
                }
            }
        }
    }

    fn fail_conn(&self) {
        self.dead.store(true, Ordering::SeqCst);
        self.pipe.cancel_all();
    }

    fn send_desk(&self, secure: bool) {
        if send_msg(self.pipe, &HelperMsg::Desk { secure }).is_err() {
            self.fail_conn();
        }
    }

    fn leave_desktop(&mut self) {
        if let Some(d) = self.cur.take() {
            if let Some(o) = self.orig {
                let _ = gdi::set_thread_desktop(o);
            }
            drop(d); // CloseDesktop
        }
    }

    /// Release everything held: handles, DIB, buffers.
    fn go_idle(&mut self) {
        self.p.injector.release_all();
        self.leave_desktop();
        self.cap = None;
        self.secure = false;
        self.reported = None;
        self.hashes = Vec::new();
        self.scratch_hashes = Vec::new();
        self.scaled = Vec::new();
        self.out = Vec::new();
        self.prev_dims = (0, 0);
        self.idle_streak = 0;
    }

    fn poll_desktop(&mut self) {
        let Some(d) = gdi::open_input_desktop() else { return }; // mid-switch: keep the previous state
        let want = self.cfg.force_secure || !gdi::is_default_name(&d.name);
        if want {
            let changed = self.cur.as_ref().map(|c| c.name != d.name).unwrap_or(true);
            if changed {
                if gdi::set_thread_desktop(d.h).is_err() {
                    return;
                }
                self.p.injector.release_all(); // whatever was held belonged to the previous desktop
                let old = self.cur.replace(d);
                drop(old);
                self.hashes.clear();
                self.force = true;
            }
        } else {
            drop(d);
            if self.cur.is_some() || self.cap.is_some() {
                self.p.injector.release_all();
                self.leave_desktop();
                self.cap = None; // the DIB is only held while the secure desktop is up
                self.scaled = Vec::new();
                self.out = Vec::new();
                self.hashes = Vec::new();
                self.scratch_hashes = Vec::new();
            }
        }
        self.secure = want;
        if self.reported != Some(want) {
            self.reported = Some(want);
            self.send_desk(want);
        }
    }

    fn frame(&mut self) {
        let started = Instant::now();
        let cfg = self.p.cfg;
        let budget = Duration::from_millis(1000 / cfg.fps.max(1) as u64);
        let (w, h) = gdi::primary_size();
        if w <= 0 || h <= 0 {
            self.next_frame = started + Duration::from_millis(250);
            return;
        }
        if self.cap.as_ref().map(|c| (c.w, c.h)) != Some((w, h)) {
            self.cap = Capture::new(w, h).ok();
            self.hashes.clear();
        }
        let Some(cap) = self.cap.as_mut() else {
            self.next_frame = started + Duration::from_millis(500);
            return;
        };
        if cap.grab().is_err() {
            // the desktop is probably mid-switch; the next poll re-attaches
            self.next_frame = started + Duration::from_millis(250);
            return;
        }
        let raw = cap.pixels();
        let mut hs = std::mem::take(&mut self.scratch_hashes);
        hs.clear();
        gdi::hash_blocks(raw, w as u32, &mut hs);
        let force = std::mem::take(&mut self.force);
        let changed = force || self.prev_dims != (w, h) || self.hashes != hs;
        let mut sent_ok = true;
        if changed {
            self.idle_streak = 0;
            // encode (stepping quality/size down if the frame is over the cap) and send; the new
            // picture's hashes are only committed AFTER it was really sent, so a failed or oversized
            // frame is retried instead of being silently lost
            match self.encode_and_send(w, h, cfg) {
                Sent::Ok => {
                    std::mem::swap(&mut self.hashes, &mut hs);
                    self.prev_dims = (w, h);
                }
                Sent::Failed => {
                    sent_ok = false;
                    self.force = true; // try again on the next round
                }
                Sent::Dead => {
                    self.fail_conn();
                    sent_ok = false;
                }
            }
        } else {
            self.idle_streak = self.idle_streak.saturating_add(1);
        }
        self.scratch_hashes = hs;
        let mut b = budget;
        if self.idle_streak > 30 {
            b = b.max(Duration::from_millis(100));
        }
        if !sent_ok {
            b = b.max(Duration::from_millis(250)); // do not spin on a persistent encode failure
        }
        self.next_frame = started + b;
    }

    fn encode_and_send(&mut self, w: i32, h: i32, cfg: Cfg) -> Sent {
        // the capture's pixels are re-read here (the borrow of `self.cap` ended with `frame`'s scope above)
        let Some(cap) = self.cap.as_ref() else { return Sent::Failed };
        let raw = cap.pixels();
        let mut level = self.degrade;
        loop {
            let c = degrade(cfg, level);
            let (ow, oh) = gdi::scaled_size(w as u32, h as u32, c.scale_pct);
            let data: &[u8] = if (ow, oh) == (w as u32, h as u32) {
                raw
            } else {
                gdi::downscale(raw, w as u32, h as u32, ow, oh, &mut self.scaled);
                &self.scaled
            };
            self.out.clear();
            self.out.extend_from_slice(&[0u8; proto::HEADER_LEN]);
            let mut enc = Encoder::new(&mut self.out, c.quality);
            enc.set_sampling_factor(SamplingFactor::R_4_2_0);
            if enc.encode(data, ow as u16, oh as u16, ColorType::Bgra).is_err() {
                return Sent::Failed;
            }
            match proto::seal_jpeg_frame(&mut self.out) {
                Ok(()) => {
                    self.degrade = level;
                    return if self.pipe.write_all(&self.out, WRITE_TIMEOUT_MS).is_ok() { Sent::Ok } else { Sent::Dead };
                }
                Err(proto::ProtoError::TooLarge) if level < MAX_DEGRADE => level += 1,
                Err(_) => return Sent::Failed,
            }
        }
    }
}

enum Sent {
    Ok,
    /// could not produce a frame this time; retry
    Failed,
    /// the pipe is gone
    Dead,
}

/// Highest degrade level (see `degrade`).
const MAX_DEGRADE: u8 = 3;

/// The settings actually used at degrade `level` (0 = exactly as asked). Each step lowers quality and
/// size, so a frame that was over the 4 MiB cap eventually fits (a 4K lock screen at quality 95 can).
pub fn degrade(cfg: Cfg, level: u8) -> Cfg {
    let (dq, scale_pct) = match level {
        0 => (0u8, cfg.scale_pct as u32),
        1 => (15, cfg.scale_pct as u32),
        2 => (30, cfg.scale_pct as u32 * 3 / 4),
        _ => (45, cfg.scale_pct as u32 / 2),
    };
    Cfg { fps: cfg.fps, quality: cfg.quality.saturating_sub(dq).max(10), scale_pct: scale_pct.clamp(25, 100) as u8 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degrade_steps_down_and_never_below_the_floor() {
        let c = Cfg { fps: 15, quality: 95, scale_pct: 100 };
        assert_eq!(degrade(c, 0), c);
        let mut prev = (c.quality, c.scale_pct);
        for l in 1..=MAX_DEGRADE {
            let d = degrade(c, l);
            assert!(d.quality <= prev.0 && d.scale_pct <= prev.1 && (d.quality < prev.0 || d.scale_pct < prev.1), "level {l} must be smaller");
            assert!(d.quality >= 10 && d.scale_pct >= 25);
            prev = (d.quality, d.scale_pct);
        }
        let low = Cfg { fps: 5, quality: 12, scale_pct: 30 };
        let d = degrade(low, MAX_DEGRADE);
        assert_eq!((d.quality, d.scale_pct), (10, 25));
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        self.p.injector.release_all();
        self.leave_desktop();
    }
}
