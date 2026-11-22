//! Secure-desktop helper (lock screen / UAC / Ctrl+Alt+Del): the app side.
//!
//! The helper is an OPT-IN Windows service (`zakilink-helper.exe --install-service`) whose session
//! agent talks to us over a locked-down named pipe. This module only ever runs while a host
//! session has the `secure` permission ("armed"): it connects, keeps a heartbeat lease alive,
//! forwards the helper's frames to the same channel the normal capture uses, and routes input to
//! the helper while the helper reports that the secure desktop is up. When the pipe breaks the
//! `secure` flag is cleared and the normal capture resumes: a helper crash can never freeze the
//! local capture.
//!
//! The wire protocol, the input event type and the pipe client are the helper crate's own shared
//! sources (`../../helper/src/shared`), so there is exactly one definition of each.

use crate::capture::CaptureState;
use crate::helper_shared::client::{self, Conn, Incoming};
use crate::helper_shared::input_event::InputEvent;
use crate::helper_shared::proto::{Cfg, HelperMsg, BEAT_MS, PROTO};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;

const PIPE_NAME: &str = "zakilink-helper";
/// Oldest helper build this app is happy with (the helper reports its version in HelloAck).
const MIN_HELPER_VERSION: (u32, u32, u32) = (0, 4, 0);
const RECONNECT_GAP: Duration = Duration::from_secs(10);
const SAS_MIN_GAP: Duration = Duration::from_secs(3);

#[derive(Serialize, Clone, Default, Debug)]
pub struct SecureStatus {
    /// a helper of a compatible protocol answered
    pub ok: bool,
    pub ver: String,
    pub proto: u16,
    pub sas_ready: bool,
    /// a helper exists but is too old / speaks another protocol: show "update the helper"
    pub update_needed: bool,
}

enum Out {
    Cfg(Cfg),
    Input(InputEvent),
    Refresh,
    Release,
    Sas,
}

#[derive(Default)]
struct Inner {
    armed: bool,
    tx: Option<Sender<Out>>,
}

#[derive(Default)]
pub struct SecureCtl {
    inner: Mutex<Inner>,
    gen: AtomicU64,
    status: Mutex<Option<SecureStatus>>,
    last_sas: Mutex<Option<Instant>>,
    cfg: Mutex<Cfg>,
}

fn pipe_name() -> String {
    #[cfg(debug_assertions)]
    if let Ok(n) = std::env::var("ZAKILINK_HELPER_PIPE") {
        if !n.is_empty() {
            return n;
        }
    }
    PIPE_NAME.to_string()
}

/// The pipe server must be exactly `%ProgramFiles%\ZakiLink\zakilink-helper.exe` (writable by
/// administrators only), otherwise another local user could squat the pipe name and read the
/// viewer's keystrokes. Debug builds with ZAKILINK_HELPER_PIPE set skip the check (dev agent).
fn expected_server() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if std::env::var("ZAKILINK_HELPER_PIPE").map(|n| !n.is_empty()).unwrap_or(false) {
        return None;
    }
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    Some(pf.join("ZakiLink").join("zakilink-helper.exe"))
}

fn open() -> std::io::Result<Conn> {
    client::connect(&pipe_name(), expected_server().as_deref())
}

fn parse_ver(v: &str) -> (u32, u32, u32) {
    let mut it = v.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn status_from_ack(proto: u16, ver: String, sas_ready: bool) -> SecureStatus {
    let compatible = proto == PROTO;
    let too_old = parse_ver(&ver) < MIN_HELPER_VERSION;
    SecureStatus { ok: compatible && !too_old, ver, proto, sas_ready, update_needed: !compatible || too_old }
}

impl SecureCtl {
    fn is_current(&self, gen: u64) -> bool {
        self.gen.load(Ordering::SeqCst) == gen && self.inner.lock().unwrap().armed
    }

    pub fn is_armed(&self) -> bool {
        self.inner.lock().unwrap().armed
    }

    /// Is a helper installed and answering? Closes the connection again right away. If we are
    /// already armed the pipe is busy (our own connection) so the cached answer is used.
    pub fn probe(&self) -> SecureStatus {
        if self.is_armed() {
            return self.status.lock().unwrap().clone().unwrap_or(SecureStatus { ok: true, ..Default::default() });
        }
        let Ok(mut c) = open() else { return SecureStatus::default() };
        if c.hello().is_err() {
            return SecureStatus::default();
        }
        match c.recv(Duration::from_millis(600)) {
            Ok(Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, ver, sas_ready }))) => {
                let st = status_from_ack(proto, ver, sas_ready);
                *self.status.lock().unwrap() = Some(st.clone());
                st
            }
            _ => SecureStatus::default(),
        }
    }

    /// Start (or stop) talking to the helper. Only ever armed while some session has `secure`.
    pub fn arm(self: &Arc<Self>, on: bool, capture: &Arc<CaptureState>, on_state: Option<Channel<Value>>) {
        let mut g = self.inner.lock().unwrap();
        if on {
            if g.armed {
                return;
            }
            let (tx, rx) = channel();
            g.armed = true;
            g.tx = Some(tx);
            let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
            drop(g);
            let (ctl, cap) = (self.clone(), capture.clone());
            let spawned = std::thread::Builder::new()
                .name("zakilink-secure".into())
                .spawn(move || manager(ctl, gen, rx, cap, on_state));
            if spawned.is_err() {
                let mut g = self.inner.lock().unwrap();
                g.armed = false;
                g.tx = None;
            }
        } else {
            g.armed = false;
            g.tx = None; // the manager sees the channel close, sends Disable and exits
            drop(g);
            self.gen.fetch_add(1, Ordering::SeqCst);
            capture.set_secure(false);
        }
    }

    fn send(&self, o: Out) -> bool {
        match &self.inner.lock().unwrap().tx {
            Some(tx) => tx.send(o).is_ok(),
            None => false,
        }
    }

    /// Capture settings follow the normal capture's (the helper clamps them to its own limits).
    pub fn set_cfg(&self, fps: u32, quality: u8, scale: f32) {
        let cfg = Cfg::clamped(fps.min(255) as u8, quality, (scale.clamp(0.0, 1.0) * 100.0).round() as u8);
        *self.cfg.lock().unwrap() = cfg;
        self.send(Out::Cfg(cfg));
    }

    pub fn send_input(&self, ev: InputEvent) {
        self.send(Out::Input(ev));
    }
    pub fn release(&self) {
        self.send(Out::Release);
    }
    pub fn refresh(&self) {
        self.send(Out::Refresh);
    }

    /// Ctrl+Alt+Del. At most one per 3 s, and only while armed.
    pub fn sas(&self) {
        if !self.is_armed() {
            return;
        }
        let mut last = self.last_sas.lock().unwrap();
        if last.map(|t| t.elapsed() < SAS_MIN_GAP).unwrap_or(false) {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        self.send(Out::Sas);
    }
}

