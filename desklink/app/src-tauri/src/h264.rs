//! H.264 encoding through Windows Media Foundation (the synchronous Microsoft
//! software encoder MFT), used by the capture thread instead of per-frame JPEG
//! when the host turned «ضغط H.264» on and every viewer can decode it.
//!
//! Why Rust and not WebCodecs: a 1080p RGBA frame is ~8 MB; pushing raw frames
//! through the Tauri channel into JS would cost ~250 MB/s at 30 fps. Here the
//! RGBA buffer the capture loop already holds is converted to NV12 in place of
//! the JPEG step and only the (tiny) Annex-B output leaves this module.
//!
//! The wrapper is deliberately small so a hardware (async) MFT can replace the
//! software one later without touching `capture.rs`: `encode_into` takes RGBA
//! and appends one Annex-B access unit.
//!
//! Colour: the NV12 is BT.709 limited range, but the Microsoft MFT writes a VUI WITHOUT a colour
//! description (measured: video_signal_type_present_flag = 0, and it ignores the MF_MT_VIDEO_PRIMARIES /
//! TRANSFER / YUV_MATRIX attributes and exposes no codec-API knob for it). The viewer therefore
//! declares BT.709 itself in the VideoDecoder config (ui/vdec.js), so SD-sized (scaled-down) pictures
//! are not decoded as BT.601.
//!
//! Output guarantees: Annex-B byte stream, no B-frames (low latency), every IDR
//! carries SPS+PPS (cached and re-inserted when the MFT left them out), and the
//! key flag is derived from the NAL types rather than trusted from the MFT.

/// Annex-B NAL types we care about.
const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;

/// Round a dimension down to an even number (NV12 and H.264 4:2:0 need it), never below 2.
pub fn even(n: u32) -> u32 {
    (n & !1).max(2)
}

/// Bitrate for a given picture size and frame rate. Computed on the host only:
/// a viewer can never choose the bitrate. Clamped to 1500..12000 kbps.
pub fn bitrate_kbps(w: u32, h: u32, fps: u32) -> u32 {
    let bits_per_second = w as f64 * h as f64 * fps.clamp(1, 60) as f64 * 0.10;
    ((bits_per_second / 1000.0) as u32).clamp(1500, 12000)
}

