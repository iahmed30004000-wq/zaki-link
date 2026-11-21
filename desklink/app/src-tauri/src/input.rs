//! Remote input injection (Windows SendInput). Keys are sent as hardware scan
//! codes derived from the DOM `KeyboardEvent.code`, so they are layout
//! independent and behave the same as physical key presses on the host.

use crate::capture::Geometry;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Deserialize, Debug)]
#[serde(tag = "k")]
pub enum InputEvent {
    /// Absolute pointer position, normalised 0..1 over the captured monitor.
    #[serde(rename = "mm")]
    MouseMove { x: f64, y: f64 },
    #[serde(rename = "md")]
    MouseDown { b: u8 },
    #[serde(rename = "mu")]
    MouseUp { b: u8 },
    /// Wheel deltas in Windows units (120 = one notch). Positive dy = away from user.
    #[serde(rename = "wh")]
    Wheel { dx: i32, dy: i32 },
    #[serde(rename = "kd")]
    KeyDown { code: String },
    #[serde(rename = "ku")]
    KeyUp { code: String },
    /// Switch the host's keyboard layout (Arabic <-> English ...). The viewer's own OS
    /// swallows Alt+Shift / Win+Space, so this is a dedicated command instead of key events.
    #[serde(rename = "lang")]
    NextLayout,
}

/// What is currently held down, so we can release everything when a session
/// ends (otherwise a dropped connection leaves Shift/Ctrl/mouse stuck).
#[derive(Default)]
pub struct HeldState {
    keys: Mutex<HashSet<String>>,
    buttons: Mutex<HashSet<u8>>,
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

    pub fn move_to(g: Geometry, nx: f64, ny: f64) {
        if g.width == 0 || g.height == 0 {
            return;
        }
        let px = g.x as f64 + nx.clamp(0.0, 1.0) * (g.width as f64 - 1.0);
        let py = g.y as f64 + ny.clamp(0.0, 1.0) * (g.height as f64 - 1.0);
        unsafe {
            let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN) as f64, GetSystemMetrics(SM_YVIRTUALSCREEN) as f64);
            let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN) as f64, GetSystemMetrics(SM_CYVIRTUALSCREEN) as f64);
            if vw < 1.0 || vh < 1.0 {
                return;
            }
            let ax = (((px - vx) * 65535.0) / (vw - 1.0)).round() as i32;
            let ay = (((py - vy) * 65535.0) / (vh - 1.0)).round() as i32;
            send(&[mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, ax, ay, 0)]);
        }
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

