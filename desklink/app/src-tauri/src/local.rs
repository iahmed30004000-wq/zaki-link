//! «Host first»: when the person sitting at this PC moves the real mouse, what the remote viewers send for the pointer waits until they
//! stop (the same idea as the «who has priority» switch of other remote tools). The decision is made in ui/mv-gate.js; this file only
//! answers one question: how long ago did the LOCAL person last move the mouse?
//!
//! Our own injected moves must not count as local: every position we inject is remembered (a short ring), and a cursor position that
//! matches one of them (within a few pixels: absolute coordinates are rounded) is ours. Anything else that moved the cursor is a person.
#![cfg_attr(not(windows), allow(dead_code))]
use std::sync::Mutex;

pub const TOLERANCE: i32 = 3;
const RING: usize = 24;
const STALE_MS: u64 = 1000;

#[derive(Default)]
pub struct Watch {
    last_seen: Option<(i32, i32)>,
    injected: Vec<(i32, i32)>,
    local_at: Option<u64>,
    last_at: Option<u64>, // when `seen` last ran: after a long gap the old position means nothing
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= TOLERANCE && (a.1 - b.1).abs() <= TOLERANCE
}

impl Watch {
    /// we moved the pointer to `pt` ourselves
    pub fn injected(&mut self, pt: (i32, i32)) {
        if self.injected.len() >= RING {
            self.injected.remove(0);
        }
        self.injected.push(pt);
    }

    /// the cursor is at `pos` at time `now` (ms, any steady clock)
    pub fn seen(&mut self, pos: (i32, i32), now: u64) {
        if self.last_at.map_or(true, |t| now.saturating_sub(t) > STALE_MS) {
            self.last_seen = None; // a new look (first poll, or the polling was off for a while): nothing to compare with
            self.injected.clear();
        }
        self.last_at = Some(now);
        let moved = self.last_seen.map_or(false, |p| p != pos);
        self.last_seen = Some(pos);
        if moved && !self.injected.iter().any(|&i| near(i, pos)) {
            self.local_at = Some(now);
            self.injected.clear(); // a person took the mouse: what we sent before is history
        }
    }

    /// ms since the person last moved the mouse; `u64::MAX` = not since we started looking
    pub fn idle(&self, now: u64) -> u64 {
        self.local_at.map_or(u64::MAX, |t| now.saturating_sub(t))
    }
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { last_seen: None, injected: Vec::new(), local_at: None, last_at: None });

fn clock_ms() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn note_injected(pt: (i32, i32)) {
    WATCH.lock().unwrap_or_else(|e| e.into_inner()).injected(pt);
}

/// ms since the person at this PC last moved the mouse (`u64::MAX` = never, or not on Windows)
pub fn idle_ms() -> u64 {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut p = POINT::default();
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        if unsafe { GetCursorPos(&mut p) }.is_ok() {
            w.seen((p.x, p.y), clock_ms());
        }
        w.idle(clock_ms())
    }
    #[cfg(not(windows))]
    {
        let _ = clock_ms();
        u64::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_moved_it_yet() {
        let w = Watch::default();
        assert_eq!(w.idle(5000), u64::MAX);
    }

    #[test]
    fn a_move_nobody_sent_is_the_person() {
        let mut w = Watch::default();
        w.seen((10, 10), 0); // first look: just where it is
        w.seen((50, 60), 100);
        assert_eq!(w.idle(100), 0);
        assert_eq!(w.idle(1100), 1000);
    }

    #[test]
    fn what_we_injected_is_not_the_person_even_a_few_pixels_off_or_a_step_behind() {
        let mut w = Watch::default();
        w.seen((0, 0), 0);
        w.injected((100, 100));
        w.injected((120, 130));
        w.seen((101, 99), 50); // rounding
        w.seen((120, 130), 100);
        assert_eq!(w.idle(200), u64::MAX);
        w.injected((200, 200));
        w.injected((210, 210));
        w.seen((200, 200), 300); // the cursor is one step behind what we sent
        assert_eq!(w.idle(300), u64::MAX);
    }

    #[test]
    fn the_person_moving_after_our_moves_counts_and_the_ring_is_bounded() {
        let mut w = Watch::default();
        w.seen((0, 0), 0);
        for i in 0..100 {
            w.injected((i * 10, i * 10));
        }
        assert!(w.injected.len() <= RING);
        w.seen((5, 500), 1000);
        assert_eq!(w.idle(1000), 0);
        assert!(w.injected.is_empty());
    }

    #[test]
    fn a_long_gap_between_looks_forgets_the_old_position() {
        let mut w = Watch::default();
        w.seen((0, 0), 0);
        w.seen((900, 900), 5000); // polling was off, the cursor is simply somewhere else now
        assert_eq!(w.idle(5000), u64::MAX);
        w.seen((10, 10), 5100);
        assert_eq!(w.idle(5100), 0);
    }

    #[test]
    fn standing_still_is_not_a_move() {
        let mut w = Watch::default();
        w.seen((3, 3), 0);
        w.seen((3, 3), 500);
        assert_eq!(w.idle(500), u64::MAX);
    }
}
