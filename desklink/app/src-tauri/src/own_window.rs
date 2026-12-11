//! Remote clicks on THIS app's own title bar and borders.
//!
//! Injecting such a press makes Windows run its button-tracking / window-moving loop on our window thread.
//! Remote input reaches us through that same thread, so the release can never arrive: the picture and the
//! control both stay frozen until somebody at this PC clicks. These presses are therefore never injected;
//! what they ask for (minimise, maximise, move, resize) is done directly, which runs no loop.
//! Clicks inside the window, and on every other program, are injected as usual.

use std::sync::Mutex;
use std::time::{Duration, Instant};

// WM_NCHITTEST answers
const HT_TRANSPARENT: i32 = -1;
const HT_NOWHERE: i32 = 0;
const HT_CLIENT: i32 = 1;
const HT_CAPTION: i32 = 2;
const HT_MINBUTTON: i32 = 8;
const HT_MAXBUTTON: i32 = 9;
const HT_LEFT: i32 = 10;
const HT_RIGHT: i32 = 11;
const HT_TOP: i32 = 12;
const HT_TOPLEFT: i32 = 13;
const HT_TOPRIGHT: i32 = 14;
const HT_BOTTOM: i32 = 15;
const HT_BOTTOMLEFT: i32 = 16;
const HT_BOTTOMRIGHT: i32 = 17;
const HT_CLOSE: i32 = 20;

const MIN_W: i32 = 400;
const MIN_H: i32 = 300;
/// a pointer that moved less than this between press and release is a click, not a drag
const CLICK_SLOP: i32 = 4;
/// for this long after a remote move the real pointer may not be there yet
const MOVE_LANDING: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    win: isize,
    hit: i32,
    start: (i32, i32),
    rect: Rect,
    zoomed: bool,
    moved: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    Minimize,
    ToggleMaximize,
}

#[derive(Default)]
struct Inner {
    /// where and when the last remote move sent the pointer
    sent: Option<(Instant, (i32, i32))>,
    /// the left button is held on our title bar / border
    press: Option<Press>,
    /// buttons whose press we swallowed: their release is swallowed too
    swallowed: u8,
    last_caption_click: Option<(Instant, (i32, i32))>,
}

#[derive(Default)]
pub struct OwnWindow {
    inner: Mutex<Inner>,
}

fn is_frame(hit: i32) -> bool {
    !matches!(hit, HT_TRANSPARENT | HT_NOWHERE | HT_CLIENT)
}

fn far(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() > CLICK_SLOP || (a.1 - b.1).abs() > CLICK_SLOP
}

/// The window rectangle a drag from the press point to `pt` asks for (None: this part of the frame does not drag).
fn dragged(p: &Press, pt: (i32, i32)) -> Option<Rect> {
    if p.zoomed {
        return None;
    }
    let (dx, dy) = (pt.0 - p.start.0, pt.1 - p.start.1);
    let Rect { mut l, mut t, mut r, mut b } = p.rect;
    if p.hit == HT_CAPTION {
        return Some(Rect { l: l + dx, t: t + dy, r: r + dx, b: b + dy });
    }
    if !(HT_LEFT..=HT_BOTTOMRIGHT).contains(&p.hit) {
        return None;
    }
    if matches!(p.hit, HT_LEFT | HT_TOPLEFT | HT_BOTTOMLEFT) {
        l = (l + dx).min(r - MIN_W);
    }
    if matches!(p.hit, HT_RIGHT | HT_TOPRIGHT | HT_BOTTOMRIGHT) {
        r = (r + dx).max(l + MIN_W);
    }
    if matches!(p.hit, HT_TOP | HT_TOPLEFT | HT_TOPRIGHT) {
        t = (t + dy).min(b - MIN_H);
    }
    if matches!(p.hit, HT_BOTTOM | HT_BOTTOMLEFT | HT_BOTTOMRIGHT) {
        b = (b + dy).max(t + MIN_H);
    }
    Some(Rect { l, t, r, b })
}

/// What a release means. `hit_now` is what lies under the pointer at the release.
/// The close button only minimises: closing from afar would end the session with nobody able to reopen it.
fn released(p: &Press, hit_now: i32, double: bool) -> Act {
    match p.hit {
        HT_MINBUTTON | HT_CLOSE if hit_now == p.hit => Act::Minimize,
        HT_MAXBUTTON if hit_now == p.hit => Act::ToggleMaximize,
        HT_CAPTION if double && !p.moved => Act::ToggleMaximize,
        _ => Act::Nothing,
    }
}

