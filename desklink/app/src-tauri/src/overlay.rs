//! The viewers' pointers on THIS PC's own screen («أكثر من ماوس»: the person at the PC sees where each remote person points).
//!
//! What it is: one transparent window over the monitor that is being shared, always on top, that lets every click through and never
//! takes the focus, and is EXCLUDED FROM CAPTURE (like blackout.rs) so the viewers' own picture does not get a second copy of the
//! pointers (they draw them themselves). It draws a small coloured arrow per remote person, with their short name next to it.
//! What it is not: it is not the real mouse. The real mouse is the one Windows cursor, driven by whoever holds the control.
//! Off unless the owner turned on "several viewers" and "show others' pointers" in Settings (the page sends an empty list otherwise).
//! Everything dies with the process.

use serde::Deserialize;

/// What the page sends: a pointer in 0..1 of the shared monitor, its colour `#rrggbb` and a short name (empty = no label).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Pointer {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub name: String,
}

/// A pointer ready to draw: a screen pixel (inside the shared monitor), a COLORREF (0x00BBGGRR) and a label.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub px: i32,
    pub py: i32,
    pub rgb: u32,
    pub label: String,
}

pub const MAX_POINTERS: usize = 8;
pub const MAX_LABEL_CHARS: usize = 24;
const GREY: u32 = 0x0088_8888;

/// `#rrggbb` -> COLORREF; anything else (a page bug, a hostile value) is grey.
pub fn colorref(c: &str) -> u32 {
    let h = c.strip_prefix('#').unwrap_or("");
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return GREY;
    }
    let v = u32::from_str_radix(h, 16).unwrap_or(0x88_8888);
    let (r, g, b) = ((v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF);
    (b << 16) | (g << 8) | r
}

/// At most MAX_POINTERS, each clamped to the monitor `(x, y, w, h)`, labels cut short and stripped of control characters.
pub fn prepare(list: &[Pointer], mon: (i32, i32, u32, u32)) -> Vec<Drawn> {
    let (mx, my, mw, mh) = mon;
    if mw == 0 || mh == 0 {
        return Vec::new();
    }
    list.iter()
        .take(MAX_POINTERS)
        .filter(|p| p.x.is_finite() && p.y.is_finite())
        .map(|p| Drawn {
            px: mx + (p.x.clamp(0.0, 1.0) * (mw as f64 - 1.0)).round() as i32,
            py: my + (p.y.clamp(0.0, 1.0) * (mh as f64 - 1.0)).round() as i32,
            rgb: colorref(&p.color),
            label: p.name.chars().filter(|c| !c.is_control()).take(MAX_LABEL_CHARS).collect(),
        })
        .collect()
}

/// Draw these pointers (an empty list hides the overlay). Windows only; elsewhere it does nothing.
pub fn set(list: Vec<Drawn>, mon: (i32, i32, u32, u32)) {
    imp::set(list, mon);
}

#[cfg(not(windows))]
mod imp {
    use super::Drawn;
    pub fn set(_list: Vec<Drawn>, _mon: (i32, i32, u32, u32)) {}
}

#[cfg(windows)]
mod imp {
    use super::Drawn;
    use std::sync::mpsc;
    use std::sync::Mutex;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
        EndPaint, FillRect, GetStockObject, InvalidateRect, Polygon, SelectObject, SetBkMode, SetTextColor, DEFAULT_GUI_FONT, DT_LEFT,
        DT_NOPREFIX, DT_SINGLELINE, DT_TOP, HBRUSH, HGDIOBJ, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, RegisterClassExW, SetLayeredWindowAttributes,
        SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, LWA_COLORKEY, MSG, SWP_NOACTIVATE, SW_HIDE,
        SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const WM_UPDATE: u32 = WM_APP + 7;
    const KEY: u32 = 0x00FF_00FF; // magenta: the colour that is see-through
    static DRAW: Mutex<Vec<Drawn>> = Mutex::new(Vec::new());
    static WIN: Mutex<Option<isize>> = Mutex::new(None); // the HWND of the overlay window, once its thread runs
    static START: Mutex<bool> = Mutex::new(false);

