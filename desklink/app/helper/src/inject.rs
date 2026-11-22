//! Input injection for the secure desktop. Same SendInput / scancode logic as the app's input.rs
//! (the scancode table is the very same shared file), but the geometry is always the primary
//! monitor, which is also exactly what `gdi::Capture` captures, so click mapping stays consistent.
//!
//! Must be called from the thread that owns the current input desktop (the agent's worker).

use crate::gdi::primary_size;
use crate::shared::input_event::{scancode, HeldSet, InputEvent};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

/// Counts what the agent was asked to do. Used by `--no-inject` runs and the tests.
#[derive(Default)]
pub struct Counters {
    pub inputs: AtomicU64,
    pub sas: AtomicU64,
}

pub struct Injector {
    enabled: bool,
    log: bool,
    counters: Arc<Counters>,
    held: HeldSet,
}

impl Injector {
    pub fn new(enabled: bool, log: bool, counters: Arc<Counters>) -> Injector {
        Injector { enabled, log, counters, held: HeldSet::default() }
    }

    pub fn apply(&mut self, ev: InputEvent) {
        if matches!(ev, InputEvent::NextLayout) {
            return; // no layout switching on the secure desktop
        }
        // validate BEFORE anything is counted, logged or injected: an unknown key code or a
        // button/key beyond the cap is dropped, so the held set stays bounded and releasable
        match &ev {
            InputEvent::MouseDown { b } => {
                if !self.held.button_down(*b) {
                    return;
                }
            }
            InputEvent::MouseUp { b } => self.held.button_up(*b),
            InputEvent::KeyDown { code } => {
                if !self.held.key_down(code) {
                    return;
                }
            }
            InputEvent::KeyUp { code } => {
                if scancode(code).is_none() {
                    return;
                }
                self.held.key_up(code);
            }
            _ => {}
        }
        self.counters.inputs.fetch_add(1, Ordering::SeqCst);
        if self.log {
            eprintln!("[dev] input {}", serde_json::to_string(&ev).unwrap_or_default());
        }
        if !self.enabled {
            return;
        }
        match ev {
            InputEvent::MouseMove { x, y } => move_to(x, y),
            InputEvent::MouseDown { b } => button(b, true),
            InputEvent::MouseUp { b } => button(b, false),
            InputEvent::Wheel { dx, dy } => wheel(dx, dy),
            InputEvent::KeyDown { code } => key(&code, true),
            InputEvent::KeyUp { code } => key(&code, false),
            InputEvent::NextLayout => {}
        }
    }

    /// Lift every key and button we are holding (desktop change, disarm, lease expiry, disconnect).
    pub fn release_all(&mut self) {
        let (keys, buttons) = self.held.take_all();
        if !self.enabled {
            return;
        }
        for code in keys {
            key(&code, false);
        }
        for b in buttons {
            button(b, false);
        }
    }

    /// (keys, buttons) currently held (tests).
    pub fn held_counts(&self) -> (usize, usize) {
        self.held.len()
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
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn move_to(nx: f64, ny: f64) {
    let (w, h) = primary_size();
    if w <= 0 || h <= 0 {
        return;
    }
    let px = nx.clamp(0.0, 1.0) * (w as f64 - 1.0);
    let py = ny.clamp(0.0, 1.0) * (h as f64 - 1.0);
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

fn button(b: u8, down: bool) {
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

fn wheel(dx: i32, dy: i32) {
    if dy != 0 {
        send(&[mouse(MOUSEEVENTF_WHEEL, 0, 0, dy)]);
    }
    if dx != 0 {
        send(&[mouse(MOUSEEVENTF_HWHEEL, 0, 0, dx)]);
    }
}

fn key(code: &str, down: bool) {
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
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }]);
}
