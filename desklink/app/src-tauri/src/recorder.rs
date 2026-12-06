//! Recording the session on THIS PC (the host), only when its owner switched that on in Settings, only while every viewer is
//! showing a "this session is being recorded" bar (the page decides that: see ui/rec-gate.js), never the secure desktop.
//!
//! What is written: the JPEG pictures that are being sent to the viewers anyway (no re-encoding, no extra CPU), at most `fps`
//! per second, as Motion-JPEG inside a plain AVI file (VLC and the Windows player open it; no codec to install). Nothing else:
//! no sound, no keys, no clipboard. A still screen costs almost nothing: the gaps are "repeat the last picture" chunks of 8 bytes.
//!
//! Where: `<LocalAppData>\ZakiLink\recordings\<date>_<time>_<viewer>_<n>.avi` (the Windows account that runs the app and the
//! administrators can open it; there is no command in the protocol to list or fetch it, so a viewer never gets the file from here).
//! A session is cut into segments (default 10 minutes, or earlier when the picture size changes); the folder is kept under a
//! total size cap (default 2 GB, oldest files are deleted first). While a segment is written it is `*.avi.part`; a crash leaves a
//! `.part` that the next start finalises (`repair_dir`): the index is rebuilt from the chunks that were completely written.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const MIN_FPS: u32 = 1;
pub const MAX_FPS: u32 = 5;

// ---------------------------------------------------------------- the AVI layout (fixed headers, one video stream)
const OFF_RIFF_SIZE: u64 = 4;
const OFF_AVIH: u64 = 32; // data of the 'avih' chunk
const OFF_STRH: u64 = 108; // data of the 'strh' chunk
const OFF_STRF: u64 = 172; // data of the 'strf' chunk (BITMAPINFOHEADER)
const OFF_MOVI_SIZE: u64 = 216;
const OFF_MOVI_TAG: u64 = 220; // chunk offsets in idx1 are relative to this
const OFF_CHUNKS: u64 = 224;

fn u32le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

fn header(w: u32, h: u32, fps: u32) -> Vec<u8> {
    let mut b: Vec<u8> = Vec::with_capacity(OFF_CHUNKS as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&u32le(0)); // patched at the end
    b.extend_from_slice(b"AVI ");
    b.extend_from_slice(b"LIST");
    b.extend_from_slice(&u32le(192));
    b.extend_from_slice(b"hdrl");
    b.extend_from_slice(b"avih");
    b.extend_from_slice(&u32le(56));
    for v in [1_000_000 / fps, 0, 0, 0x10 /* has index */, 0, 0, 1, 0, w, h, 0, 0, 0, 0] {
        b.extend_from_slice(&u32le(v));
    }
    b.extend_from_slice(b"LIST");
    b.extend_from_slice(&u32le(116));
    b.extend_from_slice(b"strl");
    b.extend_from_slice(b"strh");
    b.extend_from_slice(&u32le(56));
    b.extend_from_slice(b"vids");
    b.extend_from_slice(b"MJPG");
    for v in [0, 0, 0, 1, fps, 0, 0, 0, 0xFFFF_FFFF, 0] {
        b.extend_from_slice(&u32le(v));
    }
    b.extend_from_slice(&0i16.to_le_bytes());
    b.extend_from_slice(&0i16.to_le_bytes());
    b.extend_from_slice(&(w.min(32767) as i16).to_le_bytes());
    b.extend_from_slice(&(h.min(32767) as i16).to_le_bytes());
    b.extend_from_slice(b"strf");
    b.extend_from_slice(&u32le(40));
    b.extend_from_slice(&u32le(40));
    b.extend_from_slice(&u32le(w));
    b.extend_from_slice(&u32le(h));
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(b"MJPG");
    b.extend_from_slice(&u32le(w * h * 3));
    for v in [0, 0, 0, 0] {
        b.extend_from_slice(&u32le(v));
    }
    b.extend_from_slice(b"LIST");
    b.extend_from_slice(&u32le(4)); // patched at the end
    b.extend_from_slice(b"movi");
    debug_assert_eq!(b.len() as u64, OFF_CHUNKS);
    b
}