/// DOM `KeyboardEvent.code` -> (set-1 scancode, extended flag)
fn scancode(code: &str) -> Option<(u16, bool)> {
    let r = match code {
        "Escape" => (0x01, false),
        "Digit1" => (0x02, false), "Digit2" => (0x03, false), "Digit3" => (0x04, false),
        "Digit4" => (0x05, false), "Digit5" => (0x06, false), "Digit6" => (0x07, false),
        "Digit7" => (0x08, false), "Digit8" => (0x09, false), "Digit9" => (0x0A, false),
        "Digit0" => (0x0B, false), "Minus" => (0x0C, false), "Equal" => (0x0D, false),
        "Backspace" => (0x0E, false), "Tab" => (0x0F, false),
        "KeyQ" => (0x10, false), "KeyW" => (0x11, false), "KeyE" => (0x12, false), "KeyR" => (0x13, false),
        "KeyT" => (0x14, false), "KeyY" => (0x15, false), "KeyU" => (0x16, false), "KeyI" => (0x17, false),
        "KeyO" => (0x18, false), "KeyP" => (0x19, false), "BracketLeft" => (0x1A, false),
        "BracketRight" => (0x1B, false), "Enter" => (0x1C, false), "ControlLeft" => (0x1D, false),
        "KeyA" => (0x1E, false), "KeyS" => (0x1F, false), "KeyD" => (0x20, false), "KeyF" => (0x21, false),
        "KeyG" => (0x22, false), "KeyH" => (0x23, false), "KeyJ" => (0x24, false), "KeyK" => (0x25, false),
        "KeyL" => (0x26, false), "Semicolon" => (0x27, false), "Quote" => (0x28, false),
        "Backquote" => (0x29, false), "ShiftLeft" => (0x2A, false), "Backslash" => (0x2B, false),
        "KeyZ" => (0x2C, false), "KeyX" => (0x2D, false), "KeyC" => (0x2E, false), "KeyV" => (0x2F, false),
        "KeyB" => (0x30, false), "KeyN" => (0x31, false), "KeyM" => (0x32, false), "Comma" => (0x33, false),
        "Period" => (0x34, false), "Slash" => (0x35, false), "ShiftRight" => (0x36, false),
        "NumpadMultiply" => (0x37, false), "AltLeft" => (0x38, false), "Space" => (0x39, false),
        "CapsLock" => (0x3A, false),
        "F1" => (0x3B, false), "F2" => (0x3C, false), "F3" => (0x3D, false), "F4" => (0x3E, false),
        "F5" => (0x3F, false), "F6" => (0x40, false), "F7" => (0x41, false), "F8" => (0x42, false),
        "F9" => (0x43, false), "F10" => (0x44, false), "NumLock" => (0x45, false),
        "ScrollLock" => (0x46, false),
        "Numpad7" => (0x47, false), "Numpad8" => (0x48, false), "Numpad9" => (0x49, false),
        "NumpadSubtract" => (0x4A, false), "Numpad4" => (0x4B, false), "Numpad5" => (0x4C, false),
        "Numpad6" => (0x4D, false), "NumpadAdd" => (0x4E, false), "Numpad1" => (0x4F, false),
        "Numpad2" => (0x50, false), "Numpad3" => (0x51, false), "Numpad0" => (0x52, false),
        "NumpadDecimal" => (0x53, false), "IntlBackslash" => (0x56, false),
        "F11" => (0x57, false), "F12" => (0x58, false),
        // extended (E0-prefixed) keys
        "NumpadEnter" => (0x1C, true), "ControlRight" => (0x1D, true), "NumpadDivide" => (0x35, true),
        "PrintScreen" => (0x37, true), "AltRight" => (0x38, true), "Home" => (0x47, true),
        "ArrowUp" => (0x48, true), "PageUp" => (0x49, true), "ArrowLeft" => (0x4B, true),
        "ArrowRight" => (0x4D, true), "End" => (0x4F, true), "ArrowDown" => (0x50, true),
        "PageDown" => (0x51, true), "Insert" => (0x52, true), "Delete" => (0x53, true),
        "MetaLeft" => (0x5B, true), "MetaRight" => (0x5C, true), "ContextMenu" => (0x5D, true),
        _ => return None,
    };
    Some(r)
}

pub fn init() {
    #[cfg(windows)]
    win::init();
}

pub fn apply(held: &HeldState, geo: Geometry, ev: InputEvent) {
    #[cfg(windows)]
    match ev {
        InputEvent::MouseMove { x, y } => win::move_to(geo, x, y),
        InputEvent::MouseDown { b } => {
            held.buttons.lock().unwrap().insert(b);
            win::button(b, true);
        }
        InputEvent::MouseUp { b } => {
            held.buttons.lock().unwrap().remove(&b);
            win::button(b, false);
        }
        InputEvent::Wheel { dx, dy } => win::wheel(dx, dy),
        InputEvent::KeyDown { code } => {
            held.keys.lock().unwrap().insert(code.clone());
            win::key(&code, true);
        }
        InputEvent::KeyUp { code } => {
            held.keys.lock().unwrap().remove(&code);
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
    #[cfg(windows)]
    {
        for code in held.keys.lock().unwrap().drain() {
            win::key(&code, false);
        }
        for b in held.buttons.lock().unwrap().drain() {
            win::button(b, false);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = held;
    }
}
