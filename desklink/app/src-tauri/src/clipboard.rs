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

#[cfg(windows)]
pub fn poll(last: u32) -> ClipPoll {
    let seq = win::seq();
    if seq == last {
        return ClipPoll { seq, text: None };
    }
    let text = win::read().filter(|t| !t.is_empty() && t.chars().count() <= MAX_CHARS);
    ClipPoll { seq, text }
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
    ClipPoll { seq: 0, text: None }
}
#[cfg(not(windows))]
pub fn set(_text: &str) -> u32 {
    0
}
