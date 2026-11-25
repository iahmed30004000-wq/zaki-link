//! Screen capture + JPEG encoding. Runs on its own thread and streams raw
//! frames to the webview through a Tauri `Channel`.
//!
//! Each message pushed to the channel starts with reserved header bytes that the
//! frontend completes with the peer id and sends over the websocket unchanged,
//! so no frame is ever copied:
//!   JPEG  : `[u32 peerId][u8 kind=1][JPEG]`
//!   H.264 : `[u32 peerId][u8 kind=5][u8 flags bit0=IDR][u32 seq][Annex-B]`
//! (Rust pre-fills the kind byte, the frontend only writes the peer id.)
//! H.264 is used only when the host turned it on and every viewer can decode it
//! (`CaptureCfg::codec == 1`); any encoder error falls back to JPEG for the session.
//!
//! Memory: only ONE full-size frame is alive at a time. "Did the screen
//! change?" is answered by comparing small per-row-block hashes instead of
//! keeping the previous frame around, and the capture loop survives a panic
//! inside the capture backend (restarts instead of silently freezing).

use crate::h264::{self, H264Encoder};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use xcap::Monitor;

#[derive(Serialize, Clone)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Deserialize, Clone, Copy)]
pub struct CaptureCfg {
    pub monitor: usize,
    pub fps: u32,
    /// JPEG quality 1..=100
    pub quality: u8,
    /// 0.25..=1.0 downscale factor applied before encoding
    pub scale: f32,
    /// 0 = JPEG (default, also when absent), 1 = H.264. The bitrate is always derived on the
    /// host from pixels * fps; a viewer can never choose it.
    #[serde(default)]
    pub codec: u8,
}

#[derive(Clone, Copy, Default)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Default)]
pub struct CaptureState {
    generation: AtomicU64,
    cfg: Mutex<Option<CaptureCfg>>,
    force_frame: Mutex<bool>,
    geometry: Mutex<Geometry>,
    /// `now_ms` of the last successful screen grab (the UI restarts a capture that stops producing)
    last_ok: AtomicU64,
    /// true while the secure-desktop helper (lock screen / UAC) provides the picture: xcap then
    /// idles (it cannot see that desktop). The helper's frames do NOT travel through this capture's
    /// channel: they go to a dedicated channel that the UI only hands to viewers granted `secure`.
    pub secure: AtomicBool,
}

/// Monotonic milliseconds since the first call, never 0.
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

impl CaptureState {
    /// (a capture is configured, milliseconds since it last grabbed the screen; 0 while the helper provides it)
    pub fn health(&self) -> (bool, u64) {
        let running = self.cfg.lock().unwrap().is_some();
        let age = if !running || self.secure.load(Ordering::Relaxed) { 0 } else { now_ms().saturating_sub(self.last_ok.load(Ordering::Relaxed)) };
        (running, age)
    }

    pub fn geometry(&self) -> Geometry {
        *self.geometry.lock().unwrap()
    }

    /// The helper reports the secure desktop going up / down. When it goes away xcap must send a
    /// fresh frame at once.
    pub fn set_secure(&self, on: bool) {
        let was = self.secure.swap(on, Ordering::SeqCst);
        if was && !on {
            *self.force_frame.lock().unwrap() = true;
        }
    }
}

fn describe(i: usize, m: &Monitor) -> MonitorInfo {
    MonitorInfo {
        index: i,
        name: m.name().unwrap_or_default(),
        x: m.x().unwrap_or(0),
        y: m.y().unwrap_or(0),
        width: m.width().unwrap_or(0),
        height: m.height().unwrap_or(0),
        primary: m.is_primary().unwrap_or(false),
    }
}

pub fn list() -> Result<Vec<MonitorInfo>, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    Ok(monitors.iter().enumerate().map(|(i, m)| describe(i, m)).collect())
}

fn update_geometry(state: &CaptureState, monitor: usize) {
    if let Ok(list) = list() {
        if let Some(m) = list.get(monitor).or_else(|| list.first()) {
            *state.geometry.lock().unwrap() =
                Geometry { x: m.x, y: m.y, width: m.width, height: m.height };
        }
    }
}

pub fn start(state: Arc<CaptureState>, cfg: CaptureCfg, channel: Channel<InvokeResponseBody>) {
    let gen = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    *state.cfg.lock().unwrap() = Some(cfg);
    *state.force_frame.lock().unwrap() = true;
    state.last_ok.store(now_ms(), Ordering::Relaxed);
    update_geometry(&state, cfg.monitor);

    std::thread::Builder::new()
        .name("zakilink-capture".into())
        .spawn(move || run(state, gen, channel))
        .expect("spawn capture thread");
}

pub fn stop(state: &CaptureState) {
    state.generation.fetch_add(1, Ordering::SeqCst);
    *state.cfg.lock().unwrap() = None;
    state.secure.store(false, Ordering::SeqCst);
}

