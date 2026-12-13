//! Wire protocol between the Zaki Link app and the secure-desktop session agent.
//!
//! Std + serde only. Everything is a closed, size-capped enum: there is no verb that executes a
//! program, touches a file, or reads/writes the registry. Frame format (both directions):
//!
//! ```text
//!   [u32 LE payload_len][u8 kind][payload]
//!   kind 0 = JSON control message  (payload_len 1..=4 KiB)
//!   kind 1 = JPEG frame            (payload_len 1..=4 MiB, agent -> app only)
//! ```

use super::input_event::InputEvent;
use serde::{Deserialize, Serialize};

/// 2: the helper is admin-armed by the service (agent exists only while armed), `Sas` carries a real
/// result and `Alive` heartbeats exist. A proto-1 helper is reported as "update needed".
pub const PROTO: u16 = 2;
/// The agent drops everything (capture, held keys, the connection) this long after the app's last valid message.
pub const LEASE_MS: u64 = 6000;
/// How often the app must send something while armed.
pub const BEAT_MS: u64 = 2000;
/// Max accepted input events per second.
pub const INPUT_RATE: u32 = 600;
/// Minimum gap between two Ctrl+Alt+Del requests.
pub const SAS_MIN_GAP_MS: u64 = 3000;

pub const HEADER_LEN: usize = 5;
pub const MAX_CTRL: usize = 4 * 1024;
pub const MAX_FRAME: usize = 4 * 1024 * 1024;
pub const KIND_CTRL: u8 = 0;
pub const KIND_JPEG: u8 = 1;
/// Longest accepted DOM key code ("ControlRight", "NumpadSubtract" ...).
pub const MAX_KEY_CODE: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoError {
    /// payload_len == 0
    Empty,
    /// payload_len above the cap for its kind
    TooLarge,
    BadKind,
    /// not enough bytes yet
    Incomplete,
    BadUtf8,
    BadJson,
    /// parsed, but a field is out of bounds
    InvalidField,
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ProtoError {}

/* ---------------------------------------------------------------- framing */

pub fn cap_for(kind: u8) -> Result<usize, ProtoError> {
    match kind {
        KIND_CTRL => Ok(MAX_CTRL),
        KIND_JPEG => Ok(MAX_FRAME),
        _ => Err(ProtoError::BadKind),
    }
}

/// Parse the 5 header bytes. Returns (kind, payload_len). The length is validated BEFORE anything
/// is allocated, so a hostile peer can never make us reserve more than the cap.
pub fn parse_header(h: &[u8]) -> Result<(u8, usize), ProtoError> {
    if h.len() < HEADER_LEN {
        return Err(ProtoError::Incomplete);
    }
    let len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
    let kind = h[4];
    if len == 0 {
        return Err(ProtoError::Empty);
    }
    if len > cap_for(kind)? {
        return Err(ProtoError::TooLarge);
    }
    Ok((kind, len))
}

pub fn encode_frame(kind: u8, payload: &[u8], out: &mut Vec<u8>) -> Result<(), ProtoError> {
    let cap = cap_for(kind)?;
    if payload.is_empty() {
        return Err(ProtoError::Empty);
    }
    if payload.len() > cap {
        return Err(ProtoError::TooLarge);
    }
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.push(kind);
    out.extend_from_slice(payload);
    Ok(())
}

/// `buf` starts with 5 reserved bytes followed by a JPEG: fill in the header in place (no copy).
pub fn seal_jpeg_frame(buf: &mut [u8]) -> Result<(), ProtoError> {
    if buf.len() <= HEADER_LEN {
        return Err(ProtoError::Empty);
    }
    let len = buf.len() - HEADER_LEN;
    if len > MAX_FRAME {
        return Err(ProtoError::TooLarge);
    }
    buf[..4].copy_from_slice(&(len as u32).to_le_bytes());
    buf[4] = KIND_JPEG;
    Ok(())
}

/// Decode one frame from the front of `buf`. Returns (kind, payload, bytes consumed).
pub fn decode_frame(buf: &[u8]) -> Result<(u8, &[u8], usize), ProtoError> {
    let (kind, len) = parse_header(buf)?;
    let end = HEADER_LEN + len;
    if buf.len() < end {
        return Err(ProtoError::Incomplete);
    }
    Ok((kind, &buf[HEADER_LEN..end], end))
}

/* ---------------------------------------------------------------- messages */

/// App -> agent.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub enum AppMsg {
    /// `nonce`: the random secret the app was given when an administrator armed the helper (the agent
    /// started by the service requires it; dev agents do not).
    Hello {
        proto: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
    },
    /// Arm the agent (start watching / capturing) with these settings. Sent again to change them.
    Enable { fps: u8, quality: u8, scale_pct: u8 },
    Disable,
    /// Keeps the lease alive.
    Beat,
    /// Send the next frame even if the picture did not change.
    Refresh,
    /// Release every key / button the agent holds down.
    Release,
    Input { ev: InputEvent },
    /// Ctrl+Alt+Del (forwarded by the agent to the service, which calls SendSAS).
    Sas,
}