    pub fn set(list: Vec<Drawn>, mon: (i32, i32, u32, u32)) {
        let empty = list.is_empty();
        *DRAW.lock().unwrap_or_else(|e| e.into_inner()) = list;
        if empty && WIN.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            return; // never started, nothing to hide
        }
        if !ensure_started() {
            return;
        }
        if let Some(h) = *WIN.lock().unwrap_or_else(|e| e.into_inner()) {
            let hwnd = HWND(h as *mut _);
            unsafe {
                if empty {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), mon.0, mon.1, mon.2 as i32, mon.3 as i32, SWP_NOACTIVATE);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
            }
        }
    }

    fn ensure_started() -> bool {
        let mut st = START.lock().unwrap_or_else(|e| e.into_inner());
        if *st {
            return WIN.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        }
        *st = true;
        let (tx, rx) = mpsc::channel::<bool>();
        if std::thread::Builder::new().name("zl-overlay".into()).spawn(move || run(tx)).is_err() {
            return false;
        }
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false)
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            // draw off-screen then copy once: no flicker
            let mem = CreateCompatibleDC(Some(dc));
            let bmp = CreateCompatibleBitmap(dc, rc.right.max(1), rc.bottom.max(1));
            let oldbmp = SelectObject(mem, HGDIOBJ(bmp.0));
            let bg = CreateSolidBrush(COLORREF(KEY));
            FillRect(mem, &rc, bg);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            let font = SelectObject(mem, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(mem, TRANSPARENT);
            let list = DRAW.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for d in &list {
                let (x, y) = (d.px - 0, d.py - 0);
                let brush = CreateSolidBrush(COLORREF(d.rgb));
                let pen = CreatePen(PS_SOLID, 2, COLORREF(0x00FF_FFFF));
                let ob = SelectObject(mem, HGDIOBJ(brush.0));
                let op = SelectObject(mem, HGDIOBJ(pen.0));
                // an arrow, tip at the pointer's place
                let pts = [
                    POINT { x, y },
                    POINT { x, y: y + 20 },
                    POINT { x: x + 5, y: y + 15 },
                    POINT { x: x + 9, y: y + 24 },
                    POINT { x: x + 12, y: y + 22 },
                    POINT { x: x + 8, y: y + 14 },
                    POINT { x: x + 15, y: y + 14 },
                ];
                let _ = Polygon(mem, &pts);
                SelectObject(mem, ob);
                SelectObject(mem, op);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                let _ = DeleteObject(HGDIOBJ(pen.0));
                if !d.label.is_empty() {
                    let mut text: Vec<u16> = d.label.encode_utf16().collect();
                    let mut tr = RECT { left: x + 18, top: y + 20, right: x + 18 + 220, bottom: y + 20 + 20 };
                    SetTextColor(mem, COLORREF(0x0000_0000)); // a thin shadow keeps the label readable on any background
                    let mut sh = RECT { left: tr.left + 1, top: tr.top + 1, right: tr.right + 1, bottom: tr.bottom + 1 };
                    DrawTextW(mem, &mut text, &mut sh, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);
                    SetTextColor(mem, COLORREF(d.rgb));
                    DrawTextW(mem, &mut text, &mut tr, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX);
                }
            }
            SelectObject(mem, font);
            let _ = BitBlt(dc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
            SelectObject(mem, oldbmp);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        let _ = (WM_UPDATE, HBRUSH::default());
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    fn run(tx: mpsc::Sender<bool>) {
        unsafe {
            let inst = match GetModuleHandleW(PCWSTR::null()) {
                Ok(i) => i,
                Err(_) => return drop(tx.send(false)),
            };
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: inst.into(),
                lpszClassName: w!("ZakiLinkPointers"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let hwnd = match CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                w!("ZakiLinkPointers"),
                w!(""),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                Some(inst.into()),
                None,
            ) {
                Ok(h) => h,
                Err(_) => return drop(tx.send(false)),
            };
            // hidden from the capture: the viewers draw the pointers themselves, a copy in the picture would double them
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
                return drop(tx.send(false));
            }
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(KEY), 0, LWA_COLORKEY);
            *WIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(hwnd.0 as isize);
            let _ = tx.send(true);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64, color: &str, name: &str) -> Pointer {
        Pointer { id: 1, x, y, color: color.into(), name: name.into() }
    }

    #[test]
    fn colour_is_bgr_and_bad_values_are_grey() {
        assert_eq!(colorref("#ff0000"), 0x0000_00FF, "red in COLORREF order");
        assert_eq!(colorref("#0000FF"), 0x00FF_0000);
        for bad in ["", "ff0000", "#fff", "#gg0000", "#ff00000", "red"] {
            assert_eq!(colorref(bad), GREY, "{bad}");
        }
    }

    #[test]
    fn pointers_land_inside_the_shared_monitor() {
        let mon = (1920, 100, 1280, 1024);
        let d = prepare(&[p(0.0, 0.0, "#ff0000", "A"), p(1.0, 1.0, "#00ff00", "B"), p(7.0, -3.0, "#0000ff", "C")], mon);
        assert_eq!((d[0].px, d[0].py), (1920, 100));
        assert_eq!((d[1].px, d[1].py), (1920 + 1279, 100 + 1023));
        assert_eq!((d[2].px, d[2].py), (1920 + 1279, 100), "out of range is clamped, never off the monitor");
    }

    #[test]
    fn a_monitor_without_size_draws_nothing() {
        assert!(prepare(&[p(0.5, 0.5, "#ffffff", "A")], (0, 0, 0, 1080)).is_empty());
    }

    #[test]
    fn no_more_than_eight_and_no_garbage() {
        let many: Vec<Pointer> = (0..20).map(|i| p(i as f64 / 20.0, 0.5, "#112233", "x")).collect();
        assert_eq!(prepare(&many, (0, 0, 100, 100)).len(), MAX_POINTERS);
        assert!(prepare(&[p(f64::NAN, 0.5, "#112233", "x")], (0, 0, 100, 100)).is_empty());
    }

    #[test]
    fn labels_are_short_and_clean() {
        let long = "ا".repeat(60);
        let d = prepare(&[p(0.1, 0.1, "#112233", &long), p(0.1, 0.1, "#112233", "a\u{0}b\nc")], (0, 0, 100, 100));
        assert_eq!(d[0].label.chars().count(), MAX_LABEL_CHARS);
        assert_eq!(d[1].label, "abc", "control characters are dropped");
    }
}
