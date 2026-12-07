//! Remote input events and the DOM-code -> scancode table. Shared (via `#[path]`) by the Tauri
//! app's `input.rs` and the secure-desktop helper, so the two can never drift apart.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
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

/// DOM `KeyboardEvent.code` -> (set-1 scancode, extended flag)
pub fn scancode(code: &str) -> Option<(u16, bool)> {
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

/// Most keys / buttons a person can really hold at once (with room to spare). Anything beyond is
/// not injected, so a hostile or buggy peer can neither grow the set nor leave unreleasable keys down.
pub const MAX_HELD_KEYS: usize = 32;
pub const MAX_HELD_BUTTONS: usize = 3;

/// What is currently held down by injected input, bounded and validated. A key is only recorded
/// (and therefore only injected) if it is in the scancode table; a button only if it is 0..=2.
#[derive(Default, Debug)]
pub struct HeldSet {
    keys: HashSet<String>,
    buttons: HashSet<u8>,
}

impl HeldSet {
    /// Record a key press. False = reject (unknown key code, or the set is full): do not inject it.
    pub fn key_down(&mut self, code: &str) -> bool {
        if scancode(code).is_none() {
            return false;
        }
        if self.keys.contains(code) {
            return true; // auto-repeat of a held key
        }
        if self.keys.len() >= MAX_HELD_KEYS {
            return false;
        }
        self.keys.insert(code.to_string());
        true
    }

    pub fn key_up(&mut self, code: &str) {
        self.keys.remove(code);
    }

    pub fn button_down(&mut self, b: u8) -> bool {
        if b as usize >= MAX_HELD_BUTTONS {
            return false;
        }
        self.buttons.insert(b);
        true
    }

    pub fn button_up(&mut self, b: u8) {
        self.buttons.remove(&b);
    }

    /// Everything that must be lifted now (desktop switch, disarm, disconnect); the set is emptied.
    pub fn take_all(&mut self) -> (Vec<String>, Vec<u8>) {
        (self.keys.drain().collect(), self.buttons.drain().collect())
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    pub fn len(&self) -> (usize, usize) {
        (self.keys.len(), self.buttons.len())
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    #[test]
    fn unknown_key_codes_are_not_recorded_or_injected() {
        let mut h = HeldSet::default();
        assert!(!h.key_down("NotAKey"));
        assert!(!h.key_down(""));
        assert!(!h.key_down("KeyAAAAAAAAAAAAAAAAAAAAAAAA"));
        assert!(h.is_empty());
        assert!(h.key_down("KeyA"));
        assert_eq!(h.len(), (1, 0));
    }

    #[test]
    fn the_set_is_capped() {
        let mut h = HeldSet::default();
        let codes: Vec<String> = (b'A'..=b'Z').map(|c| format!("Key{}", c as char)).chain((0..10).map(|d| format!("Digit{d}"))).collect();
        let accepted = codes.iter().filter(|c| h.key_down(c)).count();
        assert_eq!(accepted, MAX_HELD_KEYS);
        assert_eq!(h.len().0, MAX_HELD_KEYS);
        assert!(h.key_down("KeyA"), "an already-held key stays valid (auto-repeat)");
        h.key_up("KeyA");
        assert!(h.key_down("F1"), "room again after a release");
    }

    #[test]
    fn buttons_are_validated() {
        let mut h = HeldSet::default();
        assert!(!h.button_down(3));
        assert!(!h.button_down(200));
        assert!(h.button_down(0) && h.button_down(2));
        h.button_up(0);
        assert_eq!(h.len(), (0, 1));
    }

    #[test]
    fn take_all_empties_the_set_so_a_desktop_switch_releases_everything_once() {
        let mut h = HeldSet::default();
        h.key_down("ShiftLeft");
        h.key_down("ControlLeft");
        h.button_down(0);
        let (mut keys, buttons) = h.take_all();
        keys.sort();
        assert_eq!(keys, vec!["ControlLeft".to_string(), "ShiftLeft".to_string()]);
        assert_eq!(buttons, vec![0]);
        assert!(h.is_empty());
        let (k2, b2) = h.take_all();
        assert!(k2.is_empty() && b2.is_empty(), "nothing left to release twice");
    }

    /// What the phone's «special keys» panel sends, button by button (desklink/mobile/test/fixtures/panel_events.json, written by the
    /// phone's own test from the real widget): every message must be an input event this side understands, every code a key it
    /// knows, and every press is let go again, so nothing is left held.
    #[test]
    fn every_message_of_the_phones_special_keys_panel_is_understood_and_released() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/test/fixtures/panel_events.json");
        let text = std::fs::read_to_string(path).expect("the phone's panel fixture");
        let buttons: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        assert!(buttons.len() > 30, "the panel has its buttons");
        for b in &buttons {
            let name = b["button"].as_str().unwrap();
            let mut held = HeldSet::default();
            let events = b["events"].as_array().unwrap();
            assert!(!events.is_empty(), "{name} sends something");
            for e in events {
                match serde_json::from_value::<InputEvent>(e.clone()).unwrap_or_else(|x| panic!("{name}: {e}: {x}")) {
                    InputEvent::KeyDown { code } => assert!(held.key_down(&code), "{name}: the host refuses {code}"),
                    InputEvent::KeyUp { code } => held.key_up(&code),
                    other => panic!("{name}: unexpected {other:?}"),
                }
            }
            assert!(held.is_empty(), "{name}: something stays held");
        }
    }
}