/// Where a button event will land: the pointer itself, except right after a remote move (still on its way).
/// A phone may click long after its last move, and the person at this PC may have moved the mouse since.
fn lands_at(sent: Option<(Instant, (i32, i32))>, now: Instant, cursor: Option<(i32, i32)>) -> Option<(i32, i32)> {
    match sent {
        Some((t, pt)) if now.duration_since(t) < MOVE_LANDING => Some(pt),
        _ => cursor.or(sent.map(|(_, pt)| pt)),
    }
}

impl OwnWindow {
    fn pointer(&self) -> Option<(i32, i32)> {
        let sent = self.inner.lock().unwrap().sent;
        lands_at(sent, Instant::now(), os::cursor())
    }

    /// A remote move to `pt` (screen pixels); drags our window while its title bar or border is held.
    pub fn moved(&self, pt: (i32, i32)) {
        let drag = {
            let mut s = self.inner.lock().unwrap();
            s.sent = Some((Instant::now(), pt));
            match s.press.as_mut() {
                Some(p) => {
                    p.moved |= far(p.start, pt);
                    if p.moved { dragged(p, pt).map(|r| (p.win, r)) } else { None }
                }
                None => None,
            }
        };
        // outside the lock: moving the window calls back into its window procedure
        if let Some((win, r)) = drag {
            os::place(win, r);
        }
    }

    /// A remote button press. true: it was on our own frame and has been dealt with (do not inject it).
    pub fn press(&self, button: u8) -> bool {
        let Some(pt) = self.pointer() else { return false };
        let Some((win, hit)) = os::own_hit(pt).filter(|&(_, hit)| is_frame(hit)) else { return false };
        let pressed = (button == 0).then(|| {
            os::activate(win);
            os::rect(win).map(|rect| Press { win, hit, start: pt, rect, zoomed: os::zoomed(win), moved: false })
        });
        let mut s = self.inner.lock().unwrap();
        s.swallowed |= 1 << button.min(7);
        if let Some(p) = pressed {
            s.press = p;
        }
        true
    }

    /// A remote button release. true: its press was swallowed here, so the release is too.
    pub fn release(&self, button: u8) -> bool {
        let bit = 1 << button.min(7);
        let pt = self.pointer();
        let (press, double) = {
            let mut s = self.inner.lock().unwrap();
            if s.swallowed & bit == 0 {
                return false;
            }
            s.swallowed &= !bit;
            let press = if button == 0 { s.press.take() } else { None };
            let mut double = false;
            if let Some(p) = press.filter(|p| p.hit == HT_CAPTION && !p.moved) {
                let now = Instant::now();
                double = s.last_caption_click.is_some_and(|(t, at)| now - t <= os::double_click_time() && !far(at, p.start));
                s.last_caption_click = if double { None } else { Some((now, p.start)) };
            }
            (press, double)
        };
        if let Some(p) = press {
            let hit_now = os::own_hit(pt.unwrap_or(p.start)).map_or(HT_NOWHERE, |(_, h)| h);
            match released(&p, hit_now, double) {
                Act::Minimize => os::minimize(p.win),
                Act::ToggleMaximize => os::toggle_maximize(p.win),
                Act::Nothing => {}
            }
        }
        true
    }

    /// The session ended or the driver changed: forget whatever is held.
    pub fn cancel(&self) {
        let mut s = self.inner.lock().unwrap();
        s.press = None;
        s.swallowed = 0;
    }
}

/// The same trap from the keyboard (Alt, F10, Alt+Space) and from the taskbar: the window menu runs a loop on
/// our thread too. The app has no menu, so the requests are simply ignored. `win` is the main window's handle.
pub fn block_window_menu(win: isize) {
    os::block_window_menu(win);
}

#[cfg(windows)]
mod os {
    use super::{Duration, Rect};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::*;

    fn hwnd(win: isize) -> HWND {
        HWND(win as *mut core::ffi::c_void)
    }

