//! Hiding this PC's screen from whoever sits in front of it while a viewer with control works (the owner allowed it in Settings).
//!
//! What it is: a black, always-on-top window over every monitor, EXCLUDED FROM CAPTURE (`SetWindowDisplayAffinity` with
//! `WDA_EXCLUDEFROMCAPTURE`), so the people in the room see black and the viewer's picture (taken by xcap, DXGI/GDI) is unchanged.
//! What it is not: it does not block the keyboard or the mouse. The windows let every click through and never take the focus, so
//! the viewer's injected input reaches the programs underneath as usual (and so does a local person's, by design).
//!
//! The person at the PC is never left in the dark about why: a small notice on the black says that a remote session hides the
//! screen and which key brings it back (Ctrl+Alt+Shift+B, a global hotkey registered by the thread that owns the windows). If that
//! hotkey cannot be registered the screen is NOT hidden at all (no way back is no black-out). Needs Windows 10 2004 or newer: on
//! anything older the affinity call fails and the black-out is refused (it would otherwise show up in the viewer's picture too).
//! Everything dies with the process: a crash or a kill removes the windows (a thread's windows go with it).

use std::sync::atomic::{AtomicBool, Ordering};

/// What the owner is told on the black screen (the same text is the test's subject: it must name the hotkey).
pub const NOTICE: &str = "Zaki Link: جلسة تحكم عن بعد تُخفي هذه الشاشة — لإظهارها اضغط Ctrl+Alt+Shift+B";

/// A monitor's rectangle in virtual-screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Whether the set of monitors changed (a window per monitor must then be rebuilt). Order does not matter.
pub fn layout_changed(old: &[Rect], new: &[Rect]) -> bool {
    if old.len() != new.len() {
        return true;
    }
    let mut a = old.to_vec();
    let mut b = new.to_vec();
    let key = |r: &Rect| (r.x, r.y, r.w, r.h);
    a.sort_by_key(key);
    b.sort_by_key(key);
    a != b
}

/// Monitors that are really there (a zero-sized one is a glitch of the enumeration, never covered).
pub fn usable(rects: &[Rect]) -> Vec<Rect> {
    rects.iter().copied().filter(|r| r.w > 0 && r.h > 0).collect()
}

/// The owner pressed the hotkey: the page asks `status()` and sees the black-out gone without having asked for that.
static LOCAL_OFF: AtomicBool = AtomicBool::new(false);

/// `(hidden, local_off)`: whether the screen is hidden now, and whether the owner just brought it back with the hotkey
/// (`local_off` is read once: reading clears it).
pub fn status() -> (bool, bool) {
    (imp::running(), LOCAL_OFF.swap(false, Ordering::SeqCst))
}