pub fn reconfigure(state: &CaptureState, cfg: CaptureCfg) {
    let monitor_changed = state.cfg.lock().unwrap().map(|c| c.monitor) != Some(cfg.monitor);
    *state.cfg.lock().unwrap() = Some(cfg);
    if monitor_changed {
        update_geometry(state, cfg.monitor);
    }
    *state.force_frame.lock().unwrap() = true;
}

pub fn request_frame(state: &CaptureState) {
    *state.force_frame.lock().unwrap() = true;
}

#[derive(Default)]
struct Loop {
    /// hashes of 16-row blocks of the last *sent* frame (a few hundred u64s)
    prev: Vec<u64>,
    prev_dims: (u32, u32),
    scaled: Vec<u8>,
    monitor: Option<Monitor>,
    active_monitor: usize,
    last_out: usize,
    idle_streak: u32,
    /// H.264 state (None while JPEG is in use, so the encoder's memory is released)
    h264: Option<H264Encoder>,
    /// the encoder failed once: this capture session stays on JPEG
    h264_failed: bool,
    /// frame counter of kind-5 messages (monotonic for the whole capture session)
    seq: u32,
    /// a changed H.264 frame was sent and the screen has not been re-sent as a clean IDR yet
    idle_key_pending: bool,
}

#[derive(PartialEq)]
enum Flow {
    Next,
    Stop,
}