/// Pixel size of a JPEG from its first start-of-frame marker (None when it is not (yet) a readable JPEG).
pub fn jpeg_dims(d: &[u8]) -> Option<(u32, u32)> {
    if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= d.len() {
        if d[i] != 0xFF {
            return None;
        }
        let m = d[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        if (0xD0..=0xD9).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            if i + 9 > d.len() {
                return None;
            }
            let h = u16::from_be_bytes([d[i + 5], d[i + 6]]) as u32;
            let w = u16::from_be_bytes([d[i + 7], d[i + 8]]) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += 2 + len;
    }
    None
}

// ---------------------------------------------------------------- the writer
pub struct AviWriter {
    f: File,
    w: u32,
    h: u32,
    fps: u32,
    frames: u32,
    max_chunk: u32,
    entries: Vec<(u32, u32)>, // (offset from the 'movi' tag, size) of every chunk (an empty chunk = repeat the last picture)
    end: u64,                 // where the next chunk goes
}

impl AviWriter {
    pub fn create(path: &Path, w: u32, h: u32, fps: u32) -> std::io::Result<Self> {
        let mut f = OpenOptions::new().create_new(true).read(true).write(true).open(path)?;
        f.write_all(&header(w, h, fps))?;
        Ok(Self { f, w, h, fps, frames: 0, max_chunk: 0, entries: Vec::new(), end: OFF_CHUNKS })
    }

    /// Open a file that was not finished (a crash): keep every chunk that is complete, drop the rest.
    pub fn resume(path: &Path) -> std::io::Result<Self> {
        let mut f = OpenOptions::new().read(true).write(true).open(path)?;
        let len = f.metadata()?.len();
        let mut head = vec![0u8; OFF_CHUNKS as usize];
        f.read_exact(&mut head).map_err(|_| bad("short header"))?;
        if &head[0..4] != b"RIFF" || &head[8..12] != b"AVI " || &head[220..224] != b"movi" {
            return Err(bad("not our AVI"));
        }
        let rd = |o: usize| u32::from_le_bytes([head[o], head[o + 1], head[o + 2], head[o + 3]]);
        let (w, h, fps) = (rd(OFF_STRF as usize + 4), rd(OFF_STRF as usize + 8), rd(OFF_STRH as usize + 24).max(1));
        let mut me = Self { f, w, h, fps, frames: 0, max_chunk: 0, entries: Vec::new(), end: OFF_CHUNKS };
        let mut pos = OFF_CHUNKS;
        loop {
            if pos + 8 > len {
                break;
            }
            me.f.seek(SeekFrom::Start(pos))?;
            let mut ch = [0u8; 8];
            me.f.read_exact(&mut ch)?;
            let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
            let padded = u64::from(size) + u64::from(size & 1);
            if &ch[0..4] != b"00dc" || pos + 8 + padded > len {
                break; // an index, garbage or a chunk cut in half: the good part ends here
            }
            me.entries.push(((pos - OFF_MOVI_TAG) as u32, size));
            me.max_chunk = me.max_chunk.max(size);
            me.frames += 1;
            pos += 8 + padded;
        }
        me.end = pos;
        me.f.set_len(pos)?;
        Ok(me)
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }
    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }
    pub fn bytes(&self) -> u64 {
        self.end
    }

    fn chunk(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.f.seek(SeekFrom::Start(self.end))?;
        let mut buf = Vec::with_capacity(data.len() + 9);
        buf.extend_from_slice(b"00dc");
        buf.extend_from_slice(&u32le(data.len() as u32));
        buf.extend_from_slice(data);
        if data.len() & 1 == 1 {
            buf.push(0);
        }
        self.f.write_all(&buf)?;
        self.entries.push(((self.end - OFF_MOVI_TAG) as u32, data.len() as u32));
        self.end += buf.len() as u64;
        self.frames += 1;
        self.max_chunk = self.max_chunk.max(data.len() as u32);
        Ok(())
    }

    pub fn push_frame(&mut self, jpeg: &[u8]) -> std::io::Result<()> {
        self.chunk(jpeg)
    }
    /// "show the last picture again for one more tick" (nothing changed on the screen)
    pub fn push_repeat(&mut self) -> std::io::Result<()> {
        self.chunk(&[])
    }

    /// Write the index and fix every size. Returns the final file size.
    pub fn finish(mut self) -> std::io::Result<u64> {
        let mut idx = Vec::with_capacity(8 + self.entries.len() * 16);
        idx.extend_from_slice(b"idx1");
        idx.extend_from_slice(&u32le(self.entries.len() as u32 * 16));
        for (off, size) in &self.entries {
            idx.extend_from_slice(b"00dc");
            idx.extend_from_slice(&u32le(if *size > 0 { 0x10 } else { 0 }));
            idx.extend_from_slice(&u32le(*off));
            idx.extend_from_slice(&u32le(*size));
        }
        self.f.seek(SeekFrom::Start(self.end))?;
        self.f.write_all(&idx)?;
        let total = self.end + idx.len() as u64;
        let patch = |f: &mut File, at: u64, v: u32| -> std::io::Result<()> {
            f.seek(SeekFrom::Start(at))?;
            f.write_all(&u32le(v))
        };
        patch(&mut self.f, OFF_RIFF_SIZE, (total - 8) as u32)?;
        patch(&mut self.f, OFF_MOVI_SIZE, (self.end - OFF_MOVI_TAG) as u32)?;
        patch(&mut self.f, OFF_AVIH + 4, self.max_chunk.saturating_mul(self.fps))?; // max bytes per second
        patch(&mut self.f, OFF_AVIH + 16, self.frames)?;
        patch(&mut self.f, OFF_AVIH + 28, self.max_chunk)?;
        patch(&mut self.f, OFF_STRH + 32, self.frames)?;
        patch(&mut self.f, OFF_STRH + 36, self.max_chunk)?;
        self.f.set_len(total)?;
        self.f.sync_all()?;
        Ok(total)
    }
}

