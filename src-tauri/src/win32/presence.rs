//! Whether anybody can see the bar at all: the session is locked, or its display is off (build 236).
//!
//! Before this no loop knew: all of them polled through every locked and dark hour. The sentinel's window hears both
//! from Windows and reports them here; loops call `pause` in place of `thread::sleep`, which waits longer while away
//! and returns at once on the way back. Nothing here is a reason to stop for good: `pause` always comes back after
//! its longer time, and a machine that never reports either state simply never counts as away.

use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct State {
    locked: bool,
    dark: bool,
}

impl State {
    fn away(self) -> bool {
        self.locked || self.dark
    }
}

struct Presence {
    state: Mutex<State>,
    back: Condvar,
}

impl Presence {
    const fn new() -> Self {
        Self { state: Mutex::new(State { locked: false, dark: false }), back: Condvar::new() }
    }

    fn set(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock();
        let before = *state;
        change(&mut state);
        if before.away() && !state.away() {
            self.back.notify_all();
        }
    }

    fn pause(&self, present: Duration, away: Duration) {
        let mut state = self.state.lock();
        if !state.away() {
            drop(state);
            std::thread::sleep(present);
            return;
        }
        let end = Instant::now() + away.max(present);
        while state.away() && !self.back.wait_until(&mut state, end).timed_out() {}
    }
}

static PRESENCE: Presence = Presence::new();

/// The session is locked or its display is off: nobody sees the bar. Media, calls and alerts can still matter then.
pub fn away() -> bool {
    PRESENCE.state.lock().away()
}

/// Sleeps `present`; while away up to `away_for` instead, cut short the moment somebody is back.
pub fn pause(present: Duration, away_for: Duration) {
    PRESENCE.pause(present, away_for);
}

/// From the sentinel's window (WM_WTSSESSION_CHANGE).
pub fn session_locked(locked: bool) {
    PRESENCE.set(|s| s.locked = locked);
}

/// From the sentinel's window (GUID_SESSION_DISPLAY_STATUS: 0 off, 1 on, 2 dimmed).
pub fn display_status(status: u32) {
    PRESENCE.set(|s| s.dark = status == 0);
}

/// Neither, whatever was heard last.
pub fn somebody_is_here() {
    PRESENCE.set(|s| *s = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn away_while_locked_or_dark_and_back_only_when_neither() {
        let p = Presence::new();
        p.set(|s| s.locked = true);
        p.set(|s| s.dark = true);
        p.set(|s| s.dark = false);
        assert!(p.state.lock().away(), "a lit lock screen is still away");
        p.set(|s| s.locked = false);
        assert!(!p.state.lock().away());
    }

    #[test]
    fn a_pause_ends_when_somebody_is_back() {
        static P: Presence = Presence::new();
        P.set(|s| s.locked = true);
        let start = Instant::now();
        let waiter = std::thread::spawn(|| P.pause(Duration::from_millis(1), Duration::from_secs(20)));
        std::thread::sleep(Duration::from_millis(50));
        P.set(|s| s.locked = false);
        waiter.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        // Still away: the longer time runs out by itself.
        P.set(|s| s.locked = true);
        P.pause(Duration::from_millis(1), Duration::from_millis(30));
    }
}
