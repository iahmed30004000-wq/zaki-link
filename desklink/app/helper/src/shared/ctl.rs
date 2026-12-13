//! Wire formats of the service's own pipes (all pure; no Windows types).
//!
//! * admin control pipe (`<service>-ctl`, DACL = SYSTEM + Administrators): one JSON line request,
//!   one JSON line answer. Only an ELEVATED administrator process can open it, and the service
//!   verifies the caller's token again after the connect (defence in depth).
//! * user pipe (`<service>-usr`, only exists in unattended mode): same format, `arm` only.
//! * SAS pipe (`<service>-svc`, SYSTEM only): the session agent sends one byte, the service answers
//!   with one byte (`SasReply`), so Ctrl+Alt+Del never reports success when nothing happened.

use super::arm::{ArmError, ArmState, MAX_ARM_MINUTES};
use serde::{Deserialize, Serialize};

/// Longest accepted request line (request lines are tiny; a hostile peer cannot make us buffer more).
pub const MAX_CTL_LINE: usize = 2048;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CtlReq {
    /// Arm for `minutes` (1..=480; more is clamped). `image`: the app exe that will connect.
    Arm {
        minutes: u32,
        #[serde(default)]
        image: Option<String>,
        /// random hex secret the app must present in its Hello (see `arm::nonce_ok`)
        #[serde(default)]
        nonce: Option<String>,
    },
    Disarm,
    Status,
    /// Replace the service's own exe with this signed one (8-2). `exe` = the new file; its signature is the file next to it with `.sig`
    /// added. Anybody may ask (see `upgrade::gate`); only a file signed by the project's key and newer than the installed one is accepted.
    Upgrade { exe: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct CtlResp {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
    #[serde(default)]
    pub armed: bool,
    #[serde(default)]
    pub remaining_s: u64,
    #[serde(default)]
    pub session: u32,
    #[serde(default)]
    pub unattended: bool,
    #[serde(default)]
    pub sas_ready: bool,
    /// when the installed helper was signed (unix seconds; 0 = never, an unsigned build): the app offers an upgrade only for a newer one
    #[serde(default)]
    pub pkg_ts: u64,
}

impl CtlResp {
    pub fn error(code: &str) -> CtlResp {
        CtlResp { ok: false, err: Some(code.to_string()), ..Default::default() }
    }
}

pub fn parse_req(line: &[u8]) -> Result<CtlReq, &'static str> {
    if line.is_empty() || line.len() > MAX_CTL_LINE {
        return Err("bad_request");
    }
    let s = std::str::from_utf8(line).map_err(|_| "bad_request")?;
    // serde does not enforce deny_unknown_fields on unit variants of an internally tagged enum: check the keys ourselves
    let v: serde_json::Value = serde_json::from_str(s.trim()).map_err(|_| "bad_request")?;
    let obj = v.as_object().ok_or("bad_request")?;
    let allowed: &[&str] = match obj.get("op").and_then(|o| o.as_str()) {
        Some("arm") => &["op", "minutes", "image", "nonce"],
        Some("disarm") | Some("status") => &["op"],
        Some("upgrade") => &["op", "exe"],
        _ => return Err("bad_request"),
    };
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("bad_request");
    }
    serde_json::from_value(v).map_err(|_| "bad_request")
}

pub fn encode_line<T: Serialize>(v: &T) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    b
}

pub fn parse_resp(line: &[u8]) -> Option<CtlResp> {
    if line.is_empty() || line.len() > MAX_CTL_LINE {
        return None;
    }
    serde_json::from_slice(line).ok()
}

pub fn arm_error_resp(e: ArmError) -> CtlResp {
    CtlResp::error(e.code())
}

/// Clamp helper shared with the CLI (`--arm 999999` still means 8 h).
pub fn clamp_minutes(m: u32) -> u32 {
    m.clamp(1, MAX_ARM_MINUTES)
}

/* ------------------------------------------------------------------ dispatch */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeKind {
    /// `<service>-ctl`: SYSTEM + Administrators only
    Admin,
    /// `<service>-usr`: interactive users; exists only in unattended mode
    User,
}