fn bad(m: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string())
}

// ---------------------------------------------------------------- names and the folder
/// (year, month, day) of a day count since 1970-01-01 (the civil-from-days algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `20261206_153000` (UTC: a file name must not depend on the clock settings of the PC)
pub fn stamp(unix_s: u64) -> String {
    let (y, mo, d) = civil((unix_s / 86_400) as i64);
    let s = unix_s % 86_400;
    format!("{y:04}{mo:02}{d:02}_{:02}{:02}{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn clean_label(l: &str) -> String {
    let s: String = l.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
    if s.is_empty() { "viewer".into() } else { s }
}

/// Delete the oldest finished recordings until the folder is within `max_total` bytes. The newest one always stays.
pub fn prune_dir(dir: &Path, max_total: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(String, PathBuf, u64)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".avi"))
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.path(), e.metadata().ok()?.len())))
        .collect();
    files.sort(); // names start with the date: oldest first
    let mut total: u64 = files.iter().map(|f| f.2).sum();
    while total > max_total && files.len() > 1 {
        let (_, path, size) = files.remove(0);
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

/// Finish every `*.avi.part` left by a crash or a kill (not the one being written: call it before recording starts).
pub fn repair_dir(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if !p.to_string_lossy().ends_with(".avi.part") {
            continue;
        }
        let done = AviWriter::resume(&p).and_then(|w| if w.frames() == 0 { Err(bad("empty")) } else { w.finish() });
        if done.is_ok() {
            let fin = PathBuf::from(p.to_string_lossy().trim_end_matches(".part").to_string());
            if std::fs::rename(&p, fin).is_ok() {
                n += 1;
            }
        } else {
            let _ = std::fs::remove_file(&p); // nothing worth keeping in it
        }
    }
    n
}

// ---------------------------------------------------------------- the session recorder
#[derive(Clone)]
pub struct Cfg {
    pub dir: PathBuf,
    pub label: String,
    pub fps: u32,
    pub segment_secs: u64,
    pub max_total: u64,
}

struct Segment {
    w: AviWriter,
    part: PathBuf,
    start_ms: u64,
}

pub struct Recorder {
    cfg: Cfg,
    now_ms: Box<dyn Fn() -> u64 + Send>,
    unix_s: Box<dyn Fn() -> u64 + Send>,
    seg: Option<Segment>,
    seq: u32,
    pub finished: u32,
}