    pub fn cursor() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p).ok().map(|_| (p.x, p.y)) }
    }

    /// (window, hit-test code) when the top window under `pt` is one of ours.
    pub fn own_hit(pt: (i32, i32)) -> Option<(isize, i32)> {
        unsafe {
            let under = WindowFromPoint(POINT { x: pt.0, y: pt.1 });
            if under.0.is_null() {
                return None;
            }
            let root = GetAncestor(under, GA_ROOT);
            let mut pid = 0u32;
            GetWindowThreadProcessId(root, Some(&mut pid));
            if pid != GetCurrentProcessId() {
                return None;
            }
            let at = ((pt.1 as u32 & 0xFFFF) << 16 | (pt.0 as u32 & 0xFFFF)) as i32 as isize;
            let hit = SendMessageW(root, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(at)));
            Some((root.0 as isize, hit.0 as i32))
        }
    }

    pub fn rect(win: isize) -> Option<Rect> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd(win), &mut r).ok().map(|_| Rect { l: r.left, t: r.top, r: r.right, b: r.bottom }) }
    }

    pub fn zoomed(win: isize) -> bool {
        unsafe { IsZoomed(hwnd(win)).as_bool() }
    }

    pub fn activate(win: isize) {
        unsafe {
            let _ = SetForegroundWindow(hwnd(win));
        }
    }

    pub fn place(win: isize, r: Rect) {
        unsafe {
            let _ = SetWindowPos(hwnd(win), None, r.l, r.t, r.r - r.l, r.b - r.t, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    // posted, so the window changes after the current input event has been handled
    fn command(win: isize, sc: u32) {
        unsafe {
            let _ = PostMessageW(Some(hwnd(win)), WM_SYSCOMMAND, WPARAM(sc as usize), LPARAM(0));
        }
    }

    pub fn minimize(win: isize) {
        command(win, SC_MINIMIZE);
    }

    pub fn toggle_maximize(win: isize) {
        command(win, if zoomed(win) { SC_RESTORE } else { SC_MAXIMIZE });
    }

    pub fn double_click_time() -> Duration {
        Duration::from_millis(unsafe { GetDoubleClickTime() } as u64)
    }

    unsafe extern "system" fn no_menu(win: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        const WM_POPUPSYSTEMMENU: u32 = 0x0313;
        let menu = msg == WM_SYSCOMMAND && matches!(wp.0 as u32 & 0xFFF0, SC_KEYMENU | SC_MOUSEMENU);
        if menu || msg == WM_POPUPSYSTEMMENU {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(win, msg, wp, lp) }
    }

    pub fn block_window_menu(win: isize) {
        unsafe {
            let _ = SetWindowSubclass(hwnd(win), Some(no_menu), 1, 0);
        }
    }
}

#[cfg(not(windows))]
mod os {
    use super::{Duration, Rect};
    pub fn cursor() -> Option<(i32, i32)> { None }
    pub fn own_hit(_: (i32, i32)) -> Option<(isize, i32)> { None }
    pub fn rect(_: isize) -> Option<Rect> { None }
    pub fn zoomed(_: isize) -> bool { false }
    pub fn activate(_: isize) {}
    pub fn place(_: isize, _: Rect) {}
    pub fn minimize(_: isize) {}
    pub fn toggle_maximize(_: isize) {}
    pub fn double_click_time() -> Duration { Duration::from_millis(500) }
    pub fn block_window_menu(_: isize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(hit: i32) -> Press {
        Press { win: 1, hit, start: (500, 100), rect: Rect { l: 100, t: 80, r: 1100, b: 760 }, zoomed: false, moved: false }
    }

    #[test]
    fn only_the_frame_is_ours_to_handle() {
        assert!(!is_frame(HT_CLIENT) && !is_frame(HT_NOWHERE) && !is_frame(HT_TRANSPARENT));
        for hit in [HT_CAPTION, 3, HT_MINBUTTON, HT_MAXBUTTON, HT_LEFT, HT_BOTTOMRIGHT, HT_CLOSE] {
            assert!(is_frame(hit), "{hit}");
        }
    }

    #[test]
    fn buttons_act_only_when_released_on_them_and_close_only_minimises() {
        assert_eq!(released(&press(HT_MINBUTTON), HT_MINBUTTON, false), Act::Minimize);
        assert_eq!(released(&press(HT_MINBUTTON), HT_CLIENT, false), Act::Nothing);
        assert_eq!(released(&press(HT_MAXBUTTON), HT_MAXBUTTON, false), Act::ToggleMaximize);
        assert_eq!(released(&press(HT_CLOSE), HT_CLOSE, false), Act::Minimize);
        assert_eq!(released(&press(HT_CAPTION), HT_CAPTION, false), Act::Nothing);
        assert_eq!(released(&press(HT_CAPTION), HT_CAPTION, true), Act::ToggleMaximize);
    }

    #[test]
    fn the_title_bar_moves_the_window_and_borders_resize_it_within_limits() {
        assert_eq!(dragged(&press(HT_CAPTION), (530, 90)), Some(Rect { l: 130, t: 70, r: 1130, b: 750 }));
        assert_eq!(dragged(&press(HT_RIGHT), (560, 900)), Some(Rect { l: 100, t: 80, r: 1160, b: 760 }));
        assert_eq!(dragged(&press(HT_TOPLEFT), (5000, 5000)), Some(Rect { l: 700, t: 460, r: 1100, b: 760 }));
        assert_eq!(dragged(&press(HT_MINBUTTON), (900, 900)), None);
        assert_eq!(dragged(&Press { zoomed: true, ..press(HT_CAPTION) }, (900, 900)), None);
    }

    #[test]
    fn a_click_lands_where_the_pointer_is_unless_a_move_is_still_on_its_way() {
        let t = Instant::now();
        let sent = Some((t, (10, 10)));
        assert_eq!(lands_at(sent, t + Duration::from_millis(20), Some((90, 90))), Some((10, 10)));
        assert_eq!(lands_at(sent, t + Duration::from_secs(3), Some((90, 90))), Some((90, 90)));
        assert_eq!(lands_at(sent, t + Duration::from_secs(3), None), Some((10, 10)));
        assert_eq!(lands_at(None, t, Some((90, 90))), Some((90, 90)));
    }

    #[test]
    fn a_release_without_a_swallowed_press_is_not_ours() {
        let w = OwnWindow::default();
        assert!(!w.release(0));
        w.inner.lock().unwrap().swallowed = 1 << 2;
        assert!(!w.release(0));
        assert!(w.release(2) && !w.release(2), "swallowed exactly once");
    }
}

/// The same thing for real: an actual top-level window on this desktop, a remote press and release on its title-bar buttons, and
/// the state Windows reports afterwards. (The tests above only check the decisions; this one checks that the window really changes.)
#[cfg(all(test, windows))]
mod real_window {
    use super::*;
    use std::sync::mpsc;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_DESTROY {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }

    /// A window with the ordinary frame (caption, minimise / maximise / close), pumping its messages on its own thread, as the app's does.
    fn window() -> (isize, std::thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let th = std::thread::spawn(move || unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("ZakiLinkOwnWindowTest"), ..Default::default() };
            RegisterClassW(&class);
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("ZakiLinkOwnWindowTest"),
                w!("own window test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                200,
                150,
                900,
                600,
                None,
                None,
                None,
                None,
            )
            .expect("a test window");
            tx.send(h.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
        (rx.recv().unwrap(), th)
    }

    /// The screen point of the title-bar part `want` (found the way Windows answers, scanning the top strip from the right).
    fn find(win: isize, want: i32) -> Option<(i32, i32)> {
        let r = os::rect(win)?;
        for y in (r.t + 4..r.t + 40).step_by(3) {
            for x in (r.l + 20..r.r - 2).rev() {
                if os::own_hit((x, y)).is_some_and(|(w, h)| w == win && h == want) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    fn close_window(win: isize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(win as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    fn until(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..40 {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn a_remote_press_on_the_real_frame_buttons_minimises_maximises_and_never_closes() {
        let (win, th) = window();
        os::activate(win);
        std::thread::sleep(Duration::from_millis(400));
        let r = os::rect(win).unwrap();
        let centre = ((r.l + r.r) / 2, (r.t + r.b) / 2);
        if !os::own_hit(centre).is_some_and(|(w, _)| w == win) {
            eprintln!("SKIPPED: this session has no interactive desktop where the test window can be hit-tested");
            close_window(win);
            th.join().unwrap();
            return;
        }
        let own = OwnWindow::default();
        let click = |pt: (i32, i32)| {
            own.moved(pt);
            assert!(own.press(0), "a press on our own frame is dealt with here, never injected");
            assert!(own.release(0), "...and its release is swallowed too");
        };
        let iconic = || unsafe { IsIconic(HWND(win as *mut _)).as_bool() };
        let zoomed = || unsafe { IsZoomed(HWND(win as *mut _)).as_bool() };
        let restore = || unsafe { let _ = ShowWindow(HWND(win as *mut _), SW_RESTORE); };

        // a press inside the window is not ours (it is injected as usual)
        own.moved(centre);
        assert!(!own.press(0));
        assert!(!own.release(0));

        let min = find(win, HT_MINBUTTON).expect("the minimise button of the frame");
        click(min);
        assert!(until(iconic), "the minimise button minimised the window");
        restore();
        assert!(until(|| !iconic()));

        let max = find(win, HT_MAXBUTTON).expect("the maximise button of the frame");
        click(max);
        assert!(until(zoomed), "the maximise button maximised the window");
        let max = find(win, HT_MAXBUTTON).expect("the restore button of the maximised frame");
        click(max);
        assert!(until(|| !zoomed()), "pressed again it restores the window");

        let close = find(win, HT_CLOSE).expect("the close button of the frame");
        click(close);
        assert!(until(iconic), "the close button only minimises (closing from afar would end the session for good)");
        assert!(unsafe { IsWindow(Some(HWND(win as *mut _))).as_bool() }, "the window is still there");

        close_window(win);
        th.join().unwrap();
    }
}