fn run(state: Arc<CaptureState>, gen: u64, channel: Channel<InvokeResponseBody>) {
    let mut lp = Loop { active_monitor: usize::MAX, ..Default::default() };
    while state.generation.load(Ordering::SeqCst) == gen {
        match catch_unwind(AssertUnwindSafe(|| step(&state, &channel, &mut lp))) {
            Ok(Flow::Next) => {}
            Ok(Flow::Stop) => break,
            Err(_) => {
                // capture backend panicked: reset everything and try again
                lp.monitor = None;
                lp.prev.clear();
                lp.h264 = None;
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

fn step(state: &CaptureState, channel: &Channel<InvokeResponseBody>, lp: &mut Loop) -> Flow {
    // the secure-desktop helper is providing the picture (xcap cannot see that desktop)
    if state.secure.load(Ordering::Relaxed) {
        state.last_ok.store(now_ms(), Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(40));
        return Flow::Next;
    }
    let started = Instant::now();
    let Some(cfg) = *state.cfg.lock().unwrap() else { return Flow::Stop };

    if lp.monitor.is_none() || lp.active_monitor != cfg.monitor {
        lp.monitor = Monitor::all().ok().and_then(|mut v| {
            if cfg.monitor < v.len() { Some(v.swap_remove(cfg.monitor)) } else { v.into_iter().next() }
        });
        lp.active_monitor = cfg.monitor;
        lp.prev.clear();
        lp.h264 = None; // different picture size: the encoder is recreated
    }
    if cfg.codec != 1 {
        lp.h264 = None; // back to JPEG (or capture settings changed): release the encoder's memory
        lp.idle_key_pending = false;
    }
    let mut budget = Duration::from_micros(1_000_000 / cfg.fps.clamp(1, 60) as u64);
    // a static screen is polled slower: less CPU, same responsiveness to change
    if lp.idle_streak > 30 {
        budget = budget.max(Duration::from_millis(100));
    }

    let Some(mon) = lp.monitor.as_ref() else {
        std::thread::sleep(Duration::from_millis(500));
        return Flow::Next;
    };
    let img = match mon.capture_image() {
        Ok(i) => i,
        Err(_) => {
            // secure desktop / display change: re-resolve the monitor and retry shortly
            lp.monitor = None;
            std::thread::sleep(Duration::from_millis(250));
            return Flow::Next;
        }
    };
    state.last_ok.store(now_ms(), Ordering::Relaxed);
    let (w, h) = (img.width(), img.height());
    let raw = img.into_raw(); // moves the buffer, no copy; dropped at the end of this step

    let mut hashes = Vec::with_capacity(lp.prev.len());
    hash_blocks(&raw, w, &mut hashes);
    let force = std::mem::take(&mut *state.force_frame.lock().unwrap());
    let changed = force || lp.prev_dims != (w, h) || lp.prev != hashes;

    if changed {
        lp.idle_streak = 0;
        lp.prev = hashes;
        lp.prev_dims = (w, h);
        if emit(lp, &cfg, channel, &raw, w, h, force) == Flow::Stop {
            return Flow::Stop; // webview went away
        }
    } else {
        lp.idle_streak = lp.idle_streak.saturating_add(1);
        // motion just stopped: send the (now static) picture once more as a clean IDR so text
        // sharpens; the screen then stays at 0 fps until something changes
        if lp.idle_key_pending && lp.idle_streak >= 3 && lp.h264.is_some() && cfg.codec == 1 {
            lp.idle_key_pending = false;
            if emit(lp, &cfg, channel, &raw, w, h, true) == Flow::Stop {
                return Flow::Stop;
            }
        }
    }
    drop(raw);

    let elapsed = started.elapsed();
    if elapsed < budget {
        std::thread::sleep(budget - elapsed);
    }
    Flow::Next
}

/// Encode and send one picture: H.264 when asked for (and healthy), JPEG otherwise.
fn emit(lp: &mut Loop, cfg: &CaptureCfg, channel: &Channel<InvokeResponseBody>, raw: &[u8], w: u32, h: u32, force_key: bool) -> Flow {
    let want_h264 = cfg.codec == 1 && !lp.h264_failed && h264::supported();
    let s = if cfg.scale < 0.99 { cfg.scale.clamp(0.1, 1.0) } else { 1.0 };
    let (mut nw, mut nh) = (((w as f32 * s) as u32).max(2), ((h as f32 * s) as u32).max(2));
    if want_h264 {
        // 4:2:0 needs even dimensions
        nw = h264::even(nw);
        nh = h264::even(nh);
    }
    let resized = cfg.scale < 0.99 || (nw, nh) != (w, h);
    if resized {
        downscale(raw, w, h, nw, nh, &mut lp.scaled);
    }
    let (data, ow, oh): (&[u8], u32, u32) = if resized { (&lp.scaled, nw, nh) } else { (raw, w, h) };

    if want_h264 {
        let fps = cfg.fps.clamp(1, 60);
        // only a different picture size needs a new encoder; a rate change (a viewer tab going to the
        // background, a quality switch) just retunes it, so nobody gets a forced IDR for it
        let fresh = match &lp.h264 {
            Some(e) => e.size() != (ow, oh),
            None => true,
        };
        if let Some(e) = lp.h264.as_mut() {
            if !fresh && e.fps() != fps {
                e.set_rate(fps, h264::bitrate_kbps(ow, oh, fps));
            }
        }
        if fresh {
            lp.h264 = None; // release the old one before creating the new one
            match H264Encoder::new(ow, oh, fps, h264::bitrate_kbps(ow, oh, fps)) {
                Ok(e) => lp.h264 = Some(e),
                Err(_) => lp.h264_failed = true,
            }
        }
        if let Some(enc) = lp.h264.as_mut() {
            let mut out = Vec::with_capacity(lp.last_out.max(64 * 1024) + 4096);
            out.extend_from_slice(&[0, 0, 0, 0, 5, 0, 0, 0, 0, 0]);
            match enc.encode_into(data, force_key || fresh, &mut out) {
                Ok(Some(key)) => {
                    lp.seq = lp.seq.wrapping_add(1);
                    out[5] = key as u8;
                    out[6..10].copy_from_slice(&lp.seq.to_be_bytes());
                    lp.last_out = out.len();
                    lp.idle_key_pending = !key;
                    return if channel.send(InvokeResponseBody::Raw(out)).is_err() { Flow::Stop } else { Flow::Next };
                }
                Ok(None) => return Flow::Next, // the encoder wants more input before it emits anything
                Err(_) => {
                    // never leave the session without a picture: drop H.264 and carry on with JPEG
                    lp.h264 = None;
                    lp.h264_failed = true;
                }
            }
        }
    }

    let mut out = Vec::with_capacity(lp.last_out.max(64 * 1024) + 4096);
    out.extend_from_slice(&[0, 0, 0, 0, 1]);
    let mut enc = Encoder::new(&mut out, cfg.quality.clamp(1, 100));
    enc.set_sampling_factor(SamplingFactor::R_4_2_0);
    if enc.encode(data, ow as u16, oh as u16, ColorType::Rgba).is_ok() {
        lp.last_out = out.len();
        if channel.send(InvokeResponseBody::Raw(out)).is_err() {
            return Flow::Stop;
        }
    }
    Flow::Next
}

/// One 64-bit hash per block of 16 rows (FNV-style over 8-byte words).
fn hash_blocks(raw: &[u8], width: u32, out: &mut Vec<u64>) {
    let stride = width as usize * 4;
    for block in raw.chunks(stride * 16) {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for c in block.chunks_exact(8) {
            h = (h ^ u64::from_le_bytes(c.try_into().unwrap())).wrapping_mul(0x0000_0100_0000_01b3);
            h = h.rotate_left(27);
        }
        out.push(h);
    }
}

/// Nearest-neighbour downscale of an RGBA buffer (fast, good enough for a
/// bandwidth-saving mode).
fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, dst: &mut Vec<u8>) {
    dst.clear();
    dst.reserve((dw * dh * 4) as usize);
    let xmap: Vec<usize> = (0..dw).map(|x| ((x as u64 * sw as u64) / dw as u64) as usize * 4).collect();
    for y in 0..dh {
        let sy = ((y as u64 * sh as u64) / dh as u64) as usize;
        let row = &src[sy * sw as usize * 4..(sy + 1) * sw as usize * 4];
        for &sx in &xmap {
            dst.extend_from_slice(&row[sx..sx + 4]);
        }
    }
}