/// Agent -> app.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub enum HelperMsg {
    HelloAck { proto: u16, ver: String, sas_ready: bool },
    /// The input desktop changed: `secure` = lock screen / UAC / Ctrl+Alt+Del screen.
    Desk { secure: bool },
    Err { code: String },
    /// The real outcome of a Ctrl+Alt+Del request (`code`: sent | policy | no_dll | rate | denied | service).
    Sas { ok: bool, code: String },
    /// Heartbeat while capture is enabled, so the app can tell a live helper with a static lock
    /// screen from a dead one.
    Alive,
}

fn to_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, ProtoError> {
    let json = serde_json::to_vec(msg).map_err(|_| ProtoError::BadJson)?;
    let mut out = Vec::with_capacity(HEADER_LEN + json.len());
    encode_frame(KIND_CTRL, &json, &mut out)?;
    Ok(out)
}

fn from_payload<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, ProtoError> {
    if payload.len() > MAX_CTRL {
        return Err(ProtoError::TooLarge);
    }
    std::str::from_utf8(payload).map_err(|_| ProtoError::BadUtf8)?;
    serde_json::from_slice(payload).map_err(|_| ProtoError::BadJson)
}

pub fn encode_app(msg: &AppMsg) -> Result<Vec<u8>, ProtoError> {
    to_frame(msg)
}
pub fn encode_helper(msg: &HelperMsg) -> Result<Vec<u8>, ProtoError> {
    to_frame(msg)
}

pub fn decode_app(payload: &[u8]) -> Result<AppMsg, ProtoError> {
    let m: AppMsg = from_payload(payload)?;
    validate_app(&m)?;
    Ok(m)
}
pub fn decode_helper(payload: &[u8]) -> Result<HelperMsg, ProtoError> {
    from_payload(payload)
}

