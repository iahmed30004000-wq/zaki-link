//! «Touch mode» (several viewers on, switched on by the person at this PC; OFF by default): a viewer who does not hold the real mouse
//! acts as one FINGER, so two people can press and drag at the same time. Windows takes several touch contacts in one call
//! (`InjectTouchInput`, Windows 8 and later). One viewer = one slot 0..9 (the id the UI gives it).
//!
//! The table of fingers and what each event means is plain logic (`plan`), tested without Windows; only `win` talks to the system.
//! Never used while the lock screen / UAC is up (the caller drops it there), and everything is lifted by `release_all`.
use crate::capture::Geometry;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub const MAX_CONTACTS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

impl Phase {
    pub fn parse(s: &str) -> Option<Phase> {
        match s {
            "down" => Some(Phase::Down),
            "move" => Some(Phase::Move),
            "up" => Some(Phase::Up),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Down,
    Update,
    Up,
}

pub type Table = [Option<(i32, i32)>; MAX_CONTACTS];

/// What to hand to the system for one event: the finger that changed first, then every other finger that is down (Windows wants the
/// whole picture in each call, or it thinks the others were lifted). An unknown slot, a move or lift of a finger that is not down: nothing.
pub fn plan(table: &mut Table, id: usize, phase: Phase, pt: (i32, i32)) -> Vec<(usize, Kind, (i32, i32))> {
    if id >= MAX_CONTACTS {
        return Vec::new();
    }
    let first = match (phase, table[id]) {
        (Phase::Down, None) => {
            table[id] = Some(pt);
            Kind::Down
        }
        (Phase::Down, Some(_)) | (Phase::Move, Some(_)) => {
            table[id] = Some(pt);
            Kind::Update
        }
        (Phase::Up, Some(_)) => {
            table[id] = None;
            Kind::Up
        }
        (Phase::Move, None) | (Phase::Up, None) => return Vec::new(),
    };
    let mut out = vec![(id, first, pt)];
    for (i, c) in table.iter().enumerate() {
        if i != id {
            if let Some(p) = c {
                out.push((i, Kind::Update, *p));
            }
        }
    }
    out
}

/// every finger that is down comes up (one call, all of them)
pub fn plan_release(table: &mut Table) -> Vec<(usize, Kind, (i32, i32))> {
    let mut out = Vec::new();
    for (i, c) in table.iter_mut().enumerate() {
        if let Some(p) = c.take() {
            out.push((i, Kind::Up, p));
        }
    }
    out
}

/// the screen pixel of a point 0..1 on the shared monitor (the same rule as the mouse)
pub fn pixel(g: Geometry, nx: f64, ny: f64) -> Option<(i32, i32)> {
    if g.width == 0 || g.height == 0 {
        return None;
    }
    let nx = if nx.is_finite() { nx.clamp(0.0, 1.0) } else { 0.0 };
    let ny = if ny.is_finite() { ny.clamp(0.0, 1.0) } else { 0.0 };
    Some((
        (g.x as f64 + nx * (g.width as f64 - 1.0)).round() as i32,
        (g.y as f64 + ny * (g.height as f64 - 1.0)).round() as i32,
    ))
}

/// The least time between two calls to the system for moves (a viewer sends many moves a second; the newest position is all that matters).
pub const MIN_GAP_MS: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    Later,
}

/// A press and a lift always go at once (and in order); a move goes at once unless one went less than `MIN_GAP_MS` ago, then it waits and
/// the next position replaces it (nothing is lost: the table already holds the newest one).
pub fn when(phase: Phase, last_inject_ms: Option<u64>, now_ms: u64) -> When {
    match (phase, last_inject_ms) {
        (Phase::Move, Some(t)) if now_ms >= t && now_ms - t < MIN_GAP_MS => When::Later,
        _ => When::Now,
    }
}

/// every finger that is down, at its newest place (what a held move sends when it is due)
pub fn plan_held(table: &Table) -> Vec<(usize, Kind, (i32, i32))> {
    table.iter().enumerate().filter_map(|(i, c)| c.map(|p| (i, Kind::Update, p))).collect()
}

/// Says when a failure of the system call is written to the log: the first one at once, then at most one line every `LOG_EVERY_MS`, with
/// how many were left out in between (a finger dragged for a minute must not write a line per move).
#[derive(Default)]
pub struct FailLog {
    last_ms: Option<u64>,
    skipped: u32,
}

pub const LOG_EVERY_MS: u64 = 10_000;

impl FailLog {
    /// `Some(n)`: write a line now (n = failures not written since the last line); `None`: stay quiet
    pub fn note(&mut self, now_ms: u64) -> Option<u32> {
        match self.last_ms {
            Some(t) if now_ms.saturating_sub(t) < LOG_EVERY_MS => {
                self.skipped = self.skipped.saturating_add(1);
                None
            }
            _ => {
                let n = self.skipped;
                self.skipped = 0;
                self.last_ms = Some(now_ms);
                Some(n)
            }
        }
    }
}

/// the fingers, whether a held move waits to be sent, and when the last call went (all under one lock, so events reach Windows in order)
struct Live {
    table: Table,
    pending: bool,
    last_ms: Option<u64>,
}

static LIVE: Mutex<Live> = Mutex::new(Live { table: [None; MAX_CONTACTS], pending: false, last_ms: None });
/// wakes the thread that sends held moves
static WAKE: Condvar = Condvar::new();

fn clock_ms() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// the person's switch (Settings), pushed from the UI: while it is off the command refuses everything, so the gate is not only in the webview
static ON: AtomicBool = AtomicBool::new(false);

pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if !on {
        release_all();
    }
}

