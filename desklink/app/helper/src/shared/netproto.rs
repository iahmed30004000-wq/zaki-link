//! The closed language between the SYSTEM service and the separate low-rights net process (`zakilink-net`, run as LocalService; 8-3b).
//! The service has no network code at all; the process that talks to the relay has no rights beyond LocalService and reaches the
//! service only through ONE named pipe (SYSTEM + LocalService), speaking only this:
//!
//!   service -> net : `start` (relay address, id, key, password, name, max sessions) | `stop` | `frame` (one JPEG of the sign-in screen)
//!   net -> service : `status` (connecting | online | refused | offline [+ a short code]) | `accepted` (from) | `ended` (from)
//!                    | `input` (from, one keyboard / mouse event) | `refresh` (from)
//!
//! One JSON object per line, at most `MAX_LINE` bytes (a `frame` may be up to `MAX_FRAME_LINE`), only the keys listed, nothing else is
//! understood. The net process cannot ask the service to arm, run, read or write anything: `input` / `refresh` only mean "this viewer, who
//! was accepted with the password, typed / clicked / wants a fresh picture", and the service decides what that is worth (bridge.rs).

use super::input_event::{scancode, InputEvent};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::ops::Deref;

pub const MAX_LINE: usize = 1024;
/// Only a picture may be longer than `MAX_LINE`: a base64 JPEG of at most `MAX_JPEG` bytes.
pub const MAX_JPEG: usize = 400_000;
pub const MAX_FRAME_LINE: usize = 560_000;
/// The relay closes a socket with this reason when the same id + key registers again (the person's app after sign-in).
/// Longest accepted DOM key code (the same number as `proto::MAX_KEY_CODE`; this file must not depend on `proto`, the net process includes it).
const MAX_KEY_CODE: usize = 24;
pub const REPLACED: &str = "replaced";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetStart {
    pub relay: String,
    pub id: u32,
    pub key: String,
    pub password: String,
    pub name: String,
    pub max_sessions: usize,
}

impl fmt::Debug for NetStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetStart").field("relay", &self.relay).field("id", &self.id).field("key", &"<hidden>").field("password", &"<hidden>").field("name", &self.name).field("max_sessions", &self.max_sessions).finish()
    }
}

/// A picture as it travels on the pipe (base64); never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Jpeg64(pub String);

