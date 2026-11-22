//! Plain-text clipboard access for clipboard sync between the two PCs.
//! The UI polls `poll(last_seq)` (cheap: it only reads the clipboard when the
//! Windows sequence number changed) and calls `set` when text arrives.

use serde::Serialize;

/// Hard cap so a huge copy can't flood the relay or the other PC's RAM.
pub const MAX_CHARS: usize = 200_000;

#[derive(Serialize)]
pub struct ClipPoll {
    pub seq: u32,
    pub text: Option<String>,
    /// No text, but a bitmap is on the clipboard (fetch it with `get_image`).
    pub image: bool,
    /// No text, but files were copied in Explorer (CF_HDROP) and the list is not our own write
    /// (the sender then reads it with `get_files`).
    pub files: bool,
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use windows::core::w;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;

    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    /// A CF_HDROP list is at most this many bytes (a copy of 2000 paths is well under 1 MB).
    const MAX_HDROP_BYTES: usize = 16 * 1024 * 1024;

    /// Empties the clipboard (used by the manual clipboard test to leave nothing of its own behind).
    #[cfg(test)]
    pub fn clear() {
        if open() {
            unsafe {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
    }

    pub fn has_hdrop() -> bool {
        unsafe { IsClipboardFormatAvailable(CF_HDROP).is_ok() }
    }

    /// Private format we add when we write a file list ourselves, so the poll never re-sends it.
    pub fn has_marker() -> bool {
        unsafe {
            let f = RegisterClipboardFormatW(w!("ZakiLinkFiles"));
            f != 0 && IsClipboardFormatAvailable(f).is_ok()
        }
    }

    /// The raw DROPFILES block. The clipboard is closed again before any caller touches the file system.
    /// `skip_ours`: refuse a list that carries our own marker (we wrote it ourselves, it is not a user copy).
    pub fn read_hdrop(skip_ours: bool) -> Option<Vec<u8>> {
        if !open() {
            return None;
        }
        let out = unsafe {
            let mut res = None;
            if skip_ours && has_marker() {
                // fall through with None
            } else if let Ok(h) = GetClipboardData(CF_HDROP) {
                let g = HGLOBAL(h.0);
                let size = GlobalSize(g);
                let p = GlobalLock(g) as *const u8;
                if !p.is_null() {
                    if size >= 20 && size <= MAX_HDROP_BYTES {
                        res = Some(std::slice::from_raw_parts(p, size).to_vec());
                    }
                    let _ = GlobalUnlock(g);
                }
            }
            res
        };
        unsafe { let _ = CloseClipboard(); }
        out
    }

    unsafe fn put(format: u32, bytes: &[u8]) -> bool {
        let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
        let p = GlobalLock(g) as *mut u8;
        let mut ok = false;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(g);
            // on success the system owns the memory
            ok = SetClipboardData(format, Some(HANDLE(g.0))).is_ok();
        }
        if !ok {
            let _ = GlobalFree(Some(g));
        }
        ok
    }

    /// CF_HDROP + "Preferred DropEffect" = COPY + our private marker.
    pub fn write_hdrop(paths: &[PathBuf]) -> bool {
        let block = super::build_hdrop(paths);
        if !open() {
            return false;
        }
        let ok = unsafe {
            let _ = EmptyClipboard();
            let ok = put(CF_HDROP, &block);
            if ok {
                let effect = RegisterClipboardFormatW(w!("Preferred DropEffect"));
                if effect != 0 {
                    put(effect, &1u32.to_le_bytes());
                }
                let marker = RegisterClipboardFormatW(w!("ZakiLinkFiles"));
                if marker != 0 {
                    put(marker, &[1u8]);
                }
            }
            ok
        };
        unsafe { let _ = CloseClipboard(); }
        ok
    }

    /// The clipboard can be held by another app for a few ms; retry briefly.
    fn open() -> bool {
        for _ in 0..10 {
            if unsafe { OpenClipboard(Some(HWND::default())) }.is_ok() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        false
    }

    pub fn seq() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn read() -> Option<String> {
        if !open() {
            return None;
        }
        let out = unsafe {
            let mut res = None;
            if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
                let g = HGLOBAL(h.0);
                let size = GlobalSize(g) / 2; // UTF-16 units
                let p = GlobalLock(g) as *const u16;
                if !p.is_null() {
                    let slice = std::slice::from_raw_parts(p, size);
                    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    res = Some(String::from_utf16_lossy(&slice[..end]));
                    let _ = GlobalUnlock(g);
                }
            }
            res
        };
        unsafe { let _ = CloseClipboard(); }
        out
    }

    const CF_DIB: u32 = 8;

    pub fn has_image() -> bool {
        unsafe { IsClipboardFormatAvailable(CF_DIB).is_ok() }
    }

    /// The clipboard image as a complete .bmp file (the UI decodes it with the browser's own decoder).
    pub fn read_image(max_bytes: usize) -> Option<Vec<u8>> {
        if !open() {
            return None;
        }
        let out = unsafe {
            let mut res = None;
            if let Ok(h) = GetClipboardData(CF_DIB) {
                let g = HGLOBAL(h.0);
                let size = GlobalSize(g);
                let p = GlobalLock(g) as *const u8;
                if !p.is_null() && size >= 40 && size <= max_bytes {
                    let dib = std::slice::from_raw_parts(p, size);
                    res = super::bmp_file(dib);
                    let _ = GlobalUnlock(g);
                } else if !p.is_null() {
                    let _ = GlobalUnlock(g);
                }
            }
            res
        };
        unsafe { let _ = CloseClipboard(); }
        out
    }

    /// `dib` = BITMAPINFOHEADER + pixel rows (what CF_DIB holds).
    pub fn write_image(dib: &[u8]) -> bool {
        if !open() {
            return false;
        }
        let ok = unsafe {
            let mut ok = false;
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
                let p = GlobalLock(g) as *mut u8;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(dib.as_ptr(), p, dib.len());
                    let _ = GlobalUnlock(g);
                    let _ = EmptyClipboard();
                    ok = SetClipboardData(CF_DIB, Some(HANDLE(g.0))).is_ok();
                }
                if !ok {
                    let _ = GlobalFree(Some(g));
                }
            }
            ok
        };
        unsafe { let _ = CloseClipboard(); }
        ok
    }

    pub fn write(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        if !open() {
            return false;
        }
        let ok = unsafe {
            let mut ok = false;
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
                let p = GlobalLock(g) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                    let _ = GlobalUnlock(g);
                    let _ = EmptyClipboard();
                    // on success the system owns the memory
                    ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0))).is_ok();
                }
                if !ok {
                    let _ = GlobalFree(Some(g));
                }
            }
            ok
        };
        unsafe { let _ = CloseClipboard(); }
        ok
    }
}

