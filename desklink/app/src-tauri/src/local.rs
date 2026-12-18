//! «Host first»: when the person sitting at this PC moves the real mouse, what the remote viewers send for the pointer waits until they
//! stop (the same idea as the «who has priority» switch of other remote tools). The decision is made in ui/mv-gate.js; this file only
//! answers one question: how long ago did the LOCAL person last move the mouse?
//!
//! Our own injected moves must not count as local: every position we inject is remembered (a short ring), and a cursor position that
//! matches one of them (within a few pixels: absolute coordinates are rounded) is ours. Anything else that moved the cursor is a person.
//!
//! Looking at the cursor is done by a thread of its own (`set_watching`), so the answer stays right when the window is hidden or minimised and
//! the page's timers run slowly. Without that thread (the page never asked for it) `idle_ms` looks at the cursor itself, as before.
#![cfg_attr(not(windows), allow(dead_code))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// How often the thread looks at the cursor. Our own moves are remembered for a second, so this is much finer than it needs to be.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Looks at the cursor every `period` until `stop` is set. The cursor and the clock are parameters so a test can drive it.
fn run_loop(watch: &Mutex<Watch>, stop: &AtomicBool, read: impl Fn() -> Option<(i32, i32)>, now: impl Fn() -> u64, period: Duration) {
    while !stop.load(Ordering::Relaxed) {
        if let Some(p) = read() {
            watch.lock().unwrap_or_else(|e| e.into_inner()).seen(p, now());
        }
        std::thread::sleep(period);
    }
}

#[cfg(windows)]
fn cursor_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| (p.x, p.y))
}
#[cfg(not(windows))]
fn cursor_pos() -> Option<(i32, i32)> {
    None
}

/// The stop flag of the looking thread while there is one.
static LOOKER: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// Starts (`on`) or stops the thread that looks at the cursor. The page switches it on only while the «owner first» setting is on AND somebody
/// is connected, so nothing is watched otherwise. Switching on twice keeps the one thread; off ends it within one look.
pub fn set_watching(on: bool) {
    let mut g = LOOKER.lock().unwrap_or_else(|e| e.into_inner());
    if !on {
        if let Some(stop) = g.take() {
            stop.store(true, Ordering::Relaxed);
        }
        return;
    }
    if g.is_some() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let mine = stop.clone();
    if std::thread::Builder::new().name("zl-local-watch".into()).spawn(move || run_loop(&WATCH, &mine, cursor_pos, clock_ms, LOOK_EVERY)).is_ok() {
        *g = Some(stop);
    }
}

fn watching() -> bool {
    LOOKER.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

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
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        if !watching() {
            if let Some(p) = cursor_pos() {
                w.seen(p, clock_ms()); // nobody is looking in the background: look now
            }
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
    fn the_looking_thread_notices_a_move_nobody_asked_about_and_stops_when_told() {
        use std::sync::atomic::AtomicU64;
        let watch = Arc::new(Mutex::new(Watch::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let pos = Arc::new(AtomicU64::new(0)); // x in the high half, y in the low half
        let clock = Arc::new(AtomicU64::new(0));
        let (w2, s2, p2, c2) = (watch.clone(), stop.clone(), pos.clone(), clock.clone());
        let t = std::thread::spawn(move || {
            run_loop(
                &w2,
                &s2,
                || {
                    let v = p2.load(Ordering::Relaxed);
                    Some(((v >> 32) as i32, (v & 0xffff_ffff) as i32))
                },
                || c2.load(Ordering::Relaxed),
                Duration::from_millis(2),
            )
        });
        let wait_for = |f: &dyn Fn() -> bool| {
            for _ in 0..500 {
                if f() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            false
        };
        // it looks at a still cursor: nothing moved
        clock.store(100, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(watch.lock().unwrap().idle(100), u64::MAX);
        // the cursor moves although nobody called anything: the thread saw it
        clock.store(200, Ordering::Relaxed);
        pos.store((50u64 << 32) | 60, Ordering::Relaxed);
        assert!(wait_for(&|| watch.lock().unwrap().idle(200) == 0), "the person's move was noticed by the thread alone");
        // a move that matches one we injected is not the person
        clock.store(300, Ordering::Relaxed);
        watch.lock().unwrap().injected((300, 400));
        pos.store((300u64 << 32) | 400, Ordering::Relaxed);
        assert!(wait_for(&|| watch.lock().unwrap().idle(300) == 100), "our own move did not reset the idle time");
        // told to stop, it stops: later moves are not seen
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        clock.store(900, Ordering::Relaxed);
        pos.store((700u64 << 32) | 800, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(watch.lock().unwrap().idle(900), 700, "after the stop nothing looks any more");
    }

    #[test]
    fn switching_the_thread_on_twice_keeps_one_and_off_ends_it() {
        set_watching(false);
        assert!(!watching());
        set_watching(true);
        let first = LOOKER.lock().unwrap().as_ref().map(Arc::as_ptr);
        set_watching(true);
        let second = LOOKER.lock().unwrap().as_ref().map(Arc::as_ptr);
        assert!(watching());
        assert_eq!(first, second, "no second thread");
        set_watching(false);
        assert!(!watching());
        set_watching(false); // twice is fine
    }

    #[test]
    fn standing_still_is_not_a_move() {
        let mut w = Watch::default();
        w.seen((3, 3), 0);
        w.seen((3, 3), 500);
        assert_eq!(w.idle(500), u64::MAX);
    }
}
