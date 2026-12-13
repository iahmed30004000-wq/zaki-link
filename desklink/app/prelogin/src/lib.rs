//! The host side of the relay protocol for a PC nobody is logged in to (8-3), as a PURE state machine: no socket, no clock, no randomness,
//! no Windows API. The driver (8-3b, a separate low-rights process) feeds it the relay's text messages with the current time and 16 fresh
//! random bytes, and sends whatever comes back. Everything here is what the app's page does in `onIncoming` / `onAuth` / `acceptIncoming`
//! (the same wire messages, the same HMAC), reduced to what is possible before login: the password only (no return / trust tokens),
//! control only (never files), one viewer by default.
//!
//! Safety properties (tests/core.rs): an empty or short password is refused at construction (an empty HMAC key is computable by anyone);
//! five wrong passwords lock the door for a minute for everybody; a MAC counts only for a challenge this core issued, once; pending
//! requests are few and expire; junk never panics; the Debug text never shows the key or the password.

pub mod bridge;
pub mod net;
/// The closed input events: one definition, the helper crate's own file (the closed language with the service carries them).
#[path = "../../helper/src/shared/input_event.rs"]
#[allow(dead_code)]
pub mod input_event;
/// The closed language with the service: one definition, the helper crate's own file.
#[path = "../../helper/src/shared/netproto.rs"]
#[allow(dead_code)]
pub mod netproto;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A request that is not answered within this time is rejected with `timeout` (the page uses 120 s).
pub const PENDING_MS: u64 = 120_000;
/// After `MAX_FAILS` wrong passwords the door is locked for this long (the page: 5 and 60 s).
pub const LOCK_MS: u64 = 60_000;
pub const MAX_FAILS: u32 = 5;
/// Requests waiting for a MAC at the same time (the relay already limits a viewer to 5; this bounds the sum).
pub const MAX_PENDING: usize = 16;
const MIN_PASSWORD: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct Perms {
    pub control: bool,
    pub files: bool,
    pub secure: bool,
}

impl Default for Perms {
    /// Before login: the viewer may drive the keyboard and mouse, nothing else.
    fn default() -> Perms {
        Perms { control: true, files: false, secure: false }
    }
}

#[derive(Clone, Deserialize)]
pub struct Config {
    pub id: u32,
    pub key: String,
    pub password: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub perms: Perms,
    #[serde(default = "one")]
    pub max_sessions: usize,
}

fn one() -> usize {
    1
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config").field("id", &self.id).field("key", &"<hidden>").field("password", &"<hidden>").field("name", &self.name).field("perms", &self.perms).field("max_sessions", &self.max_sessions).finish()
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(100_000_000..=999_999_999).contains(&self.id) {
            return Err("bad id");
        }
        if !(16..=128).contains(&self.key.len()) {
            return Err("bad key");
        }
        if norm_pw(&self.password).chars().count() < MIN_PASSWORD {
            return Err("password too short");
        }
        if !(1..=8).contains(&self.max_sessions) {
            return Err("bad max_sessions");
        }
        if self.name.chars().count() > 64 {
            return Err("name too long");
        }
        if self.perms.files {
            return Err("no files before login");
        }
        Ok(())
    }
}

/// The page's `normPw`: whitespace removed, upper case.
pub fn norm_pw(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect()
}