impl Recorder {
    pub fn new(cfg: Cfg, now_ms: Box<dyn Fn() -> u64 + Send>, unix_s: Box<dyn Fn() -> u64 + Send>) -> std::io::Result<Self> {
        std::fs::create_dir_all(&cfg.dir)?;
        repair_dir(&cfg.dir);
        Ok(Self { cfg, now_ms, unix_s, seg: None, seq: 0, finished: 0 })
    }

    fn close_segment(&mut self) -> std::io::Result<()> {
        if let Some(s) = self.seg.take() {
            s.w.finish()?;
            let fin = PathBuf::from(s.part.to_string_lossy().trim_end_matches(".part").to_string());
            std::fs::rename(&s.part, fin)?;
            self.finished += 1;
            prune_dir(&self.cfg.dir, self.cfg.max_total);
        }
        Ok(())
    }

    /// Offer one JPEG picture. Ok(true) = written, Ok(false) = skipped (too soon after the last one, or not a readable JPEG).
    pub fn push(&mut self, jpeg: &[u8]) -> std::io::Result<bool> {
        let Some((w, h)) = jpeg_dims(jpeg) else { return Ok(false) };
        let now = (self.now_ms)();
        let rotate = self.seg.as_ref().map(|s| s.w.size() != (w, h) || now.saturating_sub(s.start_ms) >= self.cfg.segment_secs * 1000);
        if rotate == Some(true) {
            self.close_segment()?;
        }
        if self.seg.is_none() {
            self.seq += 1;
            let name = format!("{}_{}_{:02}.avi.part", stamp((self.unix_s)()), clean_label(&self.cfg.label), self.seq);
            let part = self.cfg.dir.join(name);
            let writer = AviWriter::create(&part, w, h, self.cfg.fps)?;
            self.seg = Some(Segment { w: writer, part, start_ms: now });
        }
        let fps = u64::from(self.cfg.fps);
        let seg = self.seg.as_mut().expect("segment");
        let idx = (now.saturating_sub(seg.start_ms) * fps / 1000) as u32;
        let res = (|| {
            if seg.w.frames() > idx {
                return Ok(false); // faster than the rate: this one is not needed
            }
            while seg.w.frames() < idx {
                seg.w.push_repeat()?;
            }
            seg.w.push_frame(jpeg)?;
            Ok(true)
        })();
        if res.is_err() {
            let _ = self.close_segment(); // keep what is on the disk
        }
        res
    }

    pub fn stop(&mut self) -> std::io::Result<()> {
        self.close_segment()
    }

    pub fn bytes_now(&self) -> u64 {
        self.seg.as_ref().map(|s| s.w.bytes()).unwrap_or(0)
    }
}

// ---------------------------------------------------------------- the one recorder of the app (commands in main.rs)
static REC: Mutex<Option<Recorder>> = Mutex::new(None);
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

pub fn default_dir() -> Option<PathBuf> {
    crate::audit::app_dir().map(|d| d.join("recordings"))
}

pub fn start(label: &str, fps: u32, segment_min: u32, max_mb: u32) -> Result<PathBuf, String> {
    let dir = default_dir().ok_or("no folder")?;
    let cfg = Cfg {
        dir: dir.clone(),
        label: label.to_string(),
        fps: fps.clamp(MIN_FPS, MAX_FPS),
        segment_secs: u64::from(segment_min.clamp(1, 60)) * 60,
        max_total: u64::from(max_mb.clamp(100, 102_400)) * 1024 * 1024,
    };
    let t0 = std::time::Instant::now();
    let rec = Recorder::new(
        cfg,
        Box::new(move || t0.elapsed().as_millis() as u64),
        Box::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)),
    )
    .map_err(|e| e.to_string())?;
    let mut g = REC.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut old) = g.take() {
        let _ = old.stop();
    }
    LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *g = Some(rec);
    Ok(dir)
}

