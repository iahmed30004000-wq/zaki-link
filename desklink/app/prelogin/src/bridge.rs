//! The net process's half of the pre-login bridge (8-3d), pure: which of a viewer's messages mean anything on a PC nobody is signed in to,
//! and what the picture looks like on the relay. Only the page's input events (clamped exactly as `onRemoteInput` clamps them) and "send a
//! picture now" are understood; everything else the viewer may send (Ctrl+Alt+Del, lock, restart, files, clipboard, quality, WebRTC, ...)
//! is not for this host and is dropped without an answer.

use crate::input_event::InputEvent;
use crate::netproto;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum ViewerAct {
    Input(InputEvent),
    Refresh,
}

/// The page's `num(v, lo, hi)`: a number clamped to the range, anything else is `lo`.
fn num(v: Option<&Value>, lo: f64, hi: f64) -> f64 {
    match v.and_then(Value::as_f64) {
        Some(x) if x.is_finite() => x.clamp(lo, hi),
        _ => lo,
    }
}

pub fn viewer_act(m: &Value) -> Option<ViewerAct> {
    match m.get("t").and_then(Value::as_str)? {
        "ctrl" => (m.get("op").and_then(Value::as_str) == Some("refresh")).then_some(ViewerAct::Refresh),
        "input" => {
            let ev = match m.get("k").and_then(Value::as_str)? {
                "mm" => InputEvent::MouseMove { x: num(m.get("x"), 0.0, 1.0), y: num(m.get("y"), 0.0, 1.0) },
                "md" => InputEvent::MouseDown { b: num(m.get("b"), 0.0, 4.0) as u8 },
                "mu" => InputEvent::MouseUp { b: num(m.get("b"), 0.0, 4.0) as u8 },
                "wh" => InputEvent::Wheel { dx: num(m.get("dx"), -2400.0, 2400.0) as i32, dy: num(m.get("dy"), -2400.0, 2400.0) as i32 },
                "kd" => InputEvent::KeyDown { code: m.get("code").and_then(Value::as_str)?.to_string() },
                "ku" => InputEvent::KeyUp { code: m.get("code").and_then(Value::as_str)?.to_string() },
                "lang" => InputEvent::NextLayout,
                _ => return None,
            };
            // what the service would refuse is never sent to it (a refused line ends the net process)
            netproto::input_ok(&ev).then_some(ViewerAct::Input(ev))
        }
        _ => None,
    }
}

/// A picture on the relay: `[u32 BE viewer id][1 = JPEG][payload]` (the relay rewrites the id to ours on the way out).
pub fn frame_binary(viewer: u32, jpeg: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(5 + jpeg.len());
    b.extend_from_slice(&viewer.to_be_bytes());
    b.push(1);
    b.extend_from_slice(jpeg);
    b
}