enum End {
    Disarmed,
    Lost,
}

fn manager(ctl: Arc<SecureCtl>, gen: u64, rx: Receiver<Out>, capture: Arc<CaptureState>, on_state: Option<Channel<Value>>) {
    let report = |v: Value| {
        if let Some(ch) = &on_state {
            let _ = ch.send(v);
        }
    };
    let mut last_attempt: Option<Instant> = None;
    let mut last_err: Option<&'static str> = None;
    loop {
        if !ctl.is_current(gen) {
            break;
        }
        // reconnect at most once per RECONNECT_GAP, and never when not armed
        if let Some(t) = last_attempt {
            let left = RECONNECT_GAP.saturating_sub(t.elapsed());
            if !left.is_zero() {
                match rx.recv_timeout(left.min(Duration::from_millis(250))) {
                    Err(RecvTimeoutError::Disconnected) => break,
                    _ => continue, // Timeout, or a queued request that has nowhere to go
                }
            }
        }
        last_attempt = Some(Instant::now());

        let mut conn = match open() {
            Ok(c) => c,
            Err(_) => {
                if last_err != Some("unavailable") {
                    last_err = Some("unavailable");
                    report(json!({ "err": "unavailable" }));
                }
                continue;
            }
        };
        let ack = conn.hello().ok().and_then(|_| conn.recv(Duration::from_secs(2)).ok().flatten());
        let st = match ack {
            Some(Incoming::Ctrl(HelperMsg::HelloAck { proto, ver, sas_ready })) => status_from_ack(proto, ver, sas_ready),
            _ => {
                if last_err != Some("handshake") {
                    last_err = Some("handshake");
                    report(json!({ "err": "unavailable" }));
                }
                continue;
            }
        };
        *ctl.status.lock().unwrap() = Some(st.clone());
        if !st.ok {
            if last_err != Some("update") {
                last_err = Some("update");
                report(json!({ "err": "update_needed" }));
            }
            continue;
        }
        last_err = None;
        let cfg = *ctl.cfg.lock().unwrap();
        if conn.enable(cfg).is_err() {
            continue;
        }
        report(json!({ "ready": true }));

        let end = session(&ctl, gen, &mut conn, &rx, &capture, &report);

        // whatever happened, the helper's picture is no longer ours to show
        if capture.secure.load(Ordering::Relaxed) {
            capture.set_secure(false);
            report(json!({ "desk": "user" }));
        }
        match end {
            End::Disarmed => {
                let _ = conn.disable();
                break;
            }
            End::Lost => report(json!({ "err": "lost" })),
        }
    }
    if capture.secure.load(Ordering::Relaxed) && !ctl.is_current(gen) {
        capture.set_secure(false);
    }
}

fn session(ctl: &Arc<SecureCtl>, gen: u64, conn: &mut Conn, rx: &Receiver<Out>, capture: &Arc<CaptureState>, report: &dyn Fn(Value)) -> End {
    let mut last_beat = Instant::now();
    let beat_every = Duration::from_millis(BEAT_MS);
    loop {
        // a request wakes us at once; otherwise poll the pipe a few times per frame
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(first) => {
                let mut next = Some(first);
                while let Some(o) = next.take() {
                    let r = match o {
                        Out::Cfg(c) => conn.enable(c),
                        Out::Input(ev) => conn.input(ev),
                        Out::Refresh => conn.refresh(),
                        Out::Release => conn.release(),
                        Out::Sas => conn.sas(),
                    };
                    if r.is_err() {
                        return End::Lost;
                    }
                    next = rx.try_recv().ok();
                }
                last_beat = Instant::now(); // any message renews the lease
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return End::Disarmed,
        }
        if !ctl.is_current(gen) {
            return End::Disarmed;
        }
        loop {
            match conn.try_recv() {
                Ok(Some(Incoming::Frame(f))) => capture.forward_helper_frame(f),
                Ok(Some(Incoming::Ctrl(HelperMsg::Desk { secure }))) => {
                    capture.set_secure(secure);
                    report(json!({ "desk": if secure { "secure" } else { "user" } }));
                }
                Ok(Some(Incoming::Ctrl(HelperMsg::Err { code }))) => report(json!({ "err": code })),
                Ok(Some(Incoming::Ctrl(HelperMsg::HelloAck { .. }))) => {}
                Ok(None) => break,
                Err(_) => return End::Lost,
            }
        }
        if last_beat.elapsed() >= beat_every {
            if conn.beat().is_err() {
                return End::Lost;
            }
            last_beat = Instant::now();
        }
    }
}
