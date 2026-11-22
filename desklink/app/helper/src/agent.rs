//! The session agent: runs as SYSTEM inside the active console session (launched by the service),
//! owns the app-facing named pipe, and does the actual work on the secure desktop.
//!
//! States (per connected, armed app):
//!   Idle      not armed: nothing polls, no DIB, no desktop handle.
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
use crate::shared::proto::{self, Action, Cfg, Gate, HelperMsg, KIND_CTRL};
use crate::winutil::now_ms;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A connection that is not armed and sends nothing for this long is dropped (it holds the only pipe instance).
const IDLE_DROP_MS: u64 = 10_000;
const WRITE_TIMEOUT_MS: u32 = 5_000;
const DESK_POLL: Duration = Duration::from_millis(250);

pub struct ServerCfg {
    pub pipe_name: String,
    pub sddl: String,
    /// false = count/log input instead of calling SendInput (`--no-inject`, tests)
    pub inject: bool,
    /// pretend the desktop is never "Default" (dev: capture the real, current desktop)
    pub force_secure: bool,
    pub sas_pipe: String,
    pub sas_ready: bool,
    /// print `[dev] ...` lines to stderr for every input event / SAS request
    pub log_events: bool,
    pub counters: Arc<Counters>,
}

/// SDDL for dev/test pipes: the current user only.
pub fn dev_sddl(sid: &str) -> io::Result<String> {
    if !proto::validate_sid(sid) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad sid"));
    }
    Ok(format!("D:P(A;;GRGW;;;{sid})"))
}

/// Serve the pipe until `stop` is set. Fails right away if the pipe name is already taken.
pub fn serve(cfg: &ServerCfg, stop: &AtomicBool) -> io::Result<()> {
    let pipe = ServerPipe::create(&cfg.pipe_name, &cfg.sddl)?;
    while !stop.load(Ordering::SeqCst) {
        match pipe.connect(stop) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        }
        if catch_unwind(AssertUnwindSafe(|| serve_conn(&pipe, cfg, stop))).is_err() {
            eprintln!("zakilink-helper: connection handler panicked; restarting");
        }
        // DisconnectNamedPipe discards unread data: give the peer a moment to read a final Err message
        std::thread::sleep(Duration::from_millis(60));
        pipe.disconnect();
    }
    Ok(())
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

fn serve_conn(pipe: &ServerPipe, cfg: &ServerCfg, stop: &AtomicBool) {
    let dead = AtomicBool::new(false);
    let gate = Mutex::new(Gate::new(now_ms()));
    let (tx, rx) = sync_channel::<Cmd>(256);
    let (dead, gate) = (&dead, &gate);
    std::thread::scope(|sc| {
        let wd = sc.spawn(move || watchdog(pipe, gate, dead, stop));
        sc.spawn(move || worker_main(pipe, cfg, dead, rx));
        if catch_unwind(AssertUnwindSafe(|| reader(pipe, cfg, gate, dead, &tx))).is_err() {
            eprintln!("zakilink-helper: reader panicked");
        }
        dead.store(true, Ordering::SeqCst);
        drop(tx);
        pipe.cancel_all(); // a worker blocked in WriteFile must give up now
        wd.thread().unpark();
    });
}

fn watchdog(pipe: &ServerPipe, gate: &Mutex<Gate>, dead: &AtomicBool, stop: &AtomicBool) {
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
        if expired || idle || stop.load(Ordering::SeqCst) {
            dead.store(true, Ordering::SeqCst);
            pipe.cancel_all();
            pipe.disconnect();
            break;
        }
    }
}

fn reader(pipe: &ServerPipe, cfg: &ServerCfg, gate: &Mutex<Gate>, dead: &AtomicBool, tx: &SyncSender<Cmd>) {
    let _ = reader_loop(pipe, cfg, gate, dead, tx);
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
        let hello_ack = || HelperMsg::HelloAck { proto: proto::PROTO, ver: crate::VERSION.to_string(), sas_ready: cfg.sas_ready };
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
                if sas::request_via_service(&cfg.sas_pipe).is_err() {
                    send_msg(pipe, &HelperMsg::Err { code: "sas_unavailable".into() }).map_err(|_| "write")?;
                }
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
                t.saturating_duration_since(Instant::now())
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
        }
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Arm(cfg) => {
                if !self.p.armed {
                    self.p.armed = true;
                    self.reported = None;
                    self.next_poll = Instant::now();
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
        if changed {
            self.idle_streak = 0;
            std::mem::swap(&mut self.hashes, &mut hs);
            self.prev_dims = (w, h);
            let (ow, oh) = gdi::scaled_size(w as u32, h as u32, cfg.scale_pct);
            let data: &[u8] = if (ow, oh) == (w as u32, h as u32) {
                raw
            } else {
                gdi::downscale(raw, w as u32, h as u32, ow, oh, &mut self.scaled);
                &self.scaled
            };
            self.out.clear();
            self.out.extend_from_slice(&[0u8; proto::HEADER_LEN]);
            let mut enc = Encoder::new(&mut self.out, cfg.quality);
            enc.set_sampling_factor(SamplingFactor::R_4_2_0);
            if enc.encode(data, ow as u16, oh as u16, ColorType::Bgra).is_ok() && proto::seal_jpeg_frame(&mut self.out).is_ok() {
                if self.pipe.write_all(&self.out, WRITE_TIMEOUT_MS).is_err() {
                    self.fail_conn();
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
        self.next_frame = started + b;
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        self.p.injector.release_all();
        self.leave_desktop();
    }
}
