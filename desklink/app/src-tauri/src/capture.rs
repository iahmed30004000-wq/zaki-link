//! Screen capture + JPEG encoding. Runs on its own thread and streams raw
//! frames to the webview through a Tauri `Channel`.
//!
//! Each message pushed to the channel is `[5 reserved bytes][JPEG]`. The
//! frontend fills the reserved bytes with `[u32 peerId][u8 kind=1]` and sends
//! the very same buffer over the websocket, so no frame is ever copied.
//!
//! Memory: only ONE full-size frame is alive at a time. "Did the screen
//! change?" is answered by comparing small per-row-block hashes instead of
//! keeping the previous frame around, and the capture loop survives a panic
//! inside the capture backend (restarts instead of silently freezing).

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use xcap::Monitor;

pub const HEADER_LEN: usize = 5;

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
    /// true while the secure-desktop helper (lock screen / UAC) provides the picture: xcap then
    /// idles (it cannot see that desktop) and the helper's frames are forwarded to `sink`.
    pub secure: AtomicBool,
    /// the channel of the running capture, so helper frames reach the same place as xcap's
    sink: Mutex<Option<Channel<InvokeResponseBody>>>,
}

impl CaptureState {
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

    /// A JPEG frame from the helper, already in the `[5 reserved][JPEG]` layout.
    pub fn forward_helper_frame(&self, frame: Vec<u8>) {
        if !self.secure.load(Ordering::Relaxed) {
            return;
        }
        if let Some(ch) = self.sink.lock().unwrap().as_ref() {
            let _ = ch.send(InvokeResponseBody::Raw(frame));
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
    update_geometry(&state, cfg.monitor);
    *state.sink.lock().unwrap() = Some(channel.clone());

    std::thread::Builder::new()
        .name("zakilink-capture".into())
        .spawn(move || run(state, gen, channel))
        .expect("spawn capture thread");
}

pub fn stop(state: &CaptureState) {
    state.generation.fetch_add(1, Ordering::SeqCst);
    *state.cfg.lock().unwrap() = None;
    *state.sink.lock().unwrap() = None;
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
}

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
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

fn step(state: &CaptureState, channel: &Channel<InvokeResponseBody>, lp: &mut Loop) -> Flow {
    // the secure-desktop helper is providing the picture (xcap cannot see that desktop)
    if state.secure.load(Ordering::Relaxed) {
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

        let (data, ow, oh): (&[u8], u32, u32) = if cfg.scale < 0.99 {
            let s = cfg.scale.clamp(0.1, 1.0);
            let (nw, nh) = (((w as f32 * s) as u32).max(2), ((h as f32 * s) as u32).max(2));
            downscale(&raw, w, h, nw, nh, &mut lp.scaled);
            (&lp.scaled, nw, nh)
        } else {
            (&raw, w, h)
        };

        let mut out = Vec::with_capacity(lp.last_out.max(64 * 1024) + 4096);
        out.extend_from_slice(&[0u8; HEADER_LEN]);
        let mut enc = Encoder::new(&mut out, cfg.quality.clamp(1, 100));
        enc.set_sampling_factor(SamplingFactor::R_4_2_0);
        if enc.encode(data, ow as u16, oh as u16, ColorType::Rgba).is_ok() {
            lp.last_out = out.len();
            if channel.send(InvokeResponseBody::Raw(out)).is_err() {
                return Flow::Stop; // webview went away
            }
        }
    } else {
        lp.idle_streak = lp.idle_streak.saturating_add(1);
    }
    drop(raw);

    let elapsed = started.elapsed();
    if elapsed < budget {
        std::thread::sleep(budget - elapsed);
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
