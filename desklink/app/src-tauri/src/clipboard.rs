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
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;

    const CF_UNICODETEXT: u32 = 13;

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

#[cfg(windows)]
pub fn poll(last: u32) -> ClipPoll {
    let seq = win::seq();
    if seq == last {
        return ClipPoll { seq, text: None, image: false };
    }
    let text = win::read().filter(|t| !t.is_empty() && t.chars().count() <= MAX_CHARS);
    let image = text.is_none() && win::has_image();
    ClipPoll { seq, text, image }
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
    ClipPoll { seq: 0, text: None, image: false }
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