impl fmt::Debug for Jpeg64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Jpeg64(<{} chars>)", self.0.len())
    }
}
impl Deref for Jpeg64 {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl From<&str> for Jpeg64 {
    fn from(s: &str) -> Jpeg64 {
        Jpeg64(s.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum SvcMsg {
    Start(NetStart),
    Stop,
    Frame { jpeg: Jpeg64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetState {
    Connecting,
    Online,
    Refused,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum NetMsg {
    Status {
        state: NetState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    Accepted { from: u32 },
    Ended { from: u32 },
    Input { from: u32, ev: InputEvent },
    Refresh { from: u32 },
}

pub fn encode_line<T: Serialize>(v: &T) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    b
}

fn object_with_keys(line: &[u8], max: usize, allowed: &dyn Fn(&str) -> Option<&'static [&'static str]>) -> Result<Value, &'static str> {
    if line.is_empty() || line.len() > max {
        return Err("bad_request");
    }
    let v: Value = serde_json::from_slice(line).map_err(|_| "bad_request")?;
    let obj = v.as_object().ok_or("bad_request")?;
    let keys = allowed(obj.get("op").and_then(Value::as_str).ok_or("bad_request")?).ok_or("bad_request")?;
    if obj.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err("bad_request");
    }
    Ok(v)
}

fn short_code_ok(c: &str) -> bool {
    !c.is_empty() && c.len() <= 24 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

pub fn parse_svc(line: &[u8]) -> Result<SvcMsg, &'static str> {
    let v = object_with_keys(line, MAX_FRAME_LINE, &|op| match op {
        "start" => Some(&["op", "relay", "id", "key", "password", "name", "max_sessions"][..]),
        "stop" => Some(&["op"][..]),
        "frame" => Some(&["op", "jpeg"][..]),
        _ => None,
    })?;
    let m: SvcMsg = serde_json::from_value(v).map_err(|_| "bad_request")?;
    match &m {
        SvcMsg::Start(s) if !start_ok(s) => return Err("bad_request"),
        SvcMsg::Frame { jpeg } if decode_jpeg(jpeg).is_none() => return Err("bad_request"),
        SvcMsg::Start(_) | SvcMsg::Stop if line.len() > MAX_LINE => return Err("bad_request"),
        _ => {}
    }
    Ok(m)
}

/// A base64 picture back to bytes: 4..=`MAX_JPEG` bytes and a JPEG start marker, or nothing.
pub fn decode_jpeg(b64: &str) -> Option<Vec<u8>> {
    if b64.len() > MAX_JPEG / 3 * 4 + 8 {
        return None;
    }
    let b = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    (b.len() >= 4 && b.len() <= MAX_JPEG && b[0] == 0xFF && b[1] == 0xD8).then_some(b)
}

/// The line that carries one picture to the net process (`None` = not a picture we would send).
pub fn encode_frame_line(jpeg: &[u8]) -> Option<Vec<u8>> {
    if jpeg.len() < 4 || jpeg.len() > MAX_JPEG || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
    Some(encode_line(&SvcMsg::Frame { jpeg: Jpeg64(b64) }))
}

/// Is this event one the injector would act on? (the same limits the agent's own gate keeps)
pub fn input_ok(ev: &InputEvent) -> bool {
    match ev {
        InputEvent::MouseMove { x, y } => x.is_finite() && y.is_finite() && (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y),
        InputEvent::MouseDown { b } | InputEvent::MouseUp { b } => *b <= 2,
        InputEvent::Wheel { dx, dy } => dx.abs() <= 2400 && dy.abs() <= 2400,
        InputEvent::KeyDown { code } | InputEvent::KeyUp { code } => code.len() <= MAX_KEY_CODE && scancode(code).is_some(),
        InputEvent::NextLayout => true,
    }
}

fn ev_keys_ok(ev: &Value) -> bool {
    let Some(o) = ev.as_object() else { return false };
    let allowed: &[&str] = match o.get("k").and_then(Value::as_str) {
        Some("mm") => &["k", "x", "y"],
        Some("md") | Some("mu") => &["k", "b"],
        Some("wh") => &["k", "dx", "dy"],
        Some("kd") | Some("ku") => &["k", "code"],
        Some("lang") => &["k"],
        _ => return false,
    };
    o.keys().all(|k| allowed.contains(&k.as_str()))
}

/// The rules every start / stored / handed-over credential set must meet.
pub fn start_ok(s: &NetStart) -> bool {
    let pw = s.password.chars().filter(|c| !c.is_whitespace()).count();
    relay_url_ok(&s.relay)
        && (100_000_000..=999_999_999).contains(&s.id)
        && (16..=128).contains(&s.key.len())
        && (8..=128).contains(&pw)
        && s.name.chars().count() <= 64
        && (1..=8).contains(&s.max_sessions)
}

pub fn parse_net(line: &[u8]) -> Result<NetMsg, &'static str> {
    let v = object_with_keys(line, MAX_LINE, &|op| match op {
        "status" => Some(&["op", "state", "code"][..]),
        "accepted" | "ended" | "refresh" => Some(&["op", "from"][..]),
        "input" => Some(&["op", "from", "ev"][..]),
        _ => None,
    })?;
    if v.get("op").and_then(Value::as_str) == Some("input") && !v.get("ev").map(ev_keys_ok).unwrap_or(false) {
        return Err("bad_request");
    }
    let m: NetMsg = serde_json::from_value(v).map_err(|_| "bad_request")?;
    match &m {
        NetMsg::Status { code: Some(c), .. } if !short_code_ok(c) => return Err("bad_request"),
        NetMsg::Input { ev, .. } if !input_ok(ev) => return Err("bad_request"),
        _ => {}
    }
    Ok(m)
}

/// The relay told us the same id + key registered somewhere else (the person's own app, after they signed in): step aside, do not fight.
pub fn yields_to_app(code: Option<&str>) -> bool {
    code == Some(REPLACED)
}

/// `wss://host[:port]` for any host, `ws://host[:port]` only for this PC itself (tests): no credentials, path, query or fragment.
pub fn relay_url_ok(url: &str) -> bool {
    if url.is_empty() || url.len() > 200 {
        return false;
    }
    let (rest, secure) = if let Some(r) = url.strip_prefix("wss://") {
        (r, true)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (r, false)
    } else {
        return false;
    };
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if host.is_empty() || host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    if let Some(p) = port {
        match p.parse::<u32>() {
            Ok(n) if (1..=65535).contains(&n) && p.bytes().all(|b| b.is_ascii_digit()) => {}
            _ => return false,
        }
    }
    secure || host == "127.0.0.1" || host == "localhost"
}

/// The pre-login host runs only if the administrator chose service mode AND the separate pre-login switch AND the credentials are stored.
pub fn should_run(unattended: bool, prelogin_switch: bool, have_credentials: bool) -> bool {
    unattended && prelogin_switch && have_credentials
}

/// Must the service write its status file now? The app reads the arming AND the net process's state from it, so both count.
pub fn status_publish_needed(arming_changed: bool, last_net: &str, net: &str) -> bool {
    arming_changed || last_net != net
}

/// Must a change of the net process's state wake the service's supervisor (which sleeps until something happens) so that it publishes?
pub fn net_change_wakes(old: u8, new: u8) -> bool {
    old != new
}

/// How long the service waits before it starts the net process again after it ended: 2 s doubling up to a minute.
pub fn restart_delay_ms(failures: u32) -> u64 {
    2_000u64.saturating_mul(1u64 << failures.min(10)).min(60_000)
}
