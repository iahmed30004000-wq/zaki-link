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
    /// true while the secure-desktop helper (lock screen / UAC) provides the picture: xcap then
    /// idles (it cannot see that desktop). The helper's frames do NOT travel through this capture's
    /// channel: they go to a dedicated channel that the UI only hands to viewers granted `secure`.
    pub secure: AtomicBool,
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
    if encode_jpeg(&mut out, data, ow, oh, cfg.quality.clamp(1, 100)) {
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

/// From this quality up, colour is kept at full resolution (4:4:4): thin coloured text stays sharp.
const SHARP_COLOUR_FROM: u8 = 80;
/// The relay refuses frames over 2 MB (and drops the connection), so a huge picture is re-encoded smaller.
const MAX_JPEG_BYTES: usize = 1_800_000;

/// Appends one JPEG of `data` (RGBA) to `out`. Returns false if nothing usable was written.
fn encode_jpeg(out: &mut Vec<u8>, data: &[u8], w: u32, h: u32, quality: u8) -> bool {
    let head = out.len();
    let tries = [(quality, quality >= SHARP_COLOUR_FROM), (quality.min(65), false), (quality.min(35), false)];
    for (q, sharp) in tries {
        out.truncate(head);
        let mut enc = Encoder::new(&mut *out, q);
        enc.set_sampling_factor(if sharp { SamplingFactor::R_4_4_4 } else { SamplingFactor::R_4_2_0 });
        if enc.encode(data, w as u16, h as u16, ColorType::Rgba).is_err() {
            return false;
        }
        if out.len() <= MAX_JPEG_BYTES {
            return true;
        }
    }
    false
}

/// Which source pixels each destination pixel of one axis covers: weights in 1/256 of a source pixel,
/// stored flat (no per-pixel allocation), plus the reciprocal of each destination pixel's total weight.
struct Axis {
    first: Vec<usize>,
    offset: Vec<usize>, // weights of destination d are weights[offset[d]..offset[d + 1]]
    weights: Vec<u32>,
    total: Vec<u32>,
}

impl Axis {
    fn new(src: u32, dst: u32) -> Self {
        let mut ax = Axis { first: Vec::with_capacity(dst as usize), offset: vec![0], weights: Vec::new(), total: Vec::with_capacity(dst as usize) };
        for d in 0..dst as u64 {
            let a = d * src as u64 * 256 / dst as u64;
            let b = ((d + 1) * src as u64 * 256 / dst as u64).max(a + 1);
            ax.first.push((a / 256) as usize);
            for i in a / 256..=(b - 1) / 256 {
                ax.weights.push((b.min((i + 1) * 256) - a.max(i * 256)) as u32);
            }
            ax.offset.push(ax.weights.len());
            ax.total.push((b - a) as u32);
        }
        ax
    }
}

/// Area-averaging downscale of an RGBA buffer: every source pixel contributes, so text stays readable
/// (picking one pixel out of several, as before, breaks thin strokes apart). Two passes in fixed point:
/// each source row is averaged horizontally (8.8 result), then those rows are averaged vertically.
fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, dst: &mut Vec<u8>) {
    let (xs, ys) = (Axis::new(sw, dw), Axis::new(sh, dh));
    let (sw, dw, dh) = (sw as usize, dw as usize, dh as usize);
    dst.clear();
    dst.resize(dw * dh * 4, 0);
    let rx: Vec<u64> = xs.total.iter().map(|&t| (1u64 << 24) / t as u64).collect();
    // the rows are independent: share them between a few threads (a 1440p picture would otherwise eat a whole frame time)
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(4);
    let band = dh.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (i, part) in dst.chunks_mut(band * dw * 4).enumerate() {
            let (xs, ys, rx) = (&xs, &ys, &rx);
            scope.spawn(move || downscale_rows(src, sw, xs, ys, rx, i * band, part));
        }
    });
}