/// `HMAC-SHA256(key = password, message = the nonce TEXT)` as lowercase hex, like the page's WebCrypto call. `password` is already normalised.
pub fn hmac_hex(password: &str, nonce_hex: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(password.as_bytes()).expect("hmac takes any key length");
    m.update(nonce_hex.as_bytes());
    hex(&m.finalize().into_bytes())
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len() {
        diff |= (a[i] ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    /// the relay took our id (and says which sessions it kept for us)
    Registered { live: Vec<u32> },
    /// the relay refused the id / key (`id_taken`, `bad_register`)
    RegisterRefused { code: String },
    Accepted { from: u32 },
    Ended { from: u32 },
}

#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Step {
    /// text messages for the relay, in order
    pub send: Vec<Value>,
    pub events: Vec<Event>,
}

struct Pending {
    nonce: String,
    deadline: u64,
}

pub struct HostCore {
    cfg: Config,
    pw: String,
    fails: u32,
    lock_until: u64,
    pending: BTreeMap<u32, Pending>,
    sessions: BTreeSet<u32>,
    screens: Vec<Value>,
}

fn peer_id(v: Option<&Value>) -> Option<u32> {
    u32::try_from(v?.as_u64()?).ok()
}

fn reject(to: u32, reason: &str) -> Value {
    json!({"t":"reject","to":to,"reason":reason})
}

impl HostCore {
    pub fn new(cfg: Config) -> Result<HostCore, &'static str> {
        cfg.validate()?;
        let pw = norm_pw(&cfg.password);
        Ok(HostCore { cfg, pw, fails: 0, lock_until: 0, pending: BTreeMap::new(), sessions: BTreeSet::new(), screens: Vec::new() })
    }

    pub fn is_session(&self, from: u32) -> bool {
        self.sessions.contains(&from)
    }

    /// Everybody accepted right now, in id order.
    pub fn sessions(&self) -> Vec<u32> {
        self.sessions.iter().copied().collect()
    }

    /// An accepted viewer that the permissions let drive the keyboard and mouse.
    pub fn may_control(&self, from: u32) -> bool {
        self.cfg.perms.control && self.is_session(from)
    }

    /// What the viewer is told about the screens in `accept` (the driver knows them; empty until it says).
    pub fn set_screens(&mut self, screens: Vec<Value>) {
        self.screens = screens;
    }

    /// `fresh` only for a NEW instance that knows nothing about sessions an earlier one left (the relay then ends them).
    pub fn register_msg(&self, fresh: bool) -> Value {
        let mut m = json!({"t":"register","id":self.cfg.id,"key":self.cfg.key});
        if fresh {
            m["fresh"] = json!(true);
        }
        m
    }

    pub fn on_message(&mut self, now_ms: u64, nonce: [u8; 16], msg: &Value) -> Step {
        let mut st = Step::default();
        let Some(t) = msg.get("t").and_then(Value::as_str) else { return st };
        match t {
            "registered" => {
                let live: Vec<u32> = msg.get("sessions").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| peer_id(Some(x))).collect()).unwrap_or_default();
                self.sessions = live.iter().copied().collect();
                st.events.push(Event::Registered { live });
            }
            "error" => {
                if let Some(code @ ("id_taken" | "bad_register")) = msg.get("code").and_then(Value::as_str) {
                    st.events.push(Event::RegisterRefused { code: code.to_string() });
                }
            }
            "incoming" => {
                let Some(from) = peer_id(msg.get("from")) else { return st };
                self.on_incoming(now_ms, nonce, from, &mut st);
            }
            "auth" => {
                let (Some(from), Some(mac)) = (peer_id(msg.get("from")), msg.get("mac").and_then(Value::as_str)) else { return st };
                self.on_auth(now_ms, from, mac, &mut st);
            }
            "bye" => {
                let Some(from) = peer_id(msg.get("from")) else { return st };
                self.pending.remove(&from);
                if self.sessions.remove(&from) {
                    st.events.push(Event::Ended { from });
                }
            }
            _ => {}
        }
        st
    }

    fn on_incoming(&mut self, now: u64, nonce: [u8; 16], from: u32, st: &mut Step) {
        if now < self.lock_until {
            st.send.push(reject(from, "locked"));
            return;
        }
        // the same viewer again: it lost its state, the old session is over
        if self.sessions.remove(&from) {
            st.events.push(Event::Ended { from });
        }
        if self.sessions.len() >= self.cfg.max_sessions || (self.pending.len() >= MAX_PENDING && !self.pending.contains_key(&from)) {
            st.send.push(reject(from, "busy"));
            return;
        }
        let nonce = hex(&nonce);
        self.pending.insert(from, Pending { nonce: nonce.clone(), deadline: now + PENDING_MS });
        st.send.push(json!({"t":"challenge","to":from,"nonce":nonce}));
    }

    fn on_auth(&mut self, now: u64, from: u32, mac: &str, st: &mut Step) {
        let Some(p) = self.pending.remove(&from) else { return }; // a MAC counts for a challenge we issued, once
        if now < self.lock_until {
            st.send.push(reject(from, "locked"));
            return;
        }
        if !ct_eq(&hmac_hex(&self.pw, &p.nonce), mac) {
            self.fails += 1;
            if self.fails >= MAX_FAILS {
                self.lock_until = now + LOCK_MS;
                self.fails = 0;
            }
            st.send.push(reject(from, "bad_password"));
            return;
        }
        self.fails = 0;
        if self.sessions.len() >= self.cfg.max_sessions {
            st.send.push(reject(from, "busy"));
            return;
        }
        self.sessions.insert(from);
        let pm = self.cfg.perms;
        st.send.push(json!({"t":"accept","to":from,"perms":{"control":pm.control,"files":pm.files,"secure":pm.secure},"screens":self.screens,"name":self.cfg.name,"caps":{"v":2}}));
        st.events.push(Event::Accepted { from });
    }

    /// Time passes: requests nobody answered are rejected.
    pub fn tick(&mut self, now_ms: u64) -> Step {
        let mut st = Step::default();
        let due: Vec<u32> = self.pending.iter().filter(|(_, p)| now_ms >= p.deadline).map(|(k, _)| *k).collect();
        for from in due {
            self.pending.remove(&from);
            st.send.push(reject(from, "timeout"));
        }
        st
    }
}
