//! The arming state machine. Pure (time and session ids are injected), so every rule is unit-tested.
//!
//! The SYSTEM service starts DISARMED: no agent exists, nothing is captured, nothing is injected.
//! It becomes armed only when
//!   * an ELEVATED administrator process (UAC consent on the secure desktop) asks over the admin-only
//!     control pipe, or
//!   * unattended mode was chosen at install time by an administrator (stored machine-wide) and the
//!     app asks over the interactive-user pipe.
//! Arming is always bound to one interactive session id and lasts at most `MAX_ARM_MINUTES`.

/// Longest a single arming may last (8 hours).
pub const MAX_ARM_MINUTES: u32 = 480;
/// Longest accepted client image path (a path, never executed).
pub const MAX_IMAGE_LEN: usize = 520;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Armed {
    /// Interactive session the arming is bound to.
    pub session: u32,
    /// Monotonic deadline (ms, same origin as the `now` passed in).
    pub until_ms: u64,
    /// Image path of the app that asked (best-effort check by the agent), if known.
    pub image: Option<String>,
    /// armed by the unattended (no-UAC) path
    pub unattended: bool,
    /// Random secret the app must present in its Hello (hex): one consent then cannot be used by a
    /// same-user process that merely spoofs the client image. None for a manual `--arm` without one.
    pub nonce: Option<String>,
    /// Wall-clock deadline (unix seconds). The monotonic clock may not advance while the PC sleeps, so
    /// the 8 h cap is enforced on both clocks.
    pub until_unix: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmError {
    /// minutes == 0
    NoDuration,
    /// session 0 (services) or 0xFFFFFFFF
    BadSession,
    /// the requested session is not the active console session
    NotConsoleSession,
    BadImage,
    BadNonce,
    /// unattended mode: asked again too soon (or while still armed)
    TooSoon,
}

impl ArmError {
    pub fn code(self) -> &'static str {
        match self {
            ArmError::NoDuration => "bad_duration",
            ArmError::BadSession => "bad_session",
            ArmError::NotConsoleSession => "not_console_session",
            ArmError::BadImage => "bad_image",
            ArmError::BadNonce => "bad_nonce",
            ArmError::TooSoon => "too_soon",
        }
    }
}

/// Minimum gap between two unattended (no-UAC) armings: a user process cannot make SYSTEM respawn
/// the agent over and over.
pub const USER_REARM_GAP_MS: u64 = 30_000;

#[derive(Debug, Default)]
pub struct ArmState {
    cur: Option<Armed>,
    last_user_arm: Option<u64>,
}

/// The client image is only ever a path handed to the agent for comparison. It must be an absolute
/// path (`X:\...` or `\\server\...`): a value such as `--uninstall-service` is refused, whatever
/// else it contains.
pub fn image_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let absolute = (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') || s.starts_with("\\\\");
    absolute && s.len() <= MAX_IMAGE_LEN && !s.chars().any(|c| c.is_control() || c == '"') && !s.ends_with('\\')
}