/// Hide (`true`) or show (`false`). `Err("unsupported")` when this Windows cannot exclude the windows from capture or the
/// platform is not Windows; `Err("hotkey")` when the way back could not be registered; any other text is a failure.
pub fn set(on: bool) -> Result<(), String> {
    if on {
        LOCAL_OFF.store(false, Ordering::SeqCst);
        imp::start()
    } else {
        imp::stop();
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn running() -> bool {
        false
    }
    pub fn start() -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn stop() {}
}

#[cfg(windows)]
mod imp {
    use super::{layout_changed, usable, Rect, LOCAL_OFF, NOTICE};
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::thread::JoinHandle;
    use windows::core::{w, PCWSTR};
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, DrawTextW, EndPaint, EnumDisplayMonitors, FillRect, GetMonitorInfoW, GetStockObject, SelectObject, SetBkMode,
        SetTextColor, BLACK_BRUSH, DEFAULT_GUI_FONT, DT_CENTER, DT_RTLREADING, DT_SINGLELINE, DT_VCENTER, HDC, HMONITOR, MONITORINFO,
        PAINTSTRUCT, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, KillTimer, PostThreadMessageW,
        RegisterClassExW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage,
        UnregisterClassW, HWND_TOPMOST, LWA_ALPHA, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE,
        WM_HOTKEY, WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    const HOTKEY_ID: i32 = 0x5A42; // "ZB"
    const TIMER_ID: usize = 1;
    const TIMER_MS: u32 = 1000;
    const VK_B: u32 = 0x42;

    struct Running {
        thread_id: u32,
        join: JoinHandle<()>,
    }
    static RUN: Mutex<Option<Running>> = Mutex::new(None);

    pub fn running() -> bool {
        let mut g = RUN.lock().unwrap_or_else(|e| e.into_inner());
        // a thread that ended by itself (the hotkey) is cleaned up here
        if g.as_ref().map(|r| r.join.is_finished()).unwrap_or(false) {
            if let Some(r) = g.take() {
                let _ = r.join.join();
            }
        }
        g.is_some()
    }

    pub fn stop() {
        let r = RUN.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(r) = r {
            unsafe {
                let _ = PostThreadMessageW(r.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = r.join.join();
        }
    }

    pub fn start() -> Result<(), String> {
        if running() {
            return Ok(());
        }
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::Builder::new()
            .name("zl-blackout".into())
            .spawn(move || run(tx))
            .map_err(|e| e.to_string())?;
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(thread_id)) => {
                *RUN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running { thread_id, join });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => Err("timeout".into()),
        }
    }

    fn monitors() -> Vec<Rect> {
        unsafe extern "system" fn cb(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
            let v = &mut *(data.0 as *mut Vec<Rect>);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                v.push(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
            }
            TRUE
        }
        let mut v: Vec<Rect> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut Vec<Rect> as isize));
        }
        usable(&v)
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            FillRect(dc, &rc, windows::Win32::Graphics::Gdi::HBRUSH(GetStockObject(BLACK_BRUSH).0));
            let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x0080_8080));
            // a thin line near the bottom edge of every monitor
            rc.top = rc.bottom - 64;
            let mut text: Vec<u16> = NOTICE.encode_utf16().collect();
            DrawTextW(dc, &mut text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING);
            SelectObject(dc, old);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    unsafe fn make_windows(rects: &[Rect]) -> Result<Vec<HWND>, String> {
        let inst = GetModuleHandleW(PCWSTR::null()).map_err(|e| e.to_string())?;
        let mut out: Vec<HWND> = Vec::new();
        for r in rects {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                w!("ZakiLinkBlackout"),
                w!(""),
                WS_POPUP,
                r.x,
                r.y,
                r.w,
                r.h,
                None,
                None,
                Some(inst.into()),
                None,
            )
            .map_err(|e| e.to_string());
            let hwnd = match hwnd {
                Ok(h) => h,
                Err(e) => {
                    destroy(&out);
                    return Err(e);
                }
            };
            // the point of the whole thing: hidden from the people in the room, invisible to the capture. Older Windows refuses.
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
                let _ = DestroyWindow(hwnd);
                destroy(&out);
                return Err("unsupported".into());
            }
            let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            out.push(hwnd);
        }
        Ok(out)
    }

    unsafe fn destroy(ws: &[HWND]) {
        for h in ws {
            let _ = DestroyWindow(*h);
        }
    }

    fn run(tx: mpsc::Sender<Result<u32, String>>) {
        unsafe {
            let inst = match GetModuleHandleW(PCWSTR::null()) {
                Ok(i) => i,
                Err(e) => return void(tx.send(Err(e.to_string()))),
            };
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: inst.into(),
                lpszClassName: w!("ZakiLinkBlackout"),
                ..Default::default()
            };
            RegisterClassExW(&class); // already registered by an earlier run: fine
            // the way back first: without it nothing is hidden
            if RegisterHotKey(None, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, VK_B).is_err() {
                return void(tx.send(Err("hotkey".into())));
            }
            let mut layout = monitors();
            if layout.is_empty() {
                let _ = UnregisterHotKey(None, HOTKEY_ID);
                return void(tx.send(Err("no monitor".into())));
            }
            let mut wins = match make_windows(&layout) {
                Ok(w) => w,
                Err(e) => {
                    let _ = UnregisterHotKey(None, HOTKEY_ID);
                    return void(tx.send(Err(e)));
                }
            };
            let _ = SetTimer(None, TIMER_ID, TIMER_MS, None);
            let _ = tx.send(Ok(GetCurrentThreadId()));
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_ID {
                    LOCAL_OFF.store(true, Ordering::SeqCst);
                    break;
                }
                if msg.message == WM_TIMER && msg.wParam.0 == TIMER_ID {
                    // monitors plugged / unplugged / resized: cover what is there now; and stay on top of everything
                    let now = monitors();
                    if !now.is_empty() && layout_changed(&layout, &now) {
                        destroy(&wins);
                        match make_windows(&now) {
                            Ok(w) => {
                                wins = w;
                                layout = now;
                            }
                            Err(_) => {
                                wins = Vec::new();
                                break; // cannot cover the new layout: better to show the screen than to half-hide it
                            }
                        }
                    } else {
                        for h in &wins {
                            let _ = SetWindowPos(*h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                        }
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(None, TIMER_ID);
            destroy(&wins);
            let _ = UnregisterHotKey(None, HOTKEY_ID);
            let _ = UnregisterClassW(w!("ZakiLinkBlackout"), Some(inst.into()));
        }
    }

    fn void<T>(_: T) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn the_notice_names_the_way_back() {
        assert!(NOTICE.contains("Ctrl+Alt+Shift+B"), "the person in the room must be told how to get the screen back");
        assert!(NOTICE.contains("Zaki Link"));
    }

    #[test]
    fn layout_change_is_seen_and_order_is_ignored() {
        let a = [r(0, 0, 1920, 1080), r(1920, 0, 1280, 1024)];
        assert!(!layout_changed(&a, &[a[1], a[0]]), "the same monitors in another order are the same layout");
        assert!(layout_changed(&a, &a[..1]), "one unplugged");
        assert!(layout_changed(&a[..1], &a), "one plugged in");
        assert!(layout_changed(&a, &[r(0, 0, 1920, 1080), r(1920, 0, 1280, 720)]), "a resolution change");
        assert!(layout_changed(&a, &[r(0, 0, 1920, 1080), r(-1280, 0, 1280, 1024)]), "moved to the other side");
    }

    #[test]
    fn empty_monitors_are_never_covered() {
        assert_eq!(usable(&[r(0, 0, 0, 1080), r(0, 0, 100, 100), r(5, 5, 10, -1)]), vec![r(0, 0, 100, 100)]);
    }

    #[cfg(not(windows))]
    #[test]
    fn not_windows_refuses_instead_of_pretending() {
        assert_eq!(set(true), Err("unsupported".to_string()));
        assert!(set(false).is_ok());
        assert_eq!(status(), (false, false));
    }
}