/// Who the kernel says is on the other end (filled in by the service from the client's token).
#[derive(Clone, Copy, Debug)]
pub struct Caller {
    pub kind: PipeKind,
    /// the token is elevated AND Administrators is enabled in it
    pub elevated_admin: bool,
    /// the caller's own session: arming is bound to it
    pub session: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub now_ms: u64,
    /// wall clock (unix seconds)
    pub unix_s: u64,
    pub console: Option<u32>,
    /// unattended mode was chosen at install time (read from the admin-only machine config)
    pub unattended_enabled: bool,
    pub sas_ready: bool,
    /// signing time of the installed helper (0 = unsigned build)
    pub pkg_ts: u64,
}

/// Decide one request. Returns the answer and whether the arming state changed.
pub fn dispatch(arm: &mut ArmState, req: &CtlReq, c: &Caller, x: &Ctx) -> (CtlResp, bool) {
    // defence in depth: the pipe DACL already keeps non-admins out of the admin pipe
    if c.kind == PipeKind::Admin && !c.elevated_admin {
        return (CtlResp::error("not_admin"), false);
    }
    if c.kind == PipeKind::User && !x.unattended_enabled {
        return (CtlResp::error("unattended_off"), false);
    }
    arm.expire_wall(x.unix_s);
    let status = |arm: &ArmState| {
        let a = arm.armed(x.now_ms);
        CtlResp {
            ok: true,
            err: None,
            armed: a.is_some(),
            remaining_s: arm.remaining_ms(x.now_ms).map(|m| m.div_ceil(1000)).unwrap_or(0),
            session: a.map(|a| a.session).unwrap_or(0),
            unattended: x.unattended_enabled,
            sas_ready: x.sas_ready,
            pkg_ts: x.pkg_ts,
        }
    };
    match req {
        CtlReq::Status => (status(arm), false),
        // carried out by the service itself (it needs the caller's token and the file system), never here
        CtlReq::Upgrade { .. } => (CtlResp::error("bad_request"), false),
        CtlReq::Disarm => {
            let changed = arm.disarm();
            (status(arm), changed)
        }
        CtlReq::Arm { minutes, image, nonce } => {
            let user = c.kind == PipeKind::User;
            if user && arm.user_rearm_blocked(x.now_ms) {
                // unattended: a re-arm while an arming is valid is ignored (the answer is the current
                // status), and a new one needs a 30 s gap: a user process cannot thrash SYSTEM
                return if arm.armed(x.now_ms).is_some() { (status(arm), false) } else { (arm_error_resp(ArmError::TooSoon), false) };
            }
            match arm.arm_full(x.now_ms, x.unix_s, *minutes, c.session, x.console, image.clone(), nonce.clone(), user) {
                Ok(_) => {
                    if user {
                        arm.note_user_arm(x.now_ms);
                    }
                    (status(arm), true)
                }
                Err(e) => (arm_error_resp(e), false),
            }
        }
    }
}

/* ------------------------------------------------------------------ SAS */

/// Result of a Ctrl+Alt+Del request, as the service reports it to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SasReply {
    /// SendSAS was called and the policy allows it
    Sent,
    /// the SoftwareSASGeneration policy does not let services generate the sequence
    PolicyOff,
    /// sas.dll / SendSAS could not be loaded
    NoDll,
    /// asked again within the minimum gap
    Rate,
    /// the pipe client is not the agent we spawned, or no arming is active
    Denied,
}

impl SasReply {
    pub fn byte(self) -> u8 {
        match self {
            SasReply::Sent => b'K',
            SasReply::PolicyOff => b'P',
            SasReply::NoDll => b'D',
            SasReply::Rate => b'R',
            SasReply::Denied => b'U',
        }
    }
    pub fn from_byte(b: u8) -> Option<SasReply> {
        Some(match b {
            b'K' => SasReply::Sent,
            b'P' => SasReply::PolicyOff,
            b'D' => SasReply::NoDll,
            b'R' => SasReply::Rate,
            b'U' => SasReply::Denied,
            _ => return None,
        })
    }
    /// Stable code shown to the app (`HelperMsg::Sas.code`).
    pub fn code(self) -> &'static str {
        match self {
            SasReply::Sent => "sent",
            SasReply::PolicyOff => "policy",
            SasReply::NoDll => "no_dll",
            SasReply::Rate => "rate",
            SasReply::Denied => "denied",
        }
    }
}

