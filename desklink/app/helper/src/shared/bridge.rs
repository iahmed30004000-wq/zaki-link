//! The policy of the pre-login bridge (8-3d), pure. Viewers that the net process accepted with the password may see the sign-in / lock / UAC
//! desktop and drive it; this decides, for each thing the net process reports, what the service does with the session agent, and which
//! pictures go back. It holds no handles and calls no Windows API, so it is tested here and the service only carries the answers out.
//!
//!   * the agent exists only while somebody is accepted (`AgentWanted`), and it is the service's own child, served on a SYSTEM-only pipe;
//!   * input counts only from somebody who is accepted, at most the agent's own rate, and only the closed events of `input_event`;
//!   * pictures go out only while somebody is accepted, one at a time, never faster than `MIN_FRAME_GAP_MS`, never bigger than the pipe's
//!     line (dropped, never queued: a viewer that cannot keep up simply sees fewer pictures), a refresh lets the next one through at once.
//!
//! What the bridge does NOT carry (by design): Ctrl+Alt+Del, files, clipboard, audio, recording, quality/size changes by the viewer. The
//! picture is whatever the agent captures of the non-"Default" desktop: after sign-in there is nothing to show, and the person's own app
//! (with its accept prompt) takes the id over.

use super::input_event::InputEvent;
use super::netproto::{self, NetMsg, SvcMsg};
use std::collections::BTreeSet;

/// Same as the agent's own input rate (`proto::INPUT_RATE`).
pub const INPUT_PER_SEC: u32 = 600;
/// About 16 pictures a second at most.
pub const MIN_FRAME_GAP_MS: u64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// start (true) / stop (false) the session agent
    AgentWanted(bool),
    Inject(InputEvent),
    /// ask the agent for a picture even if the screen did not change
    Refresh,
}

#[derive(Default)]
pub struct Bridge {
    viewers: BTreeSet<u32>,
    window_start: u64,
    in_window: u32,
    last_frame: Option<u64>,
    refresh_wanted: bool,
}

impl Bridge {
    pub fn new() -> Bridge {
        Bridge::default()
    }

    pub fn viewers(&self) -> usize {
        self.viewers.len()
    }

    pub fn on_net(&mut self, now_ms: u64, m: &NetMsg) -> Vec<Act> {
        match m {
            NetMsg::Accepted { from } => {
                let first = self.viewers.is_empty();
                self.viewers.insert(*from);
                if first {
                    self.last_frame = None;
                    return vec![Act::AgentWanted(true)];
                }
                // somebody else is already watching: the joiner asks for its own first picture (`refresh`, like every viewer after `accept`)
                vec![]
            }
            NetMsg::Ended { from } => {
                if self.viewers.remove(from) && self.viewers.is_empty() {
                    self.refresh_wanted = false;
                    return vec![Act::AgentWanted(false)];
                }
                vec![]
            }
            NetMsg::Input { from, ev } => {
                if !self.viewers.contains(from) || !netproto::input_ok(ev) {
                    return vec![];
                }
                if now_ms < self.window_start || now_ms - self.window_start >= 1000 {
                    self.window_start = now_ms;
                    self.in_window = 0;
                }
                if self.in_window >= INPUT_PER_SEC {
                    return vec![];
                }
                self.in_window += 1;
                vec![Act::Inject(ev.clone())]
            }
            NetMsg::Refresh { from } => {
                if self.viewers.contains(from) {
                    self.refresh_wanted = true;
                    vec![Act::Refresh]
                } else {
                    vec![]
                }
            }
            NetMsg::Status { .. } => vec![],
        }
    }

    /// The net process went away: nobody is accepted any more.
    pub fn reset(&mut self) -> Vec<Act> {
        let was = !self.viewers.is_empty();
        self.viewers.clear();
        self.refresh_wanted = false;
        if was {
            vec![Act::AgentWanted(false)]
        } else {
            vec![]
        }
    }

    /// One picture from the agent: the message for the net process, or nothing (nobody to show it to, too soon, too big, not a JPEG).
    pub fn frame_for_net(&mut self, now_ms: u64, jpeg: &[u8]) -> Option<SvcMsg> {
        let line = self.frame_line_for_net(now_ms, jpeg)?;
        // the line was built by us: parse it back instead of building the message twice
        netproto::parse_svc(&line[..line.len() - 1]).ok()
    }

    /// The same, as the line that goes on the pipe.
    pub fn frame_line_for_net(&mut self, now_ms: u64, jpeg: &[u8]) -> Option<Vec<u8>> {
        if self.viewers.is_empty() || jpeg.len() > netproto::MAX_JPEG {
            return None;
        }
        let soon = self.last_frame.map(|t| now_ms >= t && now_ms - t < MIN_FRAME_GAP_MS).unwrap_or(false);
        if soon && !self.refresh_wanted {
            return None;
        }
        let line = netproto::encode_frame_line(jpeg)?;
        self.last_frame = Some(now_ms);
        self.refresh_wanted = false;
        Some(line)
    }
}

/// The bridge agent serves exactly the service process (its pid is on its command line and the service is the one that started it).
pub fn bridge_client_ok(expected_pid: Option<u32>, actual_pid: u32) -> bool {
    match expected_pid {
        Some(e) => e != 0 && actual_pid == e,
        None => true,
    }
}

/// The command line (after the exe) of the bridge agent: no user, no client image; ONE token per value, and the mode first.
pub fn agent_args(pipe: &str, service_pid: u32, stop_event: &str, expires_secs: u64, nonce: &str, sas_pipe: &str) -> String {
    format!("--session-helper --bridge --pipe {pipe} --service-pid {service_pid} --sas-pipe {sas_pipe} --stop-event {stop_event} --expires-secs {expires_secs} --nonce={nonce}")
}

/// The settings switch exists only where it can work: this helper has the bridge, the net process is installed beside it (it needs the
/// service signing key to be put there) and the PC is in service mode.
pub fn switch_visible(helper_has_bridge: bool, net_exe_installed: bool, service_mode: bool) -> bool {
    helper_has_bridge && net_exe_installed && service_mode
}