/// Iterate the NAL units of an Annex-B buffer: `(nal_type, offset_of_start_code, offset_of_next_start_code_or_end)`.
fn for_each_nal(data: &[u8], mut f: impl FnMut(u8, usize, usize)) {
    // positions of every 00 00 01 start code (a 4-byte start code is 00 + 3-byte one)
    let mut starts: Vec<(usize, usize)> = Vec::new(); // (start_code_offset, payload_offset)
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let sc = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((sc, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    for (n, &(sc, payload)) in starts.iter().enumerate() {
        if payload >= data.len() {
            continue;
        }
        let end = starts.get(n + 1).map(|s| s.0).unwrap_or(data.len());
        f(data[payload] & 0x1f, sc, end);
    }
}

/// True when the access unit contains an IDR slice.
pub fn is_key_frame(annexb: &[u8]) -> bool {
    let mut key = false;
    for_each_nal(annexb, |t, _, _| key |= t == NAL_IDR);
    key
}

fn has_nal(annexb: &[u8], ty: u8) -> bool {
    let mut found = false;
    for_each_nal(annexb, |t, _, _| found |= t == ty);
    found
}

/// Extract the SPS and PPS NAL units (with their start codes) from a buffer.
fn extract_params(annexb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for_each_nal(annexb, |t, s, e| {
        if t == NAL_SPS || t == NAL_PPS {
            out.extend_from_slice(&annexb[s..e]);
        }
    });
    out
}

/// Make sure a key frame starts with SPS+PPS: insert the cached ones (after a leading
/// access-unit delimiter, if any) when the encoder left them out.
fn ensure_params(au: &mut Vec<u8>, params: &[u8]) {
    if params.is_empty() || !is_key_frame(au) || has_nal(au, NAL_SPS) {
        return;
    }
    let mut at = 0;
    let mut first = true;
    for_each_nal(au, |t, _s, e| {
        if first {
            first = false;
            if t == NAL_AUD {
                at = e;
            }
        }
    });
    au.splice(at..at, params.iter().copied());
}

/// RGBA -> NV12 (BT.709, limited range). `w` and `h` must be even. The chroma of each
/// 2x2 block is computed from the averaged colour. Returns false for unusable input.
pub fn rgba_to_nv12(src: &[u8], w: usize, h: usize, dst: &mut Vec<u8>) -> bool {
    if w == 0 || h == 0 || w & 1 != 0 || h & 1 != 0 || src.len() < w * h * 4 {
        return false;
    }
    dst.resize(w * h * 3 / 2, 0);
    let (yp, uvp) = dst.split_at_mut(w * h);
    let stride = w * 4;
    for by in 0..h / 2 {
        let r0 = &src[2 * by * stride..(2 * by + 1) * stride];
        let r1 = &src[(2 * by + 1) * stride..(2 * by + 2) * stride];
        let (y0, y1) = yp[2 * by * w..(2 * by + 2) * w].split_at_mut(w);
        let uv = &mut uvp[by * w..(by + 1) * w];
        let it = r0.chunks_exact(8).zip(r1.chunks_exact(8)).zip(y0.chunks_exact_mut(2).zip(y1.chunks_exact_mut(2)));
        for (bx, ((a, b), (ya, yb))) in it.enumerate() {
            ya[0] = luma(a[0], a[1], a[2]);
            ya[1] = luma(a[4], a[5], a[6]);
            yb[0] = luma(b[0], b[1], b[2]);
            yb[1] = luma(b[4], b[5], b[6]);
            let r = (a[0] as i32 + a[4] as i32 + b[0] as i32 + b[4] as i32 + 2) >> 2;
            let g = (a[1] as i32 + a[5] as i32 + b[1] as i32 + b[5] as i32 + 2) >> 2;
            let bl = (a[2] as i32 + a[6] as i32 + b[2] as i32 + b[6] as i32 + 2) >> 2;
            uv[2 * bx] = (128 + ((-26 * r - 87 * g + 113 * bl) >> 8)).clamp(16, 240) as u8;
            uv[2 * bx + 1] = (128 + ((112 * r - 102 * g - 10 * bl) >> 8)).clamp(16, 240) as u8;
        }
    }
    true
}

#[inline(always)]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    (16 + ((47 * r as i32 + 157 * g as i32 + 16 * b as i32 + 128) >> 8)).clamp(16, 235) as u8
}

#[cfg(windows)]
pub use win::{supported, H264Encoder};

#[cfg(not(windows))]
pub fn supported() -> bool {
    false
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::mem::ManuallyDrop;
    use std::sync::OnceLock;
    use windows::core::Interface;
    use windows::Win32::Foundation::VARIANT_BOOL;
    use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    const HNS: i64 = 10_000_000;
    /// Safety net: an IDR at least this often (frames), on top of the on-demand ones.
    const GOP_FRAMES: u32 = 600;

    fn pack(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | lo as u64
    }

    /// COM + Media Foundation lifetime of this thread. Declared first in the encoder, so it is
    /// dropped LAST (after every COM object has been released).
    struct Runtime {
        co: bool,
    }
    impl Runtime {
        fn start() -> Result<Self, String> {
            // S_OK / S_FALSE mean we own an init that must be balanced; RPC_E_CHANGED_MODE means the
            // thread already has COM (STA) and Media Foundation works on it just the same.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let co = hr.is_ok();
            if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                if co {
                    unsafe { CoUninitialize() };
                }
                return Err(format!("MFStartup: {e}"));
            }
            Ok(Runtime { co })
        }
    }
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
                if self.co {
                    CoUninitialize();
                }
            }
        }
    }

    pub struct H264Encoder {
        // drop order = declaration order: COM objects first, runtime last
        transform: IMFTransform,
        codec: Option<ICodecAPI>,
        out_sample: Option<IMFSample>,
        provides_samples: bool,
        nv12: Vec<u8>,
        params: Vec<u8>,
        w: u32,
        h: u32,
        fps: u32,
        /// presentation time of the next sample (hns); advances by the CURRENT frame duration
        ts: i64,
        _rt: Runtime,
    }

    fn var_u32(v: u32) -> VARIANT {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_UI4;
            inner.Anonymous.ulVal = v;
        }
        var
    }

    fn var_bool(b: bool) -> VARIANT {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BOOL;
            inner.Anonymous.boolVal = VARIANT_BOOL(if b { -1 } else { 0 });
        }
        var
    }

    fn e(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
        move |err| format!("{what}: {err}")
    }

    unsafe fn set_codec(codec: &Option<ICodecAPI>, api: &windows::core::GUID, v: VARIANT) {
        if let Some(c) = codec {
            // every one of these is a tuning knob: an encoder that refuses one still works
            let _ = c.SetValue(api, &v);
        }
    }

    impl H264Encoder {
        /// `w`/`h` must be even. Sets up the software H.264 MFT for low-latency, B-frame-free output.
        pub fn new(w: u32, h: u32, fps: u32, kbps: u32) -> Result<Self, String> {
            if w < 16 || h < 16 || w & 1 != 0 || h & 1 != 0 || w > 4096 || h > 4096 {
                return Err(format!("unsupported size {w}x{h}"));
            }
            let fps = fps.clamp(1, 60);
            let kbps = kbps.clamp(500, 50_000);
            let rt = Runtime::start()?;
            unsafe {
                let transform: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)
                    .map_err(e("create H.264 encoder"))?;

                let codec = transform.cast::<ICodecAPI>().ok();
                set_codec(&codec, &CODECAPI_AVLowLatencyMode, var_bool(true));
                set_codec(&codec, &CODECAPI_AVEncMPVDefaultBPictureCount, var_u32(0u32));
                set_codec(&codec, &CODECAPI_AVEncCommonRateControlMode, var_u32(1)); // peak-constrained VBR (measured: ~equal to the target on screen-like content; "quality" mode (3) ignores the bitrate)
                set_codec(&codec, &CODECAPI_AVEncCommonMaxBitRate, var_u32(kbps * 1500));
                set_codec(&codec, &CODECAPI_AVEncCommonMeanBitRate, var_u32(kbps * 1000));
                set_codec(&codec, &CODECAPI_AVEncMPVGOPSize, var_u32(GOP_FRAMES));
                set_codec(&codec, &CODECAPI_AVEncCommonQualityVsSpeed, var_u32(40u32)); // lean to speed

                let out = MFCreateMediaType().map_err(e("MFCreateMediaType"))?;
                out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("out major"))?;
                out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(e("out subtype"))?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, kbps * 1000).map_err(e("out bitrate"))?;
                out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(e("out interlace"))?;
                out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h)).map_err(e("out size"))?;
                out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1)).map_err(e("out fps"))?;
                out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).map_err(e("out par"))?;
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32).map_err(e("out profile"))?;
                transform.SetOutputType(0, &out, 0).map_err(e("SetOutputType"))?;

                let inp = MFCreateMediaType().map_err(e("MFCreateMediaType"))?;
                inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("in major"))?;
                inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(e("in subtype"))?;
                inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(e("in interlace"))?;
                inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h)).map_err(e("in size"))?;
                inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1)).map_err(e("in fps"))?;
                inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)).map_err(e("in par"))?;
                transform.SetInputType(0, &inp, 0).map_err(e("SetInputType"))?;

                // some knobs only stick once the types are set
                set_codec(&codec, &CODECAPI_AVEncCommonMeanBitRate, var_u32(kbps * 1000));

                let info = transform.GetOutputStreamInfo(0).map_err(e("GetOutputStreamInfo"))?;
                let provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                let out_sample = if provides_samples {
                    None
                } else {
                    let buf = MFCreateMemoryBuffer(info.cbSize.max(512 * 1024)).map_err(e("MFCreateMemoryBuffer"))?;
                    let s = MFCreateSample().map_err(e("MFCreateSample"))?;
                    s.AddBuffer(&buf).map_err(e("AddBuffer"))?;
                    Some(s)
                };

                // SPS+PPS from the negotiated output type, cached for IDRs that come without them
                let mut params = Vec::new();
                if let Ok(cur) = transform.GetOutputCurrentType(0) {
                    if let Ok(size) = cur.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                        let mut blob = vec![0u8; size as usize];
                        if cur.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None).is_ok() {
                            params = extract_params(&blob);
                        }
                    }
                }

                transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0).ok();
                transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(e("BEGIN_STREAMING"))?;
                transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(e("START_OF_STREAM"))?;

                Ok(H264Encoder {
                    transform,
                    codec,
                    out_sample,
                    provides_samples,
                    nv12: Vec::new(),
                    params,
                    w,
                    h,
                    fps,
                    ts: 0,
                    _rt: rt,
                })
            }
        }

        pub fn size(&self) -> (u32, u32) {
            (self.w, self.h)
        }
        pub fn fps(&self) -> u32 {
            self.fps
        }

        /// Follow a change of the capture rate without rebuilding the encoder (a rebuild would force an IDR
        /// for every viewer): sample durations use the new rate and the bitrate target is updated through
        /// the codec API (both are dynamic on the Microsoft MFT; a refusal just keeps the old target).
        pub fn set_rate(&mut self, fps: u32, kbps: u32) {
            self.fps = fps.clamp(1, 60);
            let kbps = kbps.clamp(500, 50_000);
            unsafe {
                set_codec(&self.codec, &CODECAPI_AVEncCommonMaxBitRate, var_u32(kbps * 1500));
                set_codec(&self.codec, &CODECAPI_AVEncCommonMeanBitRate, var_u32(kbps * 1000));
            }
        }

        /// Encode one RGBA frame (must be exactly `w*h*4` bytes). Appends the Annex-B access unit
        /// to `out` and returns whether it is a key frame; `Ok(None)` when the encoder needs more input.
        pub fn encode_into(&mut self, rgba: &[u8], force_key: bool, out: &mut Vec<u8>) -> Result<Option<bool>, String> {
            let (w, h) = (self.w as usize, self.h as usize);
            if rgba.len() != w * h * 4 {
                return Err("frame size does not match the encoder".into());
            }
            let mut nv12 = std::mem::take(&mut self.nv12);
            let ok = rgba_to_nv12(rgba, w, h, &mut nv12);
            let r = if ok { self.encode_nv12_into(&nv12, force_key, out) } else { Err("rgba->nv12 failed".to_string()) };
            self.nv12 = nv12;
            r
        }

        /// Convenience wrapper: `(is_key, annexb)`.
        pub fn encode(&mut self, rgba: &[u8], force_key: bool) -> Result<Option<(bool, Vec<u8>)>, String> {
            let mut v = Vec::new();
            Ok(self.encode_into(rgba, force_key, &mut v)?.map(|k| (k, v)))
        }

        /// Same, for a ready NV12 buffer (`w*h*3/2` bytes) - the entry point a GPU path would use.
        pub fn encode_nv12_into(&mut self, nv12: &[u8], force_key: bool, out: &mut Vec<u8>) -> Result<Option<bool>, String> {
            if nv12.len() != (self.w as usize * self.h as usize) * 3 / 2 {
                return Err("nv12 size does not match the encoder".into());
            }
            unsafe {
                if force_key {
                    set_codec(&self.codec, &CODECAPI_AVEncVideoForceKeyFrame, var_u32(1u32));
                }
                let buf = MFCreateMemoryBuffer(nv12.len() as u32).map_err(e("MFCreateMemoryBuffer"))?;
                let mut p: *mut u8 = std::ptr::null_mut();
                buf.Lock(&mut p, None, None).map_err(e("Lock"))?;
                std::ptr::copy_nonoverlapping(nv12.as_ptr(), p, nv12.len());
                buf.Unlock().map_err(e("Unlock"))?;
                buf.SetCurrentLength(nv12.len() as u32).map_err(e("SetCurrentLength"))?;
                let sample = MFCreateSample().map_err(e("MFCreateSample"))?;
                sample.AddBuffer(&buf).map_err(e("AddBuffer"))?;
                let dur = HNS / self.fps as i64;
                sample.SetSampleTime(self.ts).map_err(e("SetSampleTime"))?;
                sample.SetSampleDuration(dur).map_err(e("SetSampleDuration"))?;
                self.ts += dur;
                self.transform.ProcessInput(0, &sample, 0).map_err(e("ProcessInput"))?;
            }
            self.drain(out)
        }

        fn drain(&mut self, out: &mut Vec<u8>) -> Result<Option<bool>, String> {
            let start = out.len();
            let mut got = false;
            unsafe {
                loop {
                    let mut buf = MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: ManuallyDrop::new(if self.provides_samples { None } else { self.out_sample.clone() }),
                        dwStatus: 0,
                        pEvents: ManuallyDrop::new(None),
                    };
                    let mut status = 0u32;
                    let res = self.transform.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
                    let sample = ManuallyDrop::take(&mut buf.pSample);
                    let _events = ManuallyDrop::take(&mut buf.pEvents);
                    match res {
                        Ok(()) => {
                            if let Some(s) = sample {
                                let mb = s.ConvertToContiguousBuffer().map_err(e("ConvertToContiguousBuffer"))?;
                                let mut p: *mut u8 = std::ptr::null_mut();
                                let mut len = 0u32;
                                mb.Lock(&mut p, None, Some(&mut len)).map_err(e("Lock out"))?;
                                out.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
                                let _ = mb.Unlock();
                                got = true;
                                if self.provides_samples {
                                    // the MFT allocated it: nothing to reuse
                                } else {
                                    let _ = mb.SetCurrentLength(0);
                                }
                            }
                        }
                        Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                        Err(err) => return Err(format!("ProcessOutput: {err}")),
                    }
                }
            }
            if !got {
                return Ok(None);
            }
            // work on the bytes of this access unit only
            let mut au = out.split_off(start);
            let fresh = extract_params(&au);
            if !fresh.is_empty() && has_nal(&au, NAL_SPS) && has_nal(&au, NAL_PPS) {
                self.params = fresh;
            }
            ensure_params(&mut au, &self.params);
            let key = is_key_frame(&au);
            out.extend_from_slice(&au);
            Ok(Some(key))
        }
    }

    /// Can this machine encode H.264 with the Microsoft MFT? Probed once (on a throw-away thread so
    /// COM/MF state never leaks into the caller); false on Windows N without the Media Feature Pack.
    pub fn supported() -> bool {
        static OK: OnceLock<bool> = OnceLock::new();
        *OK.get_or_init(|| {
            std::thread::Builder::new()
                .name("zakilink-h264-probe".into())
                .spawn(|| {
                    let Ok(mut enc) = H264Encoder::new(320, 180, 15, 1500) else { return false };
                    let frame = vec![128u8; 320 * 180 * 4];
                    // two frames: proves the whole path (convert, ProcessInput, ProcessOutput) works
                    for i in 0..4 {
                        if enc.encode(&frame, i == 0).is_err() {
                            return false;
                        }
                    }
                    true
                })
                .ok()
                .and_then(|h| h.join().ok())
                .unwrap_or(false)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, rgb: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect()
    }
    fn near(a: u8, b: i32, tol: i32) -> bool {
        (a as i32 - b).abs() <= tol
    }

    #[test]
    fn nv12_known_colors() {
        let mut dst = Vec::new();
        // (rgb, Y, U, V) for BT.709 limited range
        for (rgb, y, u, v) in [
            ([0, 0, 0], 16, 128, 128),
            ([255, 255, 255], 235, 128, 128),
            ([255, 0, 0], 63, 102, 240),
            ([0, 255, 0], 173, 42, 26),
            ([0, 0, 255], 32, 240, 118),
        ] {
            assert!(rgba_to_nv12(&solid(4, 4, rgb), 4, 4, &mut dst));
            assert_eq!(dst.len(), 4 * 4 * 3 / 2);
            assert!(near(dst[0], y, 2), "Y of {rgb:?}: {} vs {y}", dst[0]);
            assert!(near(dst[16], u, 3), "U of {rgb:?}: {} vs {u}", dst[16]);
            assert!(near(dst[17], v, 3), "V of {rgb:?}: {} vs {v}", dst[17]);
            assert!(dst[..16].iter().all(|&p| p == dst[0]));
        }
    }

    #[test]
    fn nv12_rejects_odd_or_short_input() {
        let mut dst = Vec::new();
        assert!(!rgba_to_nv12(&solid(3, 4, [1, 2, 3]), 3, 4, &mut dst));
        assert!(!rgba_to_nv12(&solid(4, 3, [1, 2, 3]), 4, 3, &mut dst));
        assert!(!rgba_to_nv12(&[0u8; 8], 4, 4, &mut dst));
        assert!(!rgba_to_nv12(&[], 0, 0, &mut dst));
    }

    #[test]
    fn nv12_chroma_averages_the_2x2_block() {
        // left column black, right column white -> chroma neutral, luma per pixel
        let mut src = Vec::new();
        for _ in 0..2 {
            src.extend_from_slice(&[0, 0, 0, 255, 255, 255, 255, 255]);
        }
        let mut dst = Vec::new();
        assert!(rgba_to_nv12(&src, 2, 2, &mut dst));
        assert_eq!(&dst[..4], &[16, 235, 16, 235]);
        assert!(near(dst[4], 128, 2) && near(dst[5], 128, 2));
    }

    #[test]
    fn even_rounding() {
        assert_eq!(even(1441), 1440);
        assert_eq!(even(810), 810);
        assert_eq!(even(811), 810);
        assert_eq!(even(1), 2);
        assert_eq!(even(0), 2);
        assert_eq!(even(3), 2);
    }

    #[test]
    fn bitrate_is_clamped() {
        assert_eq!(bitrate_kbps(320, 180, 15), 1500);
        assert_eq!(bitrate_kbps(7680, 4320, 60), 12000);
        let mid = bitrate_kbps(1440, 810, 24);
        assert!((1500..=12000).contains(&mid), "{mid}");
    }

    fn nal(t: u8, body: usize, long_start: bool) -> Vec<u8> {
        let mut v = if long_start { vec![0, 0, 0, 1] } else { vec![0, 0, 1] };
        v.push(0x60 | t);
        v.extend(std::iter::repeat(0xAB).take(body));
        v
    }

    #[test]
    fn annexb_key_detection() {
        let mut idr = nal(NAL_SPS, 5, true);
        idr.extend(nal(NAL_PPS, 3, false));
        idr.extend(nal(NAL_IDR, 40, true));
        assert!(is_key_frame(&idr));
        assert!(has_nal(&idr, NAL_SPS) && has_nal(&idr, NAL_PPS));

        let mut p = nal(NAL_AUD, 1, true);
        p.extend(nal(1, 40, true)); // non-IDR slice
        assert!(!is_key_frame(&p));
        assert!(!is_key_frame(&[]));
        assert!(!is_key_frame(&[0, 0, 1])); // start code with no NAL after it
        assert!(!is_key_frame(&[1, 2, 3, 4, 5]));
    }

    #[test]
    fn params_are_inserted_into_bare_idrs_after_the_aud() {
        let mut params = nal(NAL_SPS, 5, true);
        params.extend(nal(NAL_PPS, 3, true));
        let mut au = nal(NAL_AUD, 1, true);
        au.extend(nal(NAL_IDR, 20, true));
        ensure_params(&mut au, &params);
        let mut order = Vec::new();
        for_each_nal(&au, |t, _, _| order.push(t));
        assert_eq!(order, vec![NAL_AUD, NAL_SPS, NAL_PPS, NAL_IDR]);

        // already complete: untouched; non-key: untouched
        let before = au.clone();
        ensure_params(&mut au, &params);
        assert_eq!(au, before);
        let mut p = nal(1, 10, true);
        let pc = p.clone();
        ensure_params(&mut p, &params);
        assert_eq!(p, pc);
    }

    #[test]
    fn extract_params_keeps_only_sps_and_pps() {
        let mut au = nal(NAL_SPS, 4, true);
        au.extend(nal(NAL_PPS, 2, true));
        au.extend(nal(NAL_IDR, 30, true));
        let p = extract_params(&au);
        let mut order = Vec::new();
        for_each_nal(&p, |t, _, _| order.push(t));
        assert_eq!(order, vec![NAL_SPS, NAL_PPS]);
    }

    struct Bits<'a> {
        d: &'a [u8],
        pos: usize,
    }
    impl Bits<'_> {
        fn bit(&mut self) -> Option<u32> {
            let b = *self.d.get(self.pos / 8)?;
            self.pos += 1;
            Some(((b >> (7 - (self.pos - 1) % 8)) & 1) as u32)
        }
        fn u(&mut self, n: u32) -> Option<u32> {
            let mut v = 0;
            for _ in 0..n {
                v = (v << 1) | self.bit()?;
            }
            Some(v)
        }
        fn ue(&mut self) -> Option<u32> {
            let mut zeros = 0;
            while self.bit()? == 0 {
                zeros += 1;
                if zeros > 31 {
                    return None;
                }
            }
            Some((1u32 << zeros) - 1 + self.u(zeros)?)
        }
    }

    /// Minimal SPS reader (High profile without scaling lists, as the MFT emits): the VUI colour
    /// description (primaries, transfer, matrix) when the stream carries one.
    fn sps_colour(annexb: &[u8]) -> Option<(u32, u32, u32)> {
        let mut raw: Option<Vec<u8>> = None;
        for_each_nal(annexb, |t, s, e| {
            if t == NAL_SPS && raw.is_none() {
                if let Some(p) = annexb[s..e].iter().position(|&b| b == 1) {
                    raw = Some(annexb[s + p + 2..e].to_vec()); // after the start code and the NAL header byte
                }
            }
        });
        // drop emulation-prevention bytes (00 00 03)
        let mut d = Vec::new();
        for &b in raw?.iter() {
            let n = d.len();
            if b == 3 && n >= 2 && d[n - 1] == 0 && d[n - 2] == 0 {
                continue;
            }
            d.push(b);
        }
        let mut r = Bits { d: &d, pos: 0 };
        let profile = r.u(8)?;
        r.u(16)?; // constraint flags + level
        r.ue()?; // sps id
        if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
            if r.ue()? == 3 {
                r.u(1)?;
            }
            r.ue()?;
            r.ue()?;
            r.u(1)?;
            if r.u(1)? == 1 {
                return None; // scaling matrices: not produced by this MFT
            }
        }
        r.ue()?; // log2_max_frame_num - 4
        match r.ue()? {
            0 => {
                r.ue()?;
            }
            1 => return None,
            _ => {}
        }
        r.ue()?; // max_num_ref_frames
        r.u(1)?;
        r.ue()?;
        r.ue()?;
        if r.u(1)? == 0 {
            r.u(1)?;
        }
        r.u(1)?;
        if r.u(1)? == 1 {
            for _ in 0..4 {
                r.ue()?;
            }
        }
        if r.u(1)? == 0 {
            return None; // no VUI at all
        }
        if r.u(1)? == 1 && r.u(8)? == 255 {
            r.u(32)?;
        }
        if r.u(1)? == 1 {
            r.u(1)?;
        }
        if r.u(1)? == 0 {
            return None; // no video_signal_type
        }
        r.u(4)?; // video_format + full_range
        if r.u(1)? == 0 {
            return None; // no colour_description
        }
        Some((r.u(8)?, r.u(8)?, r.u(8)?))
    }

    // ---- real encoder (Windows Media Foundation): cargo test h264 -- --ignored --nocapture ----

    #[cfg(windows)]
    mod real {
        use super::super::*;
        use std::io::Write;
        use std::time::Instant;

        /// Moving gradient + a band of text-like noise, so both smooth and busy areas exist.
        fn synth(w: usize, h: usize, n: usize, out: &mut Vec<u8>) {
            out.resize(w * h * 4, 255);
            let mut seed = 0x1234_5678u32 ^ (n as u32).wrapping_mul(2654435761);
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    let (r, g, b);
                    if y > h / 3 && y < h / 3 + h / 6 {
                        // "text": mostly white with dark strokes that scroll
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        let stroke = ((x + n * 3) / 3 + y / 5) % 7 < 2 && (seed >> 28) < 12;
                        let v = if stroke { 20 } else { 245 };
                        r = v; g = v; b = v;
                    } else {
                        r = ((x + n * 4) * 255 / w) as u8;
                        g = ((y + n * 2) * 255 / h) as u8;
                        b = (((x + y) / 2 + n) & 255) as u8;
                    }
                    out[i] = r; out[i + 1] = g; out[i + 2] = b; out[i + 3] = 255;
                }
            }
        }

        struct Stats {
            avg_ms: f64,
            avg_convert_ms: f64,
            avg_kbps: f64,
            key_frames: usize,
        }

        fn run(w: u32, h: u32, fps: u32, kbps: u32, name: &str, frames: usize) -> Stats {
            // the streams are consumed by app/test/run-edge.mjs (H264_OUT defaults to the same folder)
            let dir_buf = std::env::temp_dir().join("zakilink-h264-out");
            let dir = dir_buf.as_path();
            std::fs::create_dir_all(dir).unwrap();
            let mut enc = H264Encoder::new(w, h, fps, kbps).expect("encoder");
            let mut rgba = Vec::new();
            let mut raw = std::fs::File::create(dir.join(format!("{name}.h264"))).unwrap();
            let mut framed = std::fs::File::create(dir.join(format!("{name}.frames"))).unwrap();
            let (mut total, mut conv, mut bytes, mut keys, mut seq) = (0.0f64, 0.0f64, 0usize, 0usize, 0u32);
            let mut first_ok = false;
            let mut forced_at: Option<usize> = None;
            let mut last_key_before_force = 0usize;
            for n in 0..frames {
                synth(w as usize, h as usize, n, &mut rgba);
                let force = n == 0 || n == 60;
                let t0 = Instant::now();
                let mut nv = Vec::new();
                rgba_to_nv12(&rgba, w as usize, h as usize, &mut nv);
                conv += t0.elapsed().as_secs_f64() * 1000.0;
                let t1 = Instant::now();
                let r = enc.encode(&rgba, force).expect("encode");
                total += t1.elapsed().as_secs_f64() * 1000.0;
                let Some((key, au)) = r else { continue };
                if !first_ok {
                    assert_eq!(&au[..4], &[0, 0, 0, 1], "first output must start with an Annex-B start code");
                    let mut types = Vec::new();
                    for_each_nal(&au, |t, _, _| types.push(t));
                    assert!(types.contains(&NAL_SPS), "first access unit has no SPS: {types:?}");
                    assert!(types.contains(&NAL_PPS), "first access unit has no PPS: {types:?}");
                    assert!(types.contains(&NAL_IDR), "first access unit is not an IDR: {types:?}");
                    println!("[h264 {name}] SPS VUI colour description (primaries, transfer, matrix): {:?} (1,1,1 = BT.709)", super::sps_colour(&au));
                    first_ok = true;
                }
                if key {
                    keys += 1;
                    assert!(has_nal(&au, NAL_SPS) && has_nal(&au, NAL_PPS), "IDR #{keys} (frame {n}) lacks SPS/PPS");
                    if n >= 60 && forced_at.is_none() {
                        forced_at = Some(n);
                    }
                    if n < 60 {
                        last_key_before_force = n;
                    }
                }
                bytes += au.len();
                raw.write_all(&au).unwrap();
                let mut msg = vec![0, 0, 0, 0, 5, key as u8];
                msg.extend_from_slice(&seq.to_be_bytes());
                msg.extend_from_slice(&au);
                seq += 1;
                framed.write_all(&(msg.len() as u32).to_be_bytes()).unwrap();
                framed.write_all(&msg).unwrap();
            }
            assert!(first_ok, "no output at all");
            let at = forced_at.expect("no key frame after the forced one");
            assert!(at <= 61, "forced key frame arrived at frame {at}, expected within 1 frame of 60 (last natural key at {last_key_before_force})");
            let secs = frames as f64 / fps as f64;
            let st = Stats {
                avg_ms: total / frames as f64,
                avg_convert_ms: conv / frames as f64,
                avg_kbps: bytes as f64 * 8.0 / 1000.0 / secs,
                key_frames: keys,
            };
            println!(
                "[h264 {name}] {w}x{h}@{fps} target {kbps} kbps: encode {:.2} ms/frame (+ rgba->nv12 {:.2} ms), {:.0} kbps actual, {} key frames, {} bytes -> {}",
                st.avg_ms, st.avg_convert_ms, st.avg_kbps, st.key_frames, bytes, dir.join(format!("{name}.h264")).display()
            );
            st
        }

        #[test]
        #[ignore]
        fn encoder_probe() {
            assert!(supported(), "H.264 MFT is not available on this machine");
        }

        #[test]
        #[ignore]
        fn encoder_smoke_1080p() {
            run(1920, 1080, 30, bitrate_kbps(1920, 1080, 30), "test", 120);
        }

        #[test]
        #[ignore]
        fn encoder_smoke_balanced_1440x810() {
            let st = run(1440, 810, 24, bitrate_kbps(1440, 810, 24), "balanced", 120);
            println!("[h264 gate] balanced 1440x810@24: {:.2} ms/frame (limit ~25)", st.avg_ms);
        }

        #[test]
        #[ignore]
        fn encoder_smoke_360p() {
            run(640, 360, 24, 1500, "test640", 120);
        }
    }
}