/// What the service needs from Windows to generate the sequence (a fake in tests).
pub trait SasBackend {
    /// SoftwareSASGeneration policy value, if set.
    fn policy(&self) -> Option<u32>;
    /// Load sas.dll and call SendSAS(FALSE). Err = could not (no dll / no export).
    fn send(&self) -> Result<(), ()>;
    /// Is SendSAS available at all (without calling it)?
    fn available(&self) -> bool;
}

pub fn policy_allows_service(p: Option<u32>) -> bool {
    matches!(p, Some(1) | Some(3))
}

/// 'Q' (query): would a request work right now? 'S' (send): do it, rate-limited. Anything else: denied.
pub fn handle_sas_request(b: &dyn SasBackend, req: u8, last: &mut Option<u64>, now_ms: u64, min_gap_ms: u64) -> SasReply {
    match req {
        b'Q' => {
            if !policy_allows_service(b.policy()) {
                SasReply::PolicyOff
            } else if !b.available() {
                SasReply::NoDll
            } else {
                SasReply::Sent
            }
        }
        b'S' => {
            if let Some(t) = *last {
                if now_ms.saturating_sub(t) < min_gap_ms {
                    return SasReply::Rate;
                }
            }
            if !policy_allows_service(b.policy()) {
                return SasReply::PolicyOff;
            }
            *last = Some(now_ms);
            match b.send() {
                Ok(()) => SasReply::Sent,
                Err(()) => SasReply::NoDll,
            }
        }
        _ => SasReply::Denied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        policy: Option<u32>,
        dll: bool,
        calls: Cell<u32>,
    }
    impl SasBackend for Fake {
        fn policy(&self) -> Option<u32> {
            self.policy
        }
        fn send(&self) -> Result<(), ()> {
            if self.dll {
                self.calls.set(self.calls.get() + 1);
                Ok(())
            } else {
                Err(())
            }
        }
        fn available(&self) -> bool {
            self.dll
        }
    }
    fn fake(policy: Option<u32>, dll: bool) -> Fake {
        Fake { policy, dll, calls: Cell::new(0) }
    }

    #[test]
    fn sas_success_only_when_policy_allows_and_call_happened() {
        let f = fake(Some(1), true);
        let mut last = None;
        assert_eq!(handle_sas_request(&f, b'S', &mut last, 10_000, 3000), SasReply::Sent);
        assert_eq!(f.calls.get(), 1);
        let f3 = fake(Some(3), true);
        assert_eq!(handle_sas_request(&f3, b'S', &mut None, 0, 3000), SasReply::Sent);
    }

    #[test]
    fn sas_policy_off_is_reported_and_nothing_is_called() {
        for p in [None, Some(0), Some(2)] {
            let f = fake(p, true);
            assert_eq!(handle_sas_request(&f, b'S', &mut None, 0, 3000), SasReply::PolicyOff, "{p:?}");
            assert_eq!(f.calls.get(), 0, "SendSAS must not be called when the policy forbids it");
            assert_eq!(handle_sas_request(&f, b'Q', &mut None, 0, 3000), SasReply::PolicyOff);
        }
    }

    #[test]
    fn sas_missing_dll_is_reported() {
        let f = fake(Some(1), false);
        assert_eq!(handle_sas_request(&f, b'S', &mut None, 0, 3000), SasReply::NoDll);
        assert_eq!(handle_sas_request(&f, b'Q', &mut None, 0, 3000), SasReply::NoDll);
    }

    #[test]
    fn sas_rate_limit_and_unknown_bytes() {
        let f = fake(Some(1), true);
        let mut last = None;
        assert_eq!(handle_sas_request(&f, b'S', &mut last, 1000, 3000), SasReply::Sent);
        assert_eq!(handle_sas_request(&f, b'S', &mut last, 3999, 3000), SasReply::Rate);
        assert_eq!(f.calls.get(), 1);
        assert_eq!(handle_sas_request(&f, b'S', &mut last, 4000, 3000), SasReply::Sent);
        assert_eq!(handle_sas_request(&f, b'X', &mut last, 99_999, 3000), SasReply::Denied);
        assert_eq!(handle_sas_request(&f, 0, &mut last, 99_999, 3000), SasReply::Denied);
    }

    #[test]
    fn sas_reply_bytes_round_trip() {
        for r in [SasReply::Sent, SasReply::PolicyOff, SasReply::NoDll, SasReply::Rate, SasReply::Denied] {
            assert_eq!(SasReply::from_byte(r.byte()), Some(r));
            assert!(!r.code().is_empty());
        }
        assert_eq!(SasReply::from_byte(b'?'), None);
    }

    #[test]
    fn ctl_requests_parse_strictly() {
        assert_eq!(parse_req(br#"{"op":"arm","minutes":30}"#), Ok(CtlReq::Arm { minutes: 30, image: None, nonce: None }));
        assert_eq!(
            parse_req(br#"{"op":"arm","minutes":5,"image":"C:\\a\\zakilink.exe"}"#),
            Ok(CtlReq::Arm { minutes: 5, image: Some("C:\\a\\zakilink.exe".into()), nonce: None })
        );
        assert_eq!(parse_req(br#"{"op":"disarm"}"#), Ok(CtlReq::Disarm));
        assert_eq!(parse_req(br#"{"op":"status"}"#), Ok(CtlReq::Status));
        for bad in [&b""[..], b"{}", b"{\"op\":\"run\",\"cmd\":\"x\"}", b"{\"op\":\"arm\"}", b"{\"op\":\"arm\",\"minutes\":-1}", b"{\"op\":\"status\",\"x\":1}", b"\xff\xfe"] {
            assert!(parse_req(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        assert!(parse_req(&vec![b' '; MAX_CTL_LINE + 1]).is_err());
    }

    fn admin(elevated: bool, session: u32) -> Caller {
        Caller { kind: PipeKind::Admin, elevated_admin: elevated, session }
    }
    fn user(session: u32) -> Caller {
        Caller { kind: PipeKind::User, elevated_admin: false, session }
    }
    fn ctx(unattended: bool) -> Ctx {
        Ctx { now_ms: 1000, unix_s: 1_700_000_000, console: Some(2), unattended_enabled: unattended, sas_ready: true, pkg_ts: 0 }
    }
    fn arm_req(m: u32) -> CtlReq {
        CtlReq::Arm { minutes: m, image: None, nonce: None }
    }

    #[test]
    fn admin_pipe_needs_an_elevated_admin_token() {
        let mut a = ArmState::new();
        let (r, ch) = dispatch(&mut a, &arm_req(10), &admin(false, 2), &ctx(false));
        assert_eq!((r.ok, r.err.as_deref(), ch), (false, Some("not_admin"), false));
        assert!(a.armed(1000).is_none(), "a non-elevated caller must never arm");
        let (r, ch) = dispatch(&mut a, &arm_req(10), &admin(true, 2), &ctx(false));
        assert!(r.ok && r.armed && ch);
        assert_eq!(r.session, 2);
        assert_eq!(r.remaining_s, 600);
        assert!(!r.unattended);
    }

    #[test]
    fn arm_is_bound_to_the_callers_session_and_the_console() {
        let mut a = ArmState::new();
        let (r, _) = dispatch(&mut a, &arm_req(10), &admin(true, 5), &ctx(false));
        assert_eq!(r.err.as_deref(), Some("not_console_session"));
        let (r, _) = dispatch(&mut a, &arm_req(10), &admin(true, 0), &Ctx { console: Some(0), ..ctx(false) });
        assert_eq!(r.err.as_deref(), Some("bad_session"));
        assert!(a.armed(1000).is_none());
    }

    #[test]
    fn user_pipe_is_dead_unless_unattended_was_chosen_by_an_admin() {
        let mut a = ArmState::new();
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &ctx(false));
        assert_eq!((r.err.as_deref(), ch), (Some("unattended_off"), false));
        assert!(a.armed(1000).is_none());
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &ctx(true));
        assert!(r.ok && r.armed && ch && r.unattended);
        assert!(a.armed(1000).unwrap().unattended);
    }

    #[test]
    fn disarm_status_and_expiry_through_dispatch() {
        let mut a = ArmState::new();
        dispatch(&mut a, &arm_req(1), &admin(true, 2), &ctx(false));
        let (r, ch) = dispatch(&mut a, &CtlReq::Status, &admin(true, 2), &Ctx { now_ms: 1000 + 30_000, ..ctx(false) });
        assert!(r.armed && !ch);
        assert_eq!(r.remaining_s, 30);
        let (r, _) = dispatch(&mut a, &CtlReq::Status, &admin(true, 2), &Ctx { now_ms: 1000 + 60_000, ..ctx(false) });
        assert!(!r.armed, "expired");
        let (r, ch) = dispatch(&mut a, &CtlReq::Disarm, &admin(true, 2), &ctx(false));
        assert!(r.ok && ch == true && !r.armed);
        let (_, ch) = dispatch(&mut a, &CtlReq::Disarm, &admin(true, 2), &ctx(false));
        assert!(!ch, "already disarmed");
    }

    #[test]
    fn clamp_and_errors() {
        assert_eq!(clamp_minutes(0), 1);
        assert_eq!(clamp_minutes(100_000), 480);
        assert_eq!(arm_error_resp(ArmError::NotConsoleSession).err.as_deref(), Some("not_console_session"));
        let line = encode_line(&CtlResp { ok: true, armed: true, remaining_s: 5, ..Default::default() });
        assert_eq!(*line.last().unwrap(), b'\n');
        assert_eq!(parse_resp(&line[..line.len() - 1]).unwrap().remaining_s, 5);
    }

    #[test]
    fn a_flag_name_as_client_image_is_refused_by_the_service() {
        let mut a = ArmState::new();
        for flag in ["--uninstall-service", "--install-service", "--arm", "--disarm", "--status", "--service", "--session-helper", "--dev-agent", "--name", "--pipe"] {
            let req = parse_req(format!(r#"{{"op":"arm","minutes":5,"image":"{flag}"}}"#).as_bytes()).unwrap();
            let (r, ch) = dispatch(&mut a, &req, &admin(true, 2), &ctx(false));
            assert_eq!((r.err.as_deref(), ch), (Some("bad_image"), false), "{flag}");
        }
        assert!(a.armed(1000).is_none());
    }

    #[test]
    fn unattended_rearm_is_ignored_while_armed_and_rate_limited_after() {
        let mut a = ArmState::new();
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &ctx(true));
        assert!(r.ok && ch);
        // again while still armed: ignored, answer = current status, no change (no respawn)
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &Ctx { now_ms: 5000, ..ctx(true) });
        assert!(r.ok && r.armed && !ch);
        // after a disarm (the app left) a new one within 30 s is refused
        a.disarm();
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &Ctx { now_ms: 10_000, ..ctx(true) });
        assert_eq!((r.err.as_deref(), ch), (Some("too_soon"), false));
        let (r, ch) = dispatch(&mut a, &arm_req(10), &user(2), &Ctx { now_ms: 40_000, ..ctx(true) });
        assert!(r.ok && ch);
        // an administrator (UAC) is never rate-limited
        a.disarm();
        let (r, ch) = dispatch(&mut a, &arm_req(10), &admin(true, 2), &Ctx { now_ms: 41_000, ..ctx(true) });
        assert!(r.ok && ch);
    }

    #[test]
    fn the_wall_clock_cap_applies_through_dispatch() {
        let mut a = ArmState::new();
        dispatch(&mut a, &arm_req(480), &admin(true, 2), &ctx(false));
        // monotonic clock barely moved, the wall clock jumped 9 h (sleep): it is over
        let (r, _) = dispatch(&mut a, &CtlReq::Status, &admin(true, 2), &Ctx { now_ms: 2000, unix_s: 1_700_000_000 + 9 * 3600, ..ctx(false) });
        assert!(!r.armed);
    }
}