/// Largest bitmap we will read from / write to the clipboard (a 4K screenshot is ~33 MB).
pub const MAX_IMAGE_BYTES: usize = 48 * 1024 * 1024;

/// Wraps a CF_DIB payload into a .bmp file by prepending the 14-byte file header.
fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    let u32at = |o: usize| u32::from_le_bytes([dib[o], dib[o + 1], dib[o + 2], dib[o + 3]]);
    let hdr = u32at(0) as usize;
    if dib.len() < 40 || hdr < 40 || hdr > dib.len() {
        return None;
    }
    let bits = u16::from_le_bytes([dib[14], dib[15]]) as u32;
    let compression = u32at(16);
    let used = u32at(32);
    let masks = if compression == 3 && hdr == 40 { 12 } else { 0 };
    let colors: u32 = if used > 0 { used } else if bits <= 8 { 1 << bits } else { 0 };
    let palette = colors as usize * 4;
    let off = 14 + hdr + masks + palette;
    let total = 14 + dib.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(off as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

/// A DIB we write must be exactly a 40-byte header + 32-bit rows, so a bad peer can't hand us garbage.
fn dib_ok(dib: &[u8]) -> bool {
    if dib.len() < 40 || dib.len() > MAX_IMAGE_BYTES {
        return false;
    }
    let u32at = |o: usize| u32::from_le_bytes([dib[o], dib[o + 1], dib[o + 2], dib[o + 3]]);
    let (w, h) = (u32at(4) as i32, u32at(8) as i32);
    u32at(0) == 40 && w > 0 && h > 0 && u16::from_le_bytes([dib[14], dib[15]]) == 32 && u32at(16) == 0
        && (w as u64) * (h as u64) * 4 + 40 == dib.len() as u64
}

/// Parses a CF_HDROP block (DROPFILES header + NUL-separated, double-NUL-terminated list).
/// pFiles is at offset 0, fWide at offset 16. Never panics: garbage gives `Err` or fewer paths,
/// and an entry that is not NUL-terminated (a truncated block) is dropped.
pub fn parse_hdrop(b: &[u8]) -> Result<Vec<std::path::PathBuf>, ()> {
    if b.len() < 20 {
        return Err(());
    }
    let u32at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let start = u32at(0) as usize;
    let wide = u32at(16) != 0;
    if start < 20 || start > b.len() {
        return Err(());
    }
    let data = &b[start..];
    let mut out = Vec::new();
    if wide {
        let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let mut from = 0;
        for (i, &u) in units.iter().enumerate() {
            if u == 0 {
                if i == from {
                    break; // empty entry = the final NUL
                }
                out.push(std::path::PathBuf::from(String::from_utf16_lossy(&units[from..i])));
                from = i + 1;
            }
        }
    } else {
        // ANSI variant (old apps): decoded as UTF-8, which is exact for ASCII paths
        let mut from = 0;
        for (i, &c) in data.iter().enumerate() {
            if c == 0 {
                if i == from {
                    break;
                }
                out.push(std::path::PathBuf::from(String::from_utf8_lossy(&data[from..i]).into_owned()));
                from = i + 1;
            }
        }
    }
    Ok(out)
}

/// A wide CF_HDROP block for `paths` (pFiles = 20, fWide = 1, each path NUL-terminated, plus a final NUL).
pub fn build_hdrop(paths: &[std::path::PathBuf]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + paths.len() * 64);
    out.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    out.extend_from_slice(&[0u8; 12]); // pt.x, pt.y, fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths {
        for u in p.to_string_lossy().encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

#[cfg(windows)]
pub fn poll(last: u32) -> ClipPoll {
    let seq = win::seq();
    if seq == last {
        return ClipPoll { seq, text: None, image: false, files: false };
    }
    let text = win::read().filter(|t| !t.is_empty() && t.chars().count() <= MAX_CHARS);
    let (files, image) = kinds(text.is_some(), win::has_hdrop(), win::has_marker(), win::has_image());
    ClipPoll { seq, text, image, files }
}

/// Priority text > image > files; returns (files, image). A bitmap always wins over a drop list (an app that
/// offers both keeps behaving as an image copy, as before), and a file list we wrote ourselves (marker) is ignored.
fn kinds(has_text: bool, hdrop: bool, marker: bool, bitmap: bool) -> (bool, bool) {
    let files = !has_text && hdrop && !marker && !bitmap;
    (files, !has_text && !files && bitmap)
}

/// The file paths currently copied in Explorer. None when there is no readable CF_HDROP, and also when the
/// list is the one we wrote ourselves (marker): a received set is never sent back.
#[cfg(windows)]
pub fn get_files() -> Option<Vec<std::path::PathBuf>> {
    parse_hdrop(&win::read_hdrop(true)?).ok()
}

/// The current Windows clipboard sequence number (it changes whenever anything writes to the clipboard).
#[cfg(windows)]
pub fn current_seq() -> u32 {
    win::seq()
}

/// Puts a file list on the clipboard (copy semantics, marked as ours). Returns the sequence
/// number after writing, so the caller can ignore its own change; 0 when the write failed.
#[cfg(windows)]
pub fn set_files(paths: &[std::path::PathBuf]) -> u32 {
    if !paths.is_empty() && win::write_hdrop(paths) {
        win::seq()
    } else {
        0
    }
}

#[cfg(windows)]
pub fn get_image() -> Option<Vec<u8>> {
    win::read_image(MAX_IMAGE_BYTES)
}

/// Returns the sequence number after writing (see `set`); an invalid bitmap is ignored.
#[cfg(windows)]
pub fn set_image(dib: &[u8]) -> u32 {
    if dib_ok(dib) {
        win::write_image(dib);
    }
    win::seq()
}

/// Returns the clipboard sequence number *after* writing, so the caller can
/// ignore its own change instead of echoing it back.
#[cfg(windows)]
pub fn set(text: &str) -> u32 {
    if text.chars().count() <= MAX_CHARS {
        win::write(text);
    }
    win::seq()
}

#[cfg(not(windows))]
pub fn poll(_last: u32) -> ClipPoll {
    ClipPoll { seq: 0, text: None, image: false, files: false }
}
#[cfg(not(windows))]
pub fn get_files() -> Option<Vec<std::path::PathBuf>> {
    None
}
#[cfg(not(windows))]
pub fn current_seq() -> u32 {
    0
}
#[cfg(not(windows))]
pub fn set_files(_paths: &[std::path::PathBuf]) -> u32 {
    0
}
#[cfg(not(windows))]
pub fn get_image() -> Option<Vec<u8>> {
    None
}
#[cfg(not(windows))]
pub fn set_image(_dib: &[u8]) -> u32 {
    0
}
#[cfg(not(windows))]
pub fn set(_text: &str) -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn pv(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn hdrop_round_trip() {
        let long = format!("C:\\{}\\f.txt", "d".repeat(200));
        let cases = vec![
            pv(&["C:\\a\\b.txt"]),
            pv(&["C:\\مجلد\\ملف عربي.txt", "D:\\emoji 😀\\x.png", &long]),
            pv(&["\\\\server\\share\\x y.bin"]),
            vec![],
        ];
        for c in cases {
            let b = build_hdrop(&c);
            assert_eq!(u32::from_le_bytes([b[0], b[1], b[2], b[3]]), 20);
            assert_eq!(parse_hdrop(&b).unwrap(), c);
        }
    }

    #[test]
    fn hdrop_ansi_variant() {
        let mut b = vec![0u8; 20];
        b[0] = 20;
        b.extend_from_slice(b"C:\\a\\one.txt\0C:\\b\\two.txt\0\0");
        assert_eq!(parse_hdrop(&b).unwrap(), pv(&["C:\\a\\one.txt", "C:\\b\\two.txt"]));
    }

    #[test]
    fn hdrop_garbage_never_panics() {
        assert!(parse_hdrop(&[]).is_err());
        assert!(parse_hdrop(&[1, 2, 3]).is_err());
        assert!(parse_hdrop(&[0u8; 19]).is_err());
        // pFiles beyond the buffer, or inside the header
        let mut b = build_hdrop(&pv(&["C:\\a.txt"]));
        b[0] = 0xFF;
        assert!(parse_hdrop(&b).is_err());
        b[0] = 4;
        assert!(parse_hdrop(&b).is_err());
        // truncated: the unterminated entry is dropped, odd byte counts are tolerated
        let full = build_hdrop(&pv(&["C:\\a.txt", "C:\\b.txt"]));
        for cut in 0..full.len() {
            let _ = parse_hdrop(&full[..cut]);
        }
        let cut = &full[..full.len() - 5];
        assert_eq!(parse_hdrop(cut).unwrap(), pv(&["C:\\a.txt"]));
        // pseudo-random bytes
        let mut x = 0x1234_5678u32;
        for n in 0..200 {
            let v: Vec<u8> = (0..n).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect();
            let _ = parse_hdrop(&v);
        }
    }

    #[test]
    fn poll_priority_text_files_image() {
        // plain text copy: files stay false even if a stale drop list exists
        assert_eq!(kinds(true, false, false, false), (false, false));
        assert_eq!(kinds(true, true, false, true), (false, false));
        // bitmap only: image, no files
        assert_eq!(kinds(false, false, false, true), (false, true));
        // Explorer copy: files
        assert_eq!(kinds(false, true, false, false), (true, false));
        // both a drop list and a bitmap: stays an image copy
        assert_eq!(kinds(false, true, false, true), (false, true));
        // our own write is ignored, and does not turn into an image either
        assert_eq!(kinds(false, true, true, false), (false, false));
        assert_eq!(kinds(false, false, false, false), (false, false));
    }

    /// Touches the real clipboard: run by hand with `--ignored --test-threads=1`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn hdrop_clipboard_roundtrip() {
        // keep the user's clipboard: only plain text (or nothing) can be restored, anything else skips the test
        let saved = win::read();
        if saved.is_none() && (win::has_image() || win::has_hdrop()) {
            eprintln!("clipboard holds non-text data: test skipped so it is not lost");
            return;
        }
        struct Restore(Option<String>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(t) => {
                        set(&t);
                    }
                    None => win::clear(),
                }
            }
        }
        let _restore = Restore(saved);
        let dir = std::env::temp_dir().join(format!("zl-hdrop-{}", std::process::id()));
        let scratch = dir.join("paste-target");
        std::fs::create_dir_all(&scratch).unwrap();
        let a = dir.join("ملف a.txt");
        let b = dir.join("b.bin");
        std::fs::write(&a, b"hello").unwrap();
        std::fs::write(&b, (0..70_000u32).map(|i| i as u8).collect::<Vec<u8>>()).unwrap();
        let list = vec![a.clone(), b.clone()];

        let seq = set_files(&list);
        assert_ne!(seq, 0, "write failed");
        // (a) our own write is refused by get_files (marker); the raw reader still sees the list
        assert!(get_files().is_none(), "own write must not be read back as a user copy");
        assert_eq!(parse_hdrop(&win::read_hdrop(false).unwrap()).unwrap(), list);
        // (d) the marker makes our own write invisible to poll
        let p = poll(0);
        assert!(!p.files, "own write must not look like a new copy");
        assert!(p.text.is_none());
        let _ = seq;
        // (b) PowerShell sees a real FileDropList
        let ps = |cmd: &str| {
            let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", cmd]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).into_owned()
        };
        let listed = ps("[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Format FileDropList | % FullName");
        assert!(listed.contains("b.bin") && listed.contains("a.txt"), "FileDropList: {listed}");
        // (c) copy effect + marker format
        let fmts = ps("Add-Type -AssemblyName System.Windows.Forms; $d=[Windows.Forms.Clipboard]::GetDataObject(); $d.GetFormats() -join ','; $m=$d.GetData('Preferred DropEffect'); $m.ReadByte()");
        assert!(fmts.contains("ZakiLinkFiles"), "formats: {fmts}");
        assert!(fmts.trim_end().ends_with('1'), "drop effect: {fmts}");
        // (e) a real shell paste copies the files
        let paste = format!("(New-Object -ComObject Shell.Application).NameSpace('{}').Self.InvokeVerb('paste')", scratch.display());
        let _ = ps(&paste);
        for _ in 0..40 {
            if scratch.join("b.bin").exists() && scratch.join("ملف a.txt").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(std::fs::read(scratch.join("ملف a.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(scratch.join("b.bin")).unwrap(), std::fs::read(&b).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