pub fn apply(g: Geometry, id: u8, phase: &str, nx: f64, ny: f64) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let (Some(phase), Some(pt)) = (Phase::parse(phase), pixel(g, nx, ny)) else { return };
    // the lock is held across the call so two events cannot reach Windows out of order
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let now = clock_ms();
    let idx = id as usize;
    if when(phase, live.last_ms, now) == When::Later {
        // a move too soon after the last call: only a finger that is down has anything to move; the thread sends the newest place soon
        if idx < MAX_CONTACTS && live.table[idx].is_some() {
            live.table[idx] = Some(pt);
            live.pending = true;
            drop(live);
            start_holder();
            WAKE.notify_one();
        }
        return;
    }
    let list = plan(&mut live.table, idx, phase, pt);
    live.pending = false; // every call carries every finger at its newest place: nothing is left held
    send(&mut live, now, &list);
}

pub fn release_all() {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let list = plan_release(&mut live.table);
    live.pending = false;
    let now = clock_ms();
    send(&mut live, now, &list);
}

/// hands a list to the system and notes when
fn send(live: &mut Live, now: u64, list: &[(usize, Kind, (i32, i32))]) {
    if list.is_empty() {
        return;
    }
    live.last_ms = Some(now);
    #[cfg(windows)]
    win::inject(list);
    #[cfg(not(windows))]
    let _ = list;
}

/// the one thread that sends a held move when it is due (started the first time a move is held)
fn start_holder() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("zl-touch-hold".into()).spawn(|| {
            let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if !g.pending {
                    g = WAKE.wait(g).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let now = clock_ms();
                let due = g.last_ms.map_or(0, |t| t + MIN_GAP_MS);
                if now >= due {
                    g.pending = false;
                    let list = plan_held(&g.table);
                    send(&mut g, now, &list);
                } else {
                    g = WAKE.wait_timeout(g, Duration::from_millis(due - now)).unwrap_or_else(|e| e.into_inner()).0;
                }
            }
        });
    });
}

#[cfg(windows)]
mod win {
    use super::{Kind, MAX_CONTACTS};
    use super::{FailLog, clock_ms};
    use std::sync::{Mutex, Once};
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::Controls::*;
    use windows::Win32::UI::Input::Pointer::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static INIT: Once = Once::new();
    static FAILS: Mutex<FailLog> = Mutex::new(FailLog { last_ms: None, skipped: 0 });

    /// a failure of the system call goes to the audit log (rate limited): before, it was dropped without a trace
    fn failed(what: &str, e: &windows::core::Error) {
        let n = FAILS.lock().unwrap_or_else(|x| x.into_inner()).note(clock_ms());
        if let Some(n) = n {
            crate::audit::log(&format!("touch {what} failed 0x{:08x}{}", e.code().0 as u32, if n > 0 { format!(" (+{n} more)") } else { String::new() }));
        }
    }

