//! Desktop switching + GDI screen capture of the primary monitor, used while the input desktop is
//! the secure one (lock screen / UAC / Ctrl+Alt+Del). One reusable DIB section, released as soon
//! as the helper goes back to idle; nothing else is kept between frames.

use std::io;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, ROP_CODE, SRCCOPY,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS,
    DESKTOP_CONTROL_FLAGS, HDESK, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

pub fn set_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Size of the primary monitor in physical pixels (the process is per-monitor-v2 DPI aware).
pub fn primary_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// An open desktop handle, closed on drop.
pub struct Desktop {
    pub h: HDESK,
    pub name: String,
}
unsafe impl Send for Desktop {}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseDesktop(self.h);
        }
    }
}

const GENERIC_ALL: u32 = 0x1000_0000;
// READOBJECTS | CREATEWINDOW | WRITEOBJECTS | SWITCHDESKTOP: enough for SetThreadDesktop + capture
const MINIMAL: u32 = 0x1 | 0x2 | 0x80 | 0x100;

/// The desktop that currently receives input, by name ("Default", "Winlogon", "Screen-saver"...).
/// `None` on a transient failure (a desktop switch is in progress): keep the previous state.
pub fn open_input_desktop() -> Option<Desktop> {
    unsafe {
        let h = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL))
            .or_else(|_| OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(MINIMAL)))
            .ok()?;
        let mut buf = [0u16; 128];
        let mut need = 0u32;
        let ok = GetUserObjectInformationW(HANDLE(h.0), UOI_NAME, Some(buf.as_mut_ptr() as *mut _), (buf.len() * 2) as u32, Some(&mut need)).is_ok();
        if !ok {
            let _ = CloseDesktop(h);
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(Desktop { h, name: String::from_utf16_lossy(&buf[..n]) })
    }
}

pub fn is_default_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Default")
}

/// The desktop this thread was created on (must not be closed).
pub fn thread_original_desktop() -> Option<HDESK> {
    unsafe { GetThreadDesktop(GetCurrentThreadId()).ok() }
}

pub fn set_thread_desktop(h: HDESK) -> io::Result<()> {
    unsafe { SetThreadDesktop(h).map_err(|e| io::Error::other(e.to_string())) }
}

/// One reusable top-down 32-bit BGRA DIB the size of the primary monitor.
pub struct Capture {
    memdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}
unsafe impl Send for Capture {}

impl Capture {
    pub fn new(w: i32, h: i32) -> io::Result<Capture> {
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad screen size"));
        }
        unsafe {
            let sdc = GetDC(None);
            if sdc.is_invalid() {
                return Err(io::Error::last_os_error());
            }
            let memdc = CreateCompatibleDC(Some(sdc));
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(sdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(None, sdc);
            let bmp = match bmp {
                Ok(b) if !bits.is_null() && !memdc.is_invalid() => b,
                _ => {
                    if !memdc.is_invalid() {
                        let _ = DeleteDC(memdc);
                    }
                    return Err(io::Error::other("CreateDIBSection failed"));
                }
            };
            let old = SelectObject(memdc, HGDIOBJ(bmp.0));
            Ok(Capture { memdc, bmp, old, bits: bits as *mut u8, w, h })
        }
    }

    /// Copy the primary monitor of the thread's current desktop into the DIB.
    pub fn grab(&mut self) -> io::Result<()> {
        unsafe {
            let sdc = GetDC(None);
            if sdc.is_invalid() {
                return Err(io::Error::last_os_error());
            }
            let r = BitBlt(self.memdc, 0, 0, self.w, self.h, Some(sdc), 0, 0, ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0));
            ReleaseDC(None, sdc);
            r.map_err(|e| io::Error::other(e.to_string()))
        }
    }

    /// BGRA, `w * h * 4` bytes, top row first.
    pub fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, self.w as usize * self.h as usize * 4) }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memdc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.memdc);
        }
    }
}

/// One 64-bit hash per block of 16 rows (FNV-style over 8-byte words). Same scheme as the app's
/// capture.rs: "did the screen change?" without keeping the previous frame.
pub fn hash_blocks(raw: &[u8], width: u32, out: &mut Vec<u64>) {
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

/// Nearest-neighbour downscale of a 4-byte-per-pixel buffer.
pub fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, dst: &mut Vec<u8>) {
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

/// Output size for a scale in percent (same rounding the agent uses).
pub fn scaled_size(w: u32, h: u32, scale_pct: u8) -> (u32, u32) {
    if scale_pct >= 99 {
        return (w, h);
    }
    let s = scale_pct as f32 / 100.0;
    (((w as f32 * s) as u32).max(2), ((h as f32 * s) as u32).max(2))
}
