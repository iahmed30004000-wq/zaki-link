//! «Touch mode» (several viewers on, switched on by the person at this PC; OFF by default): a viewer who does not hold the real mouse
//! acts as one FINGER, so two people can press and drag at the same time. Windows takes several touch contacts in one call
//! (`InjectTouchInput`, Windows 8 and later). One viewer = one slot 0..9 (the id the UI gives it).
//!
//! The table of fingers and what each event means is plain logic (`plan`), tested without Windows; only `win` talks to the system.
//! Never used while the lock screen / UAC is up (the caller drops it there), and everything is lifted by `release_all`.
use crate::capture::Geometry;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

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

static TABLE: Mutex<Table> = Mutex::new([None; MAX_CONTACTS]);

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
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let list = plan(&mut table, id as usize, phase, pt);
    #[cfg(windows)]
    win::inject(&list);
    #[cfg(not(windows))]
    let _ = list;
}

pub fn release_all() {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let list = plan_release(&mut table);
    #[cfg(windows)]
    win::inject(&list);
    #[cfg(not(windows))]
    let _ = list;
}

#[cfg(windows)]
mod win {
    use super::{Kind, MAX_CONTACTS};
    use std::sync::Once;
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::Controls::*;
    use windows::Win32::UI::Input::Pointer::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static INIT: Once = Once::new();

    pub fn inject(list: &[(usize, Kind, (i32, i32))]) {
        if list.is_empty() {
            return;
        }
        INIT.call_once(|| unsafe {
            let _ = InitializeTouchInjection(MAX_CONTACTS as u32, TOUCH_FEEDBACK_NONE);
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
        unsafe {
            let _ = InjectTouchInput(&infos);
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

    #[test]
    fn while_the_switch_is_off_nothing_is_injected_or_remembered() {
        assert!(!ON.load(Ordering::Relaxed), "OFF by default");
        let g = Geometry { x: 0, y: 0, width: 100, height: 100 };
        apply(g, 0, "down", 0.5, 0.5);
        assert!(TABLE.lock().unwrap_or_else(|e| e.into_inner()).iter().all(|c| c.is_none()));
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
