//! Remote input injection (Windows SendInput). Keys are sent as hardware scan
//! codes derived from the DOM `KeyboardEvent.code`, so they are layout
//! independent and behave the same as physical key presses on the host.

use crate::capture::Geometry;
use crate::own_window::OwnWindow;
// The event type and the scancode table live in the helper crate's shared sources, so the app and
// the secure-desktop helper can never drift apart (see main.rs for how they are included).
pub use crate::helper_shared::input_event::InputEvent;
#[cfg(windows)]
use crate::helper_shared::input_event::scancode;
use crate::helper_shared::input_event::HeldSet;
use std::sync::Mutex;

/// What is currently held down (bounded and validated: only keys in the scancode table, at most 32),
/// so we can release everything when a session ends or the injecting side changes (otherwise a
/// dropped connection or a switch to the lock screen leaves Shift/Ctrl/mouse stuck).
#[derive(Default)]
pub struct HeldState {
    held: Mutex<HeldSet>,
    /// presses on our own title bar / border are handled here, never injected (see own_window.rs)
    own: OwnWindow,
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub fn init() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    fn send(inputs: &[INPUT]) {
        unsafe {
            SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    /// Moves the pointer; returns the screen pixel it was sent to.
    pub fn move_to(g: Geometry, nx: f64, ny: f64) -> Option<(i32, i32)> {
        if g.width == 0 || g.height == 0 {
            return None;
        }
        let px = g.x as f64 + nx.clamp(0.0, 1.0) * (g.width as f64 - 1.0);
        let py = g.y as f64 + ny.clamp(0.0, 1.0) * (g.height as f64 - 1.0);
        unsafe {
            let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN) as f64, GetSystemMetrics(SM_YVIRTUALSCREEN) as f64);
            let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN) as f64, GetSystemMetrics(SM_CYVIRTUALSCREEN) as f64);
            if vw < 1.0 || vh < 1.0 {
                return None;
            }
            let ax = (((px - vx) * 65535.0) / (vw - 1.0)).round() as i32;
            let ay = (((py - vy) * 65535.0) / (vh - 1.0)).round() as i32;
            send(&[mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, ax, ay, 0)]);
        }
        Some((px.round() as i32, py.round() as i32))
    }

    pub fn button(b: u8, down: bool) {
        let flag = match (b, down) {
            (0, true) => MOUSEEVENTF_LEFTDOWN,
            (0, false) => MOUSEEVENTF_LEFTUP,
            (1, true) => MOUSEEVENTF_MIDDLEDOWN,
            (1, false) => MOUSEEVENTF_MIDDLEUP,
            (2, true) => MOUSEEVENTF_RIGHTDOWN,
            (2, false) => MOUSEEVENTF_RIGHTUP,
            _ => return,
        };
        send(&[mouse(flag, 0, 0, 0)]);
    }

    pub fn wheel(dx: i32, dy: i32) {
        if dy != 0 {
            send(&[mouse(MOUSEEVENTF_WHEEL, 0, 0, dy)]);
        }
        if dx != 0 {
            send(&[mouse(MOUSEEVENTF_HWHEEL, 0, 0, dx)]);
        }
    }

    /// Ask the focused window to switch to the next installed keyboard layout.
    pub fn next_layout() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return;
            }
            const HKL_NEXT: isize = 1;
            let _ = PostMessageW(Some(hwnd), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(HKL_NEXT));
        }
    }

    pub fn key(code: &str, down: bool) {
        let Some((scan, ext)) = scancode(code) else { return };
        let mut flags = KEYEVENTF_SCANCODE;
        if ext {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        send(&[INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }]);
    }
}

pub fn init() {
    #[cfg(windows)]
    win::init();
}

pub fn apply(held: &HeldState, geo: Geometry, ev: InputEvent) {
    #[cfg(windows)]
    match ev {
        InputEvent::MouseMove { x, y } => {
            if let Some(pt) = win::move_to(geo, x, y) {
                crate::local::note_injected(pt);
                held.own.moved(pt);
            }
        }
        InputEvent::MouseDown { b } => {
            if !held.own.press(b) && held.held.lock().unwrap().button_down(b) {
                win::button(b, true);
            }
        }
        InputEvent::MouseUp { b } => {
            if !held.own.release(b) {
                held.held.lock().unwrap().button_up(b);
                win::button(b, false);
            }
        }
        InputEvent::Wheel { dx, dy } => win::wheel(dx, dy),
        InputEvent::KeyDown { code } => {
            // unknown codes and a full set are refused: nothing unreleasable is ever injected
            if held.held.lock().unwrap().key_down(&code) {
                win::key(&code, true);
            }
        }
        InputEvent::KeyUp { code } => {
            held.held.lock().unwrap().key_up(&code);
            win::key(&code, false);
        }
        InputEvent::NextLayout => win::next_layout(),
    }
    #[cfg(not(windows))]
    {
        let _ = (held, geo, ev);
    }
}

pub fn release_all(held: &HeldState) {
    held.own.cancel();
    #[cfg(windows)]
    {
        let (keys, buttons) = held.held.lock().unwrap().take_all();
        for code in keys {
            win::key(&code, false);
        }
        for b in buttons {
            win::button(b, false);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = held;
    }
}
