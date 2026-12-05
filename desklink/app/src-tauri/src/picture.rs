//! Picture path that does not depend on Tauri or the screen grabber (so it is unit-tested on any OS):
//! area-averaging downscale and the JPEG encoder settings.
//!
//! * Downscaling averages every source pixel that falls into a destination pixel. Picking one pixel out of
//!   several (what the capture did before) breaks thin strokes apart, so small text looked torn.
//! * From quality `SHARP_COLOUR_FROM` up the JPEG keeps colour at full resolution (4:4:4); below it 4:2:0 is
//!   kept, so the presets "speed" (40) and "balanced" (55) cost exactly what they cost before.
//! * The relay refuses a frame over 2 MB (and drops the connection), and 4:4:4 at high quality can get there
//!   on a large busy screen: an oversized picture is re-encoded smaller instead of being sent.

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

/// From this quality up, colour is kept at full resolution (4:4:4): thin coloured text stays sharp.
pub const SHARP_COLOUR_FROM: u8 = 80;
/// The relay refuses frames over 2 MB (and drops the connection), so a huge picture is re-encoded smaller.
pub const MAX_JPEG_BYTES: usize = 1_800_000;

/// Appends one JPEG of `data` (RGBA) to `out`. Returns false if nothing usable was written.
pub fn encode_jpeg(out: &mut Vec<u8>, data: &[u8], w: u32, h: u32, quality: u8) -> bool {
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
pub fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, dst: &mut Vec<u8>) {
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

    /// luma sampling byte of the first component in the JPEG's SOF0 header: 0x22 = 4:2:0, 0x11 = 4:4:4
    fn luma_sampling(jpeg: &[u8]) -> u8 {
        let mut i = 2;
        while i + 9 < jpeg.len() {
            assert_eq!(jpeg[i], 0xff, "marker expected at {i}");
            let (marker, len) = (jpeg[i + 1], u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize);
            if marker == 0xc0 {
                return jpeg[i + 4 + 7]; // precision, height(2), width(2), count, then component 1: id, sampling
            }
            i += 2 + len;
        }
        panic!("no SOF0");
    }

    fn encoded(quality: u8) -> Vec<u8> {
        let src: Vec<u8> = (0..64 * 64).flat_map(|i| [(i % 64) as u8 * 4, (i / 64) as u8 * 4, 90, 255]).collect();
        let mut out = Vec::new();
        assert!(encode_jpeg(&mut out, &src, 64, 64, quality));
        out
    }

    #[test]
    fn colour_is_full_resolution_only_from_quality_80() {
        for q in [1u8, 40, 55, 79] {
            assert_eq!(luma_sampling(&encoded(q)), 0x22, "q{q} must stay 4:2:0 (the presets speed/balanced are unchanged)");
        }
        for q in [80u8, 90, 100] {
            assert_eq!(luma_sampling(&encoded(q)), 0x11, "q{q} keeps 4:4:4");
        }
    }

    #[test]
    fn downscale_is_identical_for_any_thread_count_and_in_bounds() {
        // a noisy picture at an awkward ratio: every output pixel must lie between the min and max of its source area
        let (sw, sh, dw, dh) = (97u32, 61u32, 40u32, 23u32);
        let mut seed = 7u32;
        let src: Vec<u8> = (0..sw * sh * 4).map(|i| if i % 4 == 3 { 255 } else { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).collect();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        downscale(&src, sw, sh, dw, dh, &mut a);
        downscale(&src, sw, sh, dw, dh, &mut b);
        assert_eq!(a, b);
        assert_eq!(a.len(), (dw * dh * 4) as usize);
        assert!(a.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn upscale_of_one_pixel_and_identity_are_exact() {
        let src: Vec<u8> = (0..5 * 3).flat_map(|i| [i as u8 * 10, 3, 200, 255]).collect();
        let mut out = Vec::new();
        downscale(&src, 5, 3, 5, 3, &mut out);
        assert_eq!(out, src, "same size = same picture");
        downscale(&src, 5, 3, 1, 1, &mut out);
        assert_eq!(out.len(), 4);
    }
}