pub fn frame(jpeg: &[u8]) -> Result<(), String> {
    let mut g = REC.lock().unwrap_or_else(|e| e.into_inner());
    let Some(r) = g.as_mut() else { return Ok(()) };
    if let Err(e) = r.push(jpeg) {
        *g = None; // a disk that cannot be written: stop for good (the page is told by the status)
        *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = e.to_string();
        return Err(e.to_string());
    }
    Ok(())
}

pub fn stop() -> Result<(), String> {
    let mut g = REC.lock().unwrap_or_else(|e| e.into_inner());
    match g.take() {
        Some(mut r) => r.stop().map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// (recording, finished segments, bytes of the segment being written, last error or "")
pub fn status() -> (bool, u32, u64, String) {
    let g = REC.lock().unwrap_or_else(|e| e.into_inner());
    let err = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match g.as_ref() {
        Some(r) => (true, r.finished, r.bytes_now(), err),
        None => (false, 0, 0, err),
    }
}

#[cfg(windows)]
pub fn open_folder() -> Result<(), String> {
    let dir = default_dir().ok_or("no folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let root = std::env::var_os("SystemRoot").ok_or("no SystemRoot")?;
    std::process::Command::new(std::path::Path::new(&root).join("explorer.exe")).arg(&dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn open_folder() -> Result<(), String> {
    Err("unsupported".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    static N: AtomicU64 = AtomicU64::new(0);
    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("zl-rec-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// a JPEG-looking blob: SOI, an APP0, SOF0 with the size, some bytes, EOI
    fn jpg(w: u16, h: u16, extra: usize) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        v.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        v.extend(std::iter::repeat(0x55).take(extra));
        v.extend_from_slice(&[0xFF, 0xD9]);
        v
    }

    struct Parsed {
        riff_size: u32,
        file_len: u64,
        avih_frames: u32,
        strh_len: u32,
        w: u32,
        h: u32,
        fps: u32,
        chunks: Vec<(u64, u32)>, // (offset from the movi tag, size)
        idx: Vec<(u32, u32, u32)>, // (flags, offset, size)
        movi_size: u32,
    }

    fn parse(path: &Path) -> Parsed {
        let d = std::fs::read(path).unwrap();
        let rd = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        assert_eq!(&d[0..4], b"RIFF");
        assert_eq!(&d[8..12], b"AVI ");
        assert_eq!(&d[12..16], b"LIST");
        assert_eq!(&d[20..24], b"hdrl");
        assert_eq!(&d[24..28], b"avih");
        assert_eq!(&d[88..92], b"LIST");
        assert_eq!(&d[96..100], b"strl");
        assert_eq!(&d[100..104], b"strh");
        assert_eq!(&d[164..168], b"strf");
        assert_eq!(&d[212..216], b"LIST");
        assert_eq!(&d[220..224], b"movi");
        let movi_size = rd(216);
        let end_chunks = 220 + movi_size as usize;
        let mut chunks = Vec::new();
        let mut pos = 224usize;
        while pos < end_chunks {
            assert_eq!(&d[pos..pos + 4], b"00dc", "a chunk at {pos}");
            let size = rd(pos + 4);
            chunks.push(((pos - 220) as u64, size));
            pos += 8 + size as usize + (size as usize & 1);
        }
        assert_eq!(pos, end_chunks, "the chunks end exactly where the movi list says");
        assert_eq!(&d[end_chunks..end_chunks + 4], b"idx1");
        let n = rd(end_chunks + 4) as usize / 16;
        let idx = (0..n).map(|i| (rd(end_chunks + 8 + i * 16 + 4), rd(end_chunks + 8 + i * 16 + 8), rd(end_chunks + 8 + i * 16 + 12))).collect();
        Parsed { riff_size: rd(4), file_len: d.len() as u64, avih_frames: rd(48), strh_len: rd(140), w: rd(172 + 4), h: rd(172 + 8), fps: rd(108 + 24), chunks, idx, movi_size }
    }

    #[test]
    fn jpeg_size_is_read_from_the_frame_header() {
        assert_eq!(jpeg_dims(&jpg(640, 360, 10)), Some((640, 360)));
        assert_eq!(jpeg_dims(&jpg(1920, 1080, 0)), Some((1920, 1080)));
        assert_eq!(jpeg_dims(&[0xFF, 0xD8]), None);
        assert_eq!(jpeg_dims(b"not a jpeg at all"), None);
        assert_eq!(jpeg_dims(&jpg(640, 360, 0)[..14]), None, "cut before the size");
        assert_eq!(jpeg_dims(&jpg(0, 0, 0)), None);
    }

    #[test]
    fn avi_has_a_consistent_structure_and_index() {
        let dir = tmp();
        let p = dir.join("a.avi");
        let mut w = AviWriter::create(&p, 640, 360, 2).unwrap();
        w.push_frame(&jpg(640, 360, 100)).unwrap();
        w.push_repeat().unwrap();
        w.push_repeat().unwrap();
        w.push_frame(&jpg(640, 360, 101)).unwrap(); // odd length: padded
        let total = w.finish().unwrap();
        let q = parse(&p);
        assert_eq!(q.file_len, total);
        assert_eq!(u64::from(q.riff_size), total - 8, "the RIFF size covers the whole file");
        assert_eq!((q.avih_frames, q.strh_len), (4, 4));
        assert_eq!((q.w, q.h, q.fps), (640, 360, 2));
        assert_eq!(q.chunks.len(), 4);
        assert_eq!(q.chunks[1].1, 0, "a repeat is an empty chunk");
        assert_eq!(q.idx.len(), 4);
        for (i, (flags, off, size)) in q.idx.iter().enumerate() {
            assert_eq!((u64::from(*off), *size), q.chunks[i], "the index points at the chunk");
            assert_eq!(*flags, if *size > 0 { 0x10 } else { 0 });
        }
        assert_eq!(q.chunks[0].0, 4, "the first chunk is 4 bytes after the movi tag");
        assert!(q.movi_size > 0);
    }

    fn rec_with(dir: &Path, fps: u32, seg_s: u64, max: u64, clock: Arc<AtomicU64>) -> Recorder {
        let c = clock.clone();
        let cfg = Cfg { dir: dir.to_path_buf(), label: "v 123/..x".into(), fps, segment_secs: seg_s, max_total: max };
        Recorder::new(cfg, Box::new(move || c.load(Ordering::SeqCst)), Box::new(|| 1_000_000_000)).unwrap()
    }
    fn avis(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
        v.sort();
        v
    }

    #[test]
    fn a_still_screen_costs_only_repeat_chunks_and_the_timeline_is_kept() {
        let dir = tmp();
        let clock = Arc::new(AtomicU64::new(10_000));
        let mut r = rec_with(&dir, 2, 600, u64::MAX, clock.clone());
        assert!(r.push(&jpg(640, 360, 50)).unwrap());
        clock.store(12_500, Ordering::SeqCst); // 2.5 s later = tick 5 at 2 fps
        assert!(r.push(&jpg(640, 360, 60)).unwrap());
        r.stop().unwrap();
        let f = avis(&dir);
        assert_eq!(f.len(), 1);
        let name = f[0].file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name, "20010909_014640_v123x_01.avi", "UTC stamp, a cleaned label, no .part once finished");
        let q = parse(&f[0]);
        assert_eq!(q.chunks.len(), 6, "picture, 4 repeats, picture");
        assert_eq!(q.chunks.iter().filter(|c| c.1 == 0).count(), 4);
    }

    #[test]
    fn pictures_faster_than_the_rate_are_skipped() {
        let dir = tmp();
        let clock = Arc::new(AtomicU64::new(0));
        let mut r = rec_with(&dir, 2, 600, u64::MAX, clock.clone());
        assert!(r.push(&jpg(64, 64, 10)).unwrap());
        clock.store(100, Ordering::SeqCst);
        assert!(!r.push(&jpg(64, 64, 10)).unwrap(), "100 ms later: same tick");
        clock.store(400, Ordering::SeqCst);
        assert!(!r.push(&jpg(64, 64, 10)).unwrap());
        clock.store(500, Ordering::SeqCst);
        assert!(r.push(&jpg(64, 64, 10)).unwrap(), "the next tick");
        assert!(!r.push(b"junk").unwrap(), "not a JPEG: skipped, not an error");
        r.stop().unwrap();
        assert_eq!(parse(&avis(&dir)[0]).chunks.len(), 2);
    }

    #[test]
    fn a_segment_ends_after_its_time_or_when_the_picture_size_changes() {
        let dir = tmp();
        let clock = Arc::new(AtomicU64::new(0));
        let mut r = rec_with(&dir, 1, 60, u64::MAX, clock.clone());
        r.push(&jpg(100, 100, 5)).unwrap();
        clock.store(30_000, Ordering::SeqCst);
        r.push(&jpg(100, 100, 5)).unwrap();
        clock.store(61_000, Ordering::SeqCst); // past 60 s
        r.push(&jpg(100, 100, 5)).unwrap();
        clock.store(62_000, Ordering::SeqCst);
        r.push(&jpg(200, 150, 5)).unwrap(); // another size: its own file
        r.stop().unwrap();
        let f = avis(&dir);
        assert_eq!(f.len(), 3, "{f:?}");
        assert!(f.iter().all(|p| p.to_string_lossy().ends_with(".avi")), "every segment is finished");
        let q: Vec<(u32, u32)> = f.iter().map(|p| { let q = parse(p); (q.w, q.h) }).collect();
        assert_eq!(q, vec![(100, 100), (100, 100), (200, 150)]);
        assert!(f[0].to_string_lossy().contains("_01.avi") && f[2].to_string_lossy().contains("_03.avi"));
    }

    #[test]
    fn a_crashed_part_file_is_finished_by_the_next_start() {
        let dir = tmp();
        let part = dir.join("20260101_000000_viewer_01.avi.part");
        {
            let mut w = AviWriter::create(&part, 320, 200, 2).unwrap();
            w.push_frame(&jpg(320, 200, 20)).unwrap();
            w.push_repeat().unwrap();
            w.push_frame(&jpg(320, 200, 21)).unwrap();
            // killed here: no finish(); then half a chunk of the next picture reaches the disk
            let mut f = OpenOptions::new().append(true).open(&part).unwrap();
            f.write_all(b"00dc").unwrap();
            f.write_all(&u32le(5000)).unwrap();
            f.write_all(&[1, 2, 3]).unwrap();
        }
        assert_eq!(repair_dir(&dir), 1);
        let f = avis(&dir);
        assert_eq!(f.len(), 1);
        assert!(f[0].to_string_lossy().ends_with("_01.avi"));
        let q = parse(&f[0]);
        assert_eq!(q.chunks.len(), 3, "the three complete chunks stay, the half one goes");
        assert_eq!((q.avih_frames, q.w, q.h), (3, 320, 200));
        // nothing worth keeping: removed instead of left as a broken file
        let empty = dir.join("20260101_000001_viewer_01.avi.part");
        AviWriter::create(&empty, 8, 8, 2).unwrap();
        std::fs::write(dir.join("20260101_000002_viewer_01.avi.part"), b"garbage").unwrap();
        assert_eq!(repair_dir(&dir), 0);
        assert_eq!(avis(&dir).len(), 1);
    }

    #[test]
    fn the_folder_stays_under_its_cap_oldest_first_and_the_newest_is_kept() {
        let dir = tmp();
        for (i, n) in ["20260101_000000_a_01.avi", "20260102_000000_a_01.avi", "20260103_000000_a_01.avi"].iter().enumerate() {
            std::fs::write(dir.join(n), vec![0u8; 1000 + i]).unwrap();
        }
        std::fs::write(dir.join("20260104_000000_a_01.avi.part"), vec![0u8; 5000]).unwrap(); // being written: never counted nor deleted
        prune_dir(&dir, 2000);
        let names: Vec<String> = avis(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["20260103_000000_a_01.avi", "20260104_000000_a_01.avi.part"]);
        prune_dir(&dir, 1);
        assert!(dir.join("20260103_000000_a_01.avi").exists(), "even over the cap the newest finished file stays");
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(stamp(0), "19700101_000000");
        assert_eq!(stamp(1_000_000_000), "20010909_014640");
        assert_eq!(stamp(1_796_586_500), "20261206_194820");
        assert_eq!(stamp(951_782_400), "20000229_000000", "a leap day");
    }
}