/// Hex only, 16..=64 characters (it ends up on a command line and in a JSON line).
pub fn nonce_ok(s: &str) -> bool {
    (16..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl ArmState {
    pub const fn new() -> ArmState {
        ArmState { cur: None, last_user_arm: None }
    }

    /// Unattended re-arm policy: ignored while an arming is valid, and at most one per 30 s.
    pub fn user_rearm_blocked(&self, now_ms: u64) -> bool {
        self.armed(now_ms).is_some() || self.last_user_arm.map(|t| now_ms.saturating_sub(t) < USER_REARM_GAP_MS).unwrap_or(false)
    }

    pub fn note_user_arm(&mut self, now_ms: u64) {
        self.last_user_arm = Some(now_ms);
    }

    /// Wall-clock expiry (checked next to the monotonic one). True exactly when one just expired.
    pub fn expire_wall(&mut self, now_unix: u64) -> bool {
        if self.cur.as_ref().map(|a| a.until_unix > 0 && now_unix >= a.until_unix).unwrap_or(false) {
            self.cur = None;
            return true;
        }
        false
    }

    /// Seconds until the wall-clock deadline (None when disarmed).
    pub fn remaining_wall_s(&self, now_unix: u64) -> Option<u64> {
        self.cur.as_ref().map(|a| a.until_unix.saturating_sub(now_unix))
    }

    /// Arm (or re-arm: replaces the previous arming) for `minutes` (clamped to the 8 h cap).
    /// `console` is the active console session right now; arming for any other session is refused.
    pub fn arm(
        &mut self,
        now_ms: u64,
        minutes: u32,
        session: u32,
        console: Option<u32>,
        image: Option<String>,
        unattended: bool,
    ) -> Result<u64, ArmError> {
        self.arm_full(now_ms, 0, minutes, session, console, image, None, unattended)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arm_full(
        &mut self,
        now_ms: u64,
        now_unix: u64,
        minutes: u32,
        session: u32,
        console: Option<u32>,
        image: Option<String>,
        nonce: Option<String>,
        unattended: bool,
    ) -> Result<u64, ArmError> {
        if minutes == 0 {
            return Err(ArmError::NoDuration);
        }
        if session == 0 || session == 0xFFFF_FFFF {
            return Err(ArmError::BadSession);
        }
        if console != Some(session) {
            return Err(ArmError::NotConsoleSession);
        }
        if let Some(i) = &image {
            if !image_ok(i) {
                return Err(ArmError::BadImage);
            }
        }
        if let Some(n) = &nonce {
            if !nonce_ok(n) {
                return Err(ArmError::BadNonce);
            }
        }
        let m = minutes.min(MAX_ARM_MINUTES) as u64;
        let until = now_ms.saturating_add(m * 60_000);
        let until_unix = if now_unix == 0 { 0 } else { now_unix.saturating_add(m * 60) };
        self.cur = Some(Armed { session, until_ms: until, image, unattended, nonce, until_unix });
        Ok(until)
    }

    /// Explicit disarm. True if it was armed.
    pub fn disarm(&mut self) -> bool {
        self.cur.take().is_some()
    }

    /// The live arming, or None (also None once the deadline passed, even before `tick` ran).
    pub fn armed(&self, now_ms: u64) -> Option<&Armed> {
        self.cur.as_ref().filter(|a| now_ms < a.until_ms)
    }

    /// Drop an expired arming. True exactly when one just expired.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if self.cur.as_ref().map(|a| now_ms >= a.until_ms).unwrap_or(false) {
            self.cur = None;
            return true;
        }
        false
    }

    /// The active console session changed (fast user switching, logoff, disconnect): an arming
    /// bound to another session ends. True if it was dropped.
    pub fn on_console_session(&mut self, console: Option<u32>) -> bool {
        if self.cur.as_ref().map(|a| Some(a.session) != console).unwrap_or(false) {
            self.cur = None;
            return true;
        }
        false
    }

    /// The user of `session` logged off / the session was disconnected.
    pub fn on_session_end(&mut self, session: u32) -> bool {
        if self.cur.as_ref().map(|a| a.session == session).unwrap_or(false) {
            self.cur = None;
            return true;
        }
        false
    }

    /// Milliseconds until the arming expires (None when disarmed).
    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        self.armed(now_ms).map(|a| a.until_ms - now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000;

    #[test]
    fn starts_disarmed() {
        let s = ArmState::new();
        assert!(s.armed(0).is_none());
        assert_eq!(s.remaining_ms(0), None);
    }

    #[test]
    fn arm_expires_exactly_at_the_deadline() {
        let mut s = ArmState::new();
        let until = s.arm(1000, 5, 2, Some(2), None, false).unwrap();
        assert_eq!(until, 1000 + 5 * MIN);
        assert!(s.armed(until - 1).is_some());
        assert!(s.armed(until).is_none(), "expired even before tick ran");
        assert!(!s.tick(until - 1));
        assert!(s.tick(until));
        assert!(!s.tick(until + 1), "reported once");
    }

    #[test]
    fn duration_is_capped_at_eight_hours() {
        let mut s = ArmState::new();
        let until = s.arm(0, 100_000, 2, Some(2), None, false).unwrap();
        assert_eq!(until, 480 * MIN);
        assert_eq!(MAX_ARM_MINUTES, 480);
        assert_eq!(s.arm(0, u32::MAX, 2, Some(2), None, false).unwrap(), 480 * MIN);
    }

    #[test]
    fn zero_minutes_is_refused() {
        let mut s = ArmState::new();
        assert_eq!(s.arm(0, 0, 2, Some(2), None, false), Err(ArmError::NoDuration));
        assert!(s.armed(0).is_none());
    }

    #[test]
    fn bound_to_the_console_session() {
        let mut s = ArmState::new();
        assert_eq!(s.arm(0, 5, 3, Some(2), None, false), Err(ArmError::NotConsoleSession));
        assert_eq!(s.arm(0, 5, 3, None, None, false), Err(ArmError::NotConsoleSession));
        assert_eq!(s.arm(0, 5, 0, Some(0), None, false), Err(ArmError::BadSession), "services session never");
        assert_eq!(s.arm(0, 5, 0xFFFF_FFFF, Some(0xFFFF_FFFF), None, false), Err(ArmError::BadSession));
        assert!(s.arm(0, 5, 2, Some(2), None, false).is_ok());
        assert_eq!(s.armed(1).unwrap().session, 2);
    }

    #[test]
    fn session_change_or_logoff_disarms() {
        let mut s = ArmState::new();
        s.arm(0, 5, 2, Some(2), None, false).unwrap();
        assert!(!s.on_console_session(Some(2)), "same console session: stays armed");
        assert!(s.on_console_session(Some(4)), "another user took the console");
        assert!(s.armed(1).is_none());

        s.arm(0, 5, 2, Some(2), None, false).unwrap();
        assert!(s.on_console_session(None), "console disconnected");

        s.arm(0, 5, 2, Some(2), None, false).unwrap();
        assert!(!s.on_session_end(5), "somebody else's logoff is irrelevant");
        assert!(s.on_session_end(2));
        assert!(s.armed(1).is_none());
    }

    #[test]
    fn explicit_disarm_and_rearm() {
        let mut s = ArmState::new();
        assert!(!s.disarm());
        s.arm(0, 5, 2, Some(2), Some("C:\\x\\zakilink.exe".into()), false).unwrap();
        assert!(s.disarm());
        assert!(s.armed(1).is_none());
        s.arm(0, 1, 2, Some(2), None, false).unwrap();
        let until = s.arm(30_000, 10, 2, Some(2), None, true).unwrap();
        assert_eq!(until, 30_000 + 10 * MIN, "re-arming replaces the deadline");
        assert!(s.armed(1).unwrap().unattended);
    }

    #[test]
    fn image_path_is_validated() {
        let mut s = ArmState::new();
        assert_eq!(s.arm(0, 1, 2, Some(2), Some(String::new()), false), Err(ArmError::BadImage));
        assert_eq!(s.arm(0, 1, 2, Some(2), Some("a\nb".into()), false), Err(ArmError::BadImage));
        assert_eq!(s.arm(0, 1, 2, Some(2), Some("x".repeat(MAX_IMAGE_LEN + 1)), false), Err(ArmError::BadImage));
        assert_eq!(s.arm(0, 1, 2, Some(2), Some("a\" --evil".into()), false), Err(ArmError::BadImage), "no quote can break the command line");
        assert_eq!(s.arm(0, 1, 2, Some(2), Some("C:\\dir\\".into()), false), Err(ArmError::BadImage));
        // a flag name is never a path: it cannot reach the agent's command line as an option
        for flag in ["--uninstall-service", "--install-service", "--arm", "--disarm", "--status", "--service", "--session-helper", "--dev-agent", "--unattended", "--enable-sas-policy", "-x", "relative\\zakilink.exe", "zakilink.exe"] {
            assert_eq!(s.arm(0, 1, 2, Some(2), Some(flag.into()), false), Err(ArmError::BadImage), "{flag}");
        }
        assert!(s.arm(0, 1, 2, Some(2), Some("\\\\server\\share\\zakilink.exe".into()), false).is_ok(), "UNC paths are absolute");
        assert!(s.arm(0, 1, 2, Some(2), Some("C:\\Program Files\\Zaki Link\\zakilink.exe".into()), false).is_ok());
    }

    #[test]
    fn nonce_is_hex_only_and_bounded() {
        assert!(nonce_ok(&"ab12".repeat(8)));
        for bad in ["", "abc", "ZZZZZZZZZZZZZZZZ", "--uninstall-service", &"a".repeat(65), "0123456789abcde G"] {
            assert!(!nonce_ok(bad), "{bad}");
        }
        let mut s = ArmState::new();
        assert_eq!(s.arm_full(0, 100, 5, 2, Some(2), None, Some("x y".into()), false), Err(ArmError::BadNonce));
        assert!(s.arm_full(0, 100, 5, 2, Some(2), None, Some("0123456789abcdef".into()), false).is_ok());
        assert_eq!(s.armed(1).unwrap().nonce.as_deref(), Some("0123456789abcdef"));
    }

    #[test]
    fn wall_clock_cap_is_enforced_even_if_the_monotonic_clock_stood_still() {
        let mut s = ArmState::new();
        s.arm_full(0, 1_000_000, 480, 2, Some(2), None, None, false).unwrap();
        assert_eq!(s.armed(1).unwrap().until_unix, 1_000_000 + 480 * 60);
        assert!(!s.expire_wall(1_000_000 + 480 * 60 - 1));
        assert_eq!(s.remaining_wall_s(1_000_000), Some(480 * 60));
        // the PC slept: the wall clock moved 9 h while the monotonic clock did not
        assert!(s.expire_wall(1_000_000 + 9 * 3600));
        assert!(s.armed(1).is_none());
    }

    #[test]
    fn unattended_rearm_is_blocked_while_armed_and_rate_limited() {
        let mut s = ArmState::new();
        assert!(!s.user_rearm_blocked(0));
        s.arm_full(0, 0, 5, 2, Some(2), None, None, true).unwrap();
        s.note_user_arm(0);
        assert!(s.user_rearm_blocked(1000), "still armed");
        s.disarm();
        assert!(s.user_rearm_blocked(USER_REARM_GAP_MS - 1), "30 s gap since the last unattended arming");
        assert!(!s.user_rearm_blocked(USER_REARM_GAP_MS));
    }
}
