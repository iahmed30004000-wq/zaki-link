//! The ONE authoritative gate for where remote input goes (pure, so it is unit-tested).
//!
//! * normal desktop            -> the app's own SendInput (Local)
//! * secure desktop (lock screen / UAC / Ctrl+Alt+Del screen):
//!       the controlling viewer was granted `secure`  -> the helper (Helper)
//!       it was not                                  -> dropped (Drop): never injected anywhere
//! * every time the injecting side changes, everything the OLD side still holds down is released
//!   first, so a Shift/Ctrl/mouse button pressed on the user desktop is never left stuck when the
//!   lock screen appears (and the other way round).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Local,
    Helper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Local,
    Helper,
    Drop,
}

#[derive(Debug)]
pub struct InputRouter {
    last: Side,
}

impl Default for InputRouter {
    fn default() -> Self {
        InputRouter { last: Side::Local }
    }
}

impl InputRouter {
    /// `secure_desktop`: the helper reported the secure desktop. `secure_ok`: the viewer that is
    /// driving right now holds `perms.secure` (and control). Returns which side to release first
    /// (if the injecting side changed) and where this event goes.
    pub fn step(&mut self, secure_desktop: bool, secure_ok: bool) -> (Option<Side>, Route) {
        let (target, route) = match (secure_desktop, secure_ok) {
            (false, _) => (Side::Local, Route::Local),
            (true, true) => (Side::Helper, Route::Helper),
            (true, false) => return (None, Route::Drop),
        };
        if target != self.last {
            let old = self.last;
            self.last = target;
            return (Some(old), route);
        }
        (None, route)
    }

    /// A desktop switch was reported (no event involved): the side input currently goes to changes
    /// now, so release what the old side holds. Returns the side to release, if any.
    pub fn on_desktop(&mut self, secure_desktop: bool) -> Option<Side> {
        let target = if secure_desktop { Side::Helper } else { Side::Local };
        if target != self.last {
            let old = self.last;
            self.last = target;
            Some(old)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_desktop_goes_local_whatever_the_permission() {
        let mut r = InputRouter::default();
        assert_eq!(r.step(false, false), (None, Route::Local));
        assert_eq!(r.step(false, true), (None, Route::Local));
    }

    #[test]
    fn secure_desktop_needs_the_controllers_secure_permission() {
        let mut r = InputRouter::default();
        assert_eq!(r.step(true, false), (None, Route::Drop), "no permission: dropped, not injected anywhere");
        assert_eq!(r.step(true, false), (None, Route::Drop));
        assert_eq!(r.step(true, true), (Some(Side::Local), Route::Helper));
        assert_eq!(r.step(true, true), (None, Route::Helper));
    }

    #[test]
    fn switching_sides_releases_the_old_side_first_exactly_once() {
        let mut r = InputRouter::default();
        // keys held on the user desktop, then the lock screen comes up and the controller may drive it
        assert_eq!(r.step(true, true), (Some(Side::Local), Route::Helper));
        // and back to the user desktop
        assert_eq!(r.step(false, true), (Some(Side::Helper), Route::Local));
        assert_eq!(r.step(false, true), (None, Route::Local));
    }

    #[test]
    fn a_dropped_event_does_not_flip_the_side() {
        let mut r = InputRouter::default();
        assert_eq!(r.step(true, false).1, Route::Drop);
        // the side is still Local, so going back to the normal desktop releases nothing
        assert_eq!(r.step(false, false), (None, Route::Local));
    }

    #[test]
    fn a_desktop_report_alone_releases_the_old_side() {
        let mut r = InputRouter::default();
        assert_eq!(r.on_desktop(true), Some(Side::Local), "lock screen up: lift what the user desktop holds");
        assert_eq!(r.on_desktop(true), None);
        assert_eq!(r.on_desktop(false), Some(Side::Helper));
        assert_eq!(r.on_desktop(false), None);
    }
}
