//! The closed language between the SYSTEM service and the separate low-rights net process (`zakilink-net`, run as LocalService; 8-3b).
//! The service has no network code at all; the process that talks to the relay has no rights beyond LocalService and reaches the
//! service only through ONE named pipe (SYSTEM + LocalService), speaking only this:
//!
//!   service -> net : `start` (relay address, id, key, password, name, max sessions) | `stop`
//!   net -> service : `status` (connecting | online | refused | offline [+ a short code]) | `accepted` (from) | `ended` (from)
//!
//! One JSON object per line, at most `MAX_LINE` bytes, only the keys listed, nothing else is understood. The net process cannot ask
//! the service to arm, run, read or write anything.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

pub const MAX_LINE: usize = 1024;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum SvcMsg {
    Start(NetStart),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetState {
    Connecting,
    Online,
    Refused,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum NetMsg {
    Status {
        state: NetState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    Accepted { from: u32 },
    Ended { from: u32 },
}

pub fn encode_line<T: Serialize>(v: &T) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    b
}

fn object_with_keys(line: &[u8], allowed: &dyn Fn(&str) -> Option<&'static [&'static str]>) -> Result<Value, &'static str> {
    if line.is_empty() || line.len() > MAX_LINE {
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
    let v = object_with_keys(line, &|op| match op {
        "start" => Some(&["op", "relay", "id", "key", "password", "name", "max_sessions"][..]),
        "stop" => Some(&["op"][..]),
        _ => None,
    })?;
    let m: SvcMsg = serde_json::from_value(v).map_err(|_| "bad_request")?;
    if let SvcMsg::Start(s) = &m {
        if !start_ok(s) {
            return Err("bad_request");
        }
    }
    Ok(m)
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
    let v = object_with_keys(line, &|op| match op {
        "status" => Some(&["op", "state", "code"][..]),
        "accepted" | "ended" => Some(&["op", "from"][..]),
        _ => None,
    })?;
    let m: NetMsg = serde_json::from_value(v).map_err(|_| "bad_request")?;
    if let NetMsg::Status { code: Some(c), .. } = &m {
        if !short_code_ok(c) {
            return Err("bad_request");
        }
    }
    Ok(m)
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

/// How long the service waits before it starts the net process again after it ended: 2 s doubling up to a minute.
pub fn restart_delay_ms(failures: u32) -> u64 {
    2_000u64.saturating_mul(1u64 << failures.min(10)).min(60_000)
}
