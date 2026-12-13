//! A stdin/stdout adapter around the pure core, for tests: one JSON object per line in, one JSON object per line out.
//!   {"op":"start","config":{...}}                   -> {"send":[],"events":[]}
//!   {"op":"register","fresh":false}                 -> {"send":[<register>],"events":[]}
//!   {"op":"msg","now":<ms>,"nonce":"<32 hex>","msg":{...}}   -> {"send":[...],"events":[...]}
//!   {"op":"tick","now":<ms>}                        -> {"send":[...],"events":[]}
//! It has no network of its own: the test (or, in 8-3b, the driver process) is the network.
use serde_json::Value;
use std::io::{BufRead, Write};
use zakilink_prelogin::{Config, HostCore, Step};

fn nonce(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut core: Option<HostCore> = None;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let now = v.get("now").and_then(Value::as_u64).unwrap_or(0);
        let step = match v.get("op").and_then(Value::as_str) {
            Some("start") => match v.get("config").cloned().and_then(|c| serde_json::from_value::<Config>(c).ok()).map(HostCore::new) {
                Some(Ok(c)) => {
                    core = Some(c);
                    Step::default()
                }
                _ => {
                    let _ = writeln!(out, "{}", serde_json::json!({"error":"bad config"}));
                    let _ = out.flush();
                    continue;
                }
            },
            Some("register") => Step { send: core.as_ref().map(|c| vec![c.register_msg(v.get("fresh").and_then(Value::as_bool).unwrap_or(false))]).unwrap_or_default(), events: vec![] },
            Some("msg") => match (core.as_mut(), v.get("nonce").and_then(Value::as_str).and_then(nonce), v.get("msg")) {
                (Some(c), Some(n), Some(m)) => c.on_message(now, n, m),
                _ => Step::default(),
            },
            Some("tick") => core.as_mut().map(|c| c.tick(now)).unwrap_or_default(),
            _ => Step::default(),
        };
        let _ = writeln!(out, "{}", serde_json::to_string(&step).unwrap_or_default());
        let _ = out.flush();
    }
}