    pub fn inject(list: &[(usize, Kind, (i32, i32))]) {
        if list.is_empty() {
            return;
        }
        INIT.call_once(|| unsafe {
            if let Err(e) = InitializeTouchInjection(MAX_CONTACTS as u32, TOUCH_FEEDBACK_NONE) {
                failed("init", &e);
            }
        });
        let mut infos: Vec<POINTER_TOUCH_INFO> = Vec::with_capacity(list.len());
        for &(id, kind, (x, y)) in list {
            if kind != Kind::Up {
                crate::local::note_injected((x, y)); // Windows may move its real cursor with a finger: that is not the person at this PC
            }
            let mut t: POINTER_TOUCH_INFO = unsafe { std::mem::zeroed() };
            t.pointerInfo.pointerType = PT_TOUCH;
            t.pointerInfo.pointerId = id as u32;
            t.pointerInfo.ptPixelLocation = POINT { x, y };
            t.pointerInfo.pointerFlags = match kind {
                Kind::Down => POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                Kind::Update => POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
                Kind::Up => POINTER_FLAG_UP,
            };
            t.touchFlags = TOUCH_FLAG_NONE;
            t.touchMask = TOUCH_MASK_CONTACTAREA | TOUCH_MASK_ORIENTATION | TOUCH_MASK_PRESSURE;
            t.rcContact = RECT { left: x - 2, top: y - 2, right: x + 2, bottom: y + 2 };
            t.orientation = 90;
            t.pressure = 32000;
            infos.push(t);
        }
        if let Err(e) = unsafe { InjectTouchInput(&infos) } {
            failed("inject", &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Table {
        [None; MAX_CONTACTS]
    }

    #[test]
    fn a_finger_goes_down_moves_and_comes_up() {
        let mut tb = t();
        assert_eq!(plan(&mut tb, 0, Phase::Down, (10, 20)), vec![(0, Kind::Down, (10, 20))]);
        assert_eq!(plan(&mut tb, 0, Phase::Move, (11, 22)), vec![(0, Kind::Update, (11, 22))]);
        assert_eq!(plan(&mut tb, 0, Phase::Up, (11, 22)), vec![(0, Kind::Up, (11, 22))]);
        assert!(tb.iter().all(|c| c.is_none()));
    }

    #[test]
    fn two_fingers_are_both_sent_each_time_the_changed_one_first() {
        let mut tb = t();
        plan(&mut tb, 0, Phase::Down, (1, 1));
        let p = plan(&mut tb, 3, Phase::Down, (50, 60));
        assert_eq!(p, vec![(3, Kind::Down, (50, 60)), (0, Kind::Update, (1, 1))]);
        let p = plan(&mut tb, 0, Phase::Move, (2, 2));
        assert_eq!(p, vec![(0, Kind::Update, (2, 2)), (3, Kind::Update, (50, 60))]);
        let p = plan(&mut tb, 3, Phase::Up, (50, 60));
        assert_eq!(p, vec![(3, Kind::Up, (50, 60)), (0, Kind::Update, (2, 2))]);
    }

    #[test]
    fn moving_or_lifting_a_finger_that_is_not_down_does_nothing() {
        let mut tb = t();
        assert!(plan(&mut tb, 2, Phase::Move, (5, 5)).is_empty());
        assert!(plan(&mut tb, 2, Phase::Up, (5, 5)).is_empty());
        assert!(tb.iter().all(|c| c.is_none()));
    }

    #[test]
    fn a_second_down_for_the_same_finger_is_an_update_and_a_slot_out_of_range_is_ignored() {
        let mut tb = t();
        plan(&mut tb, 1, Phase::Down, (1, 1));
        assert_eq!(plan(&mut tb, 1, Phase::Down, (4, 4)), vec![(1, Kind::Update, (4, 4))]);
        assert!(plan(&mut tb, MAX_CONTACTS, Phase::Down, (1, 1)).is_empty());
        assert!(plan(&mut tb, 200, Phase::Down, (1, 1)).is_empty());
    }

    #[test]
    fn release_lifts_every_finger_once() {
        let mut tb = t();
        plan(&mut tb, 0, Phase::Down, (1, 1));
        plan(&mut tb, 4, Phase::Down, (9, 9));
        let p = plan_release(&mut tb);
        assert_eq!(p, vec![(0, Kind::Up, (1, 1)), (4, Kind::Up, (9, 9))]);
        assert!(plan_release(&mut tb).is_empty());
    }

    /// the tests that switch the global state on take this, so they never run at the same time as the one that needs it off
    static GLOBAL: Mutex<()> = Mutex::new(());

    #[test]
    fn fast_moves_are_held_and_the_newest_place_is_what_the_table_ends_with_then_the_thread_clears_the_hold() {
        let _one = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let g = Geometry { x: 0, y: 0, width: 101, height: 101 };
        set_on(true);
        apply(g, 2, "down", 0.1, 0.1);
        for i in 0..20 {
            apply(g, 2, "move", 0.1 + i as f64 * 0.02, 0.5); // far faster than MIN_GAP_MS apart
        }
        // the table has the newest place at once (the last move was x = 0.1 + 19 * 0.02 = 0.48)
        assert_eq!(LIVE.lock().unwrap_or_else(|e| e.into_inner()).table[2], Some((48, 50)));
        // the thread sends the held move once it is due: nothing stays pending
        let mut cleared = false;
        for _ in 0..200 {
            if !LIVE.lock().unwrap_or_else(|e| e.into_inner()).pending {
                cleared = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(cleared, "the held move was sent");
        // a lift is never held, and leaves nothing behind
        apply(g, 2, "up", 0.5, 0.5);
        assert!(LIVE.lock().unwrap_or_else(|e| e.into_inner()).table.iter().all(|c| c.is_none()));
        set_on(false);
    }

    #[test]
    fn while_the_switch_is_off_nothing_is_injected_or_remembered() {
        let _one = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!ON.load(Ordering::Relaxed), "OFF by default");
        let g = Geometry { x: 0, y: 0, width: 100, height: 100 };
        apply(g, 0, "down", 0.5, 0.5);
        assert!(LIVE.lock().unwrap_or_else(|e| e.into_inner()).table.iter().all(|c| c.is_none()));
    }

    #[test]
    fn a_move_right_after_a_call_waits_and_a_press_or_a_lift_never_does() {
        assert_eq!(when(Phase::Move, None, 5), When::Now, "the first call");
        assert_eq!(when(Phase::Move, Some(100), 100 + MIN_GAP_MS - 1), When::Later);
        assert_eq!(when(Phase::Move, Some(100), 100 + MIN_GAP_MS), When::Now);
        assert_eq!(when(Phase::Down, Some(100), 101), When::Now, "a press is never held back");
        assert_eq!(when(Phase::Up, Some(100), 101), When::Now, "a lift is never held back");
        assert_eq!(when(Phase::Move, Some(500), 100), When::Now, "a clock that went back never holds a move for ever");
    }

    #[test]
    fn a_held_move_sends_every_finger_at_its_newest_place_once() {
        let mut tb = t();
        plan(&mut tb, 0, Phase::Down, (1, 1));
        plan(&mut tb, 3, Phase::Down, (50, 60));
        tb[0] = Some((7, 8)); // newer places arrived while the moves were held
        tb[3] = Some((55, 66));
        assert_eq!(plan_held(&tb), vec![(0, Kind::Update, (7, 8)), (3, Kind::Update, (55, 66))]);
        assert!(plan_held(&t()).is_empty(), "no finger down: nothing to send");
    }

    #[test]
    fn a_failure_is_logged_the_first_time_and_then_at_most_once_in_a_while_with_the_count() {
        let mut f = FailLog::default();
        assert_eq!(f.note(1000), Some(0), "the first one is written at once");
        assert_eq!(f.note(1001), None);
        assert_eq!(f.note(5000), None);
        assert_eq!(f.note(1000 + LOG_EVERY_MS - 1), None);
        assert_eq!(f.note(1000 + LOG_EVERY_MS), Some(3), "after the pause: one line, saying how many were left out");
        assert_eq!(f.note(1000 + LOG_EVERY_MS + 1), None);
        assert_eq!(f.note(1000 + 2 * LOG_EVERY_MS), Some(1));
    }

    #[test]
    fn pixels_follow_the_monitor_like_the_mouse() {
        let g = Geometry { x: 100, y: 50, width: 1920, height: 1080 };
        assert_eq!(pixel(g, 0.0, 0.0), Some((100, 50)));
        assert_eq!(pixel(g, 1.0, 1.0), Some((100 + 1919, 50 + 1079)));
        assert_eq!(pixel(g, 9.0, -3.0), Some((100 + 1919, 50)));
        assert_eq!(pixel(g, f64::NAN, 0.5), Some((100, 50 + 540)));
        assert_eq!(pixel(Geometry { x: 0, y: 0, width: 0, height: 10 }, 0.5, 0.5), None);
    }
}