/// Fills `dst` with the output rows starting at row `top`.
fn downscale_rows(src: &[u8], sw: usize, xs: &Axis, ys: &Axis, rx: &[u64], top: usize, dst: &mut [u8]) {
    let dw = xs.total.len();
    let mut hrow = vec![0u32; dw * 4];
    let mut hrow_of = usize::MAX; // the source row hrow holds (a row split between two output rows is done once)
    let mut acc = vec![0u32; dw * 4];
    for (row_index, out) in dst.chunks_exact_mut(dw * 4).enumerate() {
        let y = top + row_index;
        acc.fill(0);
        for (k, &fy) in ys.weights[ys.offset[y]..ys.offset[y + 1]].iter().enumerate() {
            let sy = ys.first[y] + k;
            if sy != hrow_of {
                let row = &src[sy * sw * 4..(sy + 1) * sw * 4];
                for (x, h) in hrow.chunks_exact_mut(4).enumerate() {
                    let w = &xs.weights[xs.offset[x]..xs.offset[x + 1]];
                    let first = xs.first[x] * 4;
                    let mut sum = [0u32; 4];
                    for (p, &fx) in row[first..first + w.len() * 4].chunks_exact(4).zip(w) {
                        for c in 0..4 {
                            sum[c] += p[c] as u32 * fx;
                        }
                    }
                    for c in 0..4 {
                        h[c] = ((sum[c] as u64 * rx[x] + (1 << 15)) >> 16) as u32;
                    }
                }
                hrow_of = sy;
            }
            for (a, &h) in acc.iter_mut().zip(&hrow) {
                *a += h * fy;
            }
        }
        let ry = (1u64 << 32) / (ys.total[y] as u64 * 256);
        for (o, &a) in out.iter_mut().zip(&acc) {
            *o = ((a as u64 * ry + (1 << 31)) >> 32).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    fn px(v: u8) -> [u8; 4] {
        [v, v, v, 255]
    }

    #[test]
    fn downscale_averages_instead_of_skipping_pixels() {
        // one-pixel black/white stripes halved must become mid grey, never all black or all white
        let src: Vec<u8> = (0..8 * 4).flat_map(|i| px(if i % 2 == 0 { 0 } else { 255 })).collect();
        let mut out = Vec::new();
        downscale(&src, 8, 4, 4, 2, &mut out);
        assert_eq!(out.len(), 4 * 2 * 4);
        for p in out.chunks(4) {
            assert!((127..=128).contains(&p[0]), "{}", p[0]);
            assert_eq!(p[3], 255);
        }
    }

    #[test]
    fn downscale_keeps_flat_colour_at_odd_ratios() {
        let src: Vec<u8> = (0..101 * 37).flat_map(|_| [12u8, 200, 99, 255]).collect();
        for (dw, dh) in [(75, 27), (51, 19), (11, 4), (101, 37)] {
            let mut out = Vec::new();
            downscale(&src, 101, 37, dw, dh, &mut out);
            assert_eq!(out.len(), (dw * dh * 4) as usize);
            assert!(out.chunks(4).all(|p| p == [12, 200, 99, 255]), "{dw}x{dh}");
        }
    }

    /// `cargo test --release picture_timing -- --ignored --nocapture`: cost per frame of the picture path
    #[test]
    #[ignore]
    fn picture_timing() {
        // a screen-like picture: flat blocks with thin dark strokes (text)
        let screen = |w: u32, h: u32| -> Vec<u8> { (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); let v = if x % 7 < 2 && y % 18 < 12 { 30 } else { 235u8 - ((y / 90) as u8 * 8) }; [v, v, v.saturating_add(10), 255] }).collect() };
        let time = |name: &str, f: &mut dyn FnMut() -> usize| { let t = std::time::Instant::now(); let mut n = 0; for _ in 0..20 { n = f(); } println!("{name}: {:.1} ms, {} KB", t.elapsed().as_secs_f64() * 50.0, n / 1024); };
        let (a, b) = (screen(1920, 1080), screen(2560, 1440));
        let mut scaled = Vec::new();
        time("downscale 2560x1440 -> 1920x1080", &mut || { downscale(&b, 2560, 1440, 1920, 1080, &mut scaled); scaled.len() });
        time("downscale 1920x1080 -> 1152x648 ", &mut || { downscale(&a, 1920, 1080, 1152, 648, &mut scaled); scaled.len() });
        let mut out = Vec::new();
        for q in [70u8, 90] { time(&format!("jpeg 1920x1080 q{q}            "), &mut || { out.clear(); encode_jpeg(&mut out, &a, 1920, 1080, q); out.len() }); }
    }

    #[test]
    fn an_oversized_jpeg_is_re_encoded_under_the_relay_limit() {
        // pure noise at 4:4:4 quality 95 would be far above 2 MB
        let (w, h) = (1600u32, 1200u32);
        let mut seed = 1u32;
        let src: Vec<u8> = (0..w * h * 4).map(|_| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345); (seed >> 16) as u8 }).collect();
        let mut out = vec![0u8; 5];
        assert!(encode_jpeg(&mut out, &src, w, h, 95));
        assert!(out.len() <= MAX_JPEG_BYTES, "{}", out.len());
        assert_eq!(&out[..7], &[0, 0, 0, 0, 0, 0xff, 0xd8], "header kept, JPEG after it");
    }
}