/// Field-level sanity checks that serde cannot express.
pub fn validate_app(m: &AppMsg) -> Result<(), ProtoError> {
    if let AppMsg::Hello { nonce: Some(n), .. } = m {
        if !super::arm::nonce_ok(n) {
            return Err(ProtoError::InvalidField);
        }
    }
    if let AppMsg::Input { ev } = m {
        match ev {
            InputEvent::KeyDown { code } | InputEvent::KeyUp { code } => {
                if code.is_empty() || code.len() > MAX_KEY_CODE {
                    return Err(ProtoError::InvalidField);
                }
            }
            InputEvent::MouseMove { x, y } => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(ProtoError::InvalidField);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/* ---------------------------------------------------------------- Gate */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cfg {
    pub fps: u8,
    pub quality: u8,
    pub scale_pct: u8,
}

impl Cfg {
    /// Out-of-range values are clamped, never rejected: fps 1..30, quality 10..95, scale 25..100.
    pub fn clamped(fps: u8, quality: u8, scale_pct: u8) -> Cfg {
        Cfg { fps: fps.clamp(1, 30), quality: quality.clamp(10, 95), scale_pct: scale_pct.clamp(25, 100) }
    }
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { fps: 15, quality: 55, scale_pct: 75 }
    }
}

/// What the agent must do about one decoded message.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Hello accepted: answer with HelloAck.
    Ack,
    /// Hello with a protocol we do not speak: answer with HelloAck (so the app can tell the user to
    /// update the helper) and close.
    AckMismatch,
    Arm(Cfg),
    Disarm,
    Refresh,
    Release,
    Inject(InputEvent),
    Sas,
    /// Valid, no effect (a heartbeat).
    Nothing,
    /// Dropped silently: not armed, lease expired, or rate-limited. Never an error, never extends the lease.
    Ignored,
    /// Protocol violation: close the connection.
    Violation(&'static str),
}

/// Pure state machine deciding what a peer is allowed to do. Time is injected (`now_ms`, any
/// monotonic origin) so every rule is unit-testable without sleeping.
#[derive(Debug)]
pub struct Gate {
    hello: bool,
    armed: bool,
    last_valid: u64,
    created: u64,
    win_start: u64,
    win_count: u32,
    last_sas: Option<u64>,
    /// the nonce a Hello must carry (service-started agents); None = not required (dev / tests)
    required_nonce: Option<String>,
}

impl Gate {
    pub fn new(now_ms: u64) -> Gate {
        Gate::with_nonce(now_ms, None)
    }

    pub fn with_nonce(now_ms: u64, required_nonce: Option<String>) -> Gate {
        Gate { hello: false, armed: false, last_valid: now_ms, created: now_ms, win_start: now_ms, win_count: 0, last_sas: None, required_nonce }
    }

    pub fn armed(&self) -> bool {
        self.armed
    }

    pub fn hello_done(&self) -> bool {
        self.hello
    }

    fn lease_ok(&self, now: u64) -> bool {
        self.armed && now.saturating_sub(self.last_valid) < LEASE_MS
    }

    /// Call periodically (watchdog). Returns true exactly when an armed lease has just expired.
    pub fn tick(&mut self, now: u64) -> bool {
        if self.armed && !self.lease_ok(now) {
            self.armed = false;
            return true;
        }
        false
    }

    /// A connection that never gets armed must not hold the single pipe instance forever.
    pub fn idle_too_long(&self, now: u64, max_idle_ms: u64) -> bool {
        !self.armed && now.saturating_sub(self.last_valid.max(self.created)) >= max_idle_ms
    }

    pub fn on_msg(&mut self, now: u64, msg: AppMsg) -> Action {
        self.tick(now);
        if !self.hello {
            return match msg {
                AppMsg::Hello { proto, nonce } => {
                    if let Some(want) = &self.required_nonce {
                        // a same-user process that learned the image path but not the secret stops here
                        if nonce.as_deref() != Some(want.as_str()) {
                            return Action::Violation("bad_nonce");
                        }
                    }
                    self.hello = true;
                    self.last_valid = now;
                    if proto == PROTO { Action::Ack } else { Action::AckMismatch }
                }
                _ => Action::Violation("no_hello"),
            };
        }
        match msg {
            AppMsg::Hello { .. } => Action::Ignored,
            AppMsg::Enable { fps, quality, scale_pct } => {
                self.armed = true;
                self.last_valid = now;
                Action::Arm(Cfg::clamped(fps, quality, scale_pct))
            }
            AppMsg::Disable => {
                self.last_valid = now;
                if self.armed {
                    self.armed = false;
                    Action::Disarm
                } else {
                    Action::Nothing
                }
            }
            AppMsg::Beat => {
                if self.lease_ok(now) {
                    self.last_valid = now;
                    Action::Nothing
                } else {
                    Action::Ignored
                }
            }
            AppMsg::Refresh => {
                if self.lease_ok(now) {
                    self.last_valid = now;
                    Action::Refresh
                } else {
                    Action::Ignored
                }
            }
            AppMsg::Release => {
                if self.lease_ok(now) {
                    self.last_valid = now;
                    Action::Release
                } else {
                    Action::Ignored
                }
            }
            AppMsg::Input { ev } => {
                if !self.lease_ok(now) || validate_app(&AppMsg::Input { ev: ev.clone() }).is_err() {
                    return Action::Ignored;
                }
                if now.saturating_sub(self.win_start) >= 1000 {
                    self.win_start = now;
                    self.win_count = 0;
                }
                if self.win_count >= INPUT_RATE {
                    return Action::Ignored;
                }
                self.win_count += 1;
                self.last_valid = now;
                Action::Inject(ev)
            }
            AppMsg::Sas => {
                if !self.lease_ok(now) {
                    return Action::Ignored;
                }
                if let Some(prev) = self.last_sas {
                    if now.saturating_sub(prev) < SAS_MIN_GAP_MS {
                        return Action::Ignored;
                    }
                }
                self.last_sas = Some(now);
                self.last_valid = now;
                Action::Sas
            }
        }
    }
}

/* ---------------------------------------------------------------- pipe ACL */

/// Accepts only `S-1-<n>(-<n>)+`, at most 184 characters. Anything else could smuggle extra ACEs
/// into the SDDL string ("S-1-5-21)(A;;GA;;;WD").
pub fn validate_sid(s: &str) -> bool {
    if s.len() > 184 || !s.starts_with("S-1-") {
        return false;
    }
    let mut parts = s["S-1-".len()..].split('-');
    let mut n = 0;
    for p in &mut parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        n += 1;
    }
    n >= 2
}

/// Mandatory label (SACL): Medium integrity, no-write-up. A low-integrity (sandboxed) process cannot
/// open the pipe even though the interactive user's SID is in the DACL.
pub const PIPE_LABEL_SACL: &str = "S:(ML;;NW;;;ME)";

/// DACL of the agent's pipe: SYSTEM full control + the one interactive user, read/write. Nobody
/// else (no Everyone, no Authenticated Users, no Network). Plus the mandatory label above.
pub fn pipe_sddl(sid: &str) -> Result<String, ProtoError> {
    if !validate_sid(sid) {
        return Err(ProtoError::InvalidField);
    }
    Ok(format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{sid}){PIPE_LABEL_SACL}"))
}

/// DACL of the service's SAS pipe: SYSTEM only.
pub const SERVICE_PIPE_SDDL: &str = "D:P(A;;GA;;;SY)";

/// DACL of the admin control pipe: SYSTEM + Administrators ONLY. A standard user (or an
/// administrator's non-elevated, deny-only token) cannot even open it, so arming needs a real UAC
/// consent from an administrator.
pub const ADMIN_CTL_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GRGW;;;BA)";

/// DACL of the optional unattended-arming pipe (only created when an administrator chose
/// unattended mode at install time): SYSTEM + interactively logged-on users.
pub const USER_ARM_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GRGW;;;IU)";

/// DACL of the pipe between the service and the net process (8-3b): SYSTEM + LocalService ONLY (the account the net process runs as).
/// Nobody else, not even an administrator, can open it; and the service also checks the connecting process id.
pub const NET_PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GRGW;;;LS)";
