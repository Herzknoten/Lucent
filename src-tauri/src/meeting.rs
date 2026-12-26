//! Meeting mode (Richard, 2026-12-13: "there should be meeting mode turned on automatically"). On while a call app
//! holds the microphone, or Granola records (an in-person meeting); off 30 s after both let go, so a device switch
//! or a reconnect mid-call does not flicker it. A manual override from the Now capsule wins: « on » until he turns it
//! off, « off » until this meeting ends.
//!
//! While on, Herzbar is quiet: no toasts, no island popups, no automation alerts (`quiet()`). Privacy during calls
//! (`private_in_calls`) rides the same grace period.

use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::win32::calls::CallState;

pub const GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingState {
    pub on: bool,
    /// What detection says (after the grace period), whatever the override.
    pub detected: bool,
    /// `Some(true)` / `Some(false)`: forced on / off from the capsule.
    pub manual: Option<bool>,
    /// "Zoom", "Teams", "Browser", "Granola", …
    pub app: Option<String>,
    /// Unix ms the meeting started (detection), for the capsule's minutes.
    pub since_ms: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Tracker {
    raw_call: bool,
    raw_meet: bool,
    /// After the grace period.
    call: bool,
    meet: bool,
    call_fell: Option<Instant>,
    meet_fell: Option<Instant>,
    manual: Option<bool>,
    app: Option<String>,
    since_ms: Option<i64>,
}

/// What one step changed.
#[derive(Debug, Default, PartialEq)]
pub struct Flips {
    pub call: Option<bool>,
    pub state: Option<MeetingState>,
}

impl Tracker {
    pub fn state(&self) -> MeetingState {
        MeetingState {
            on: self.manual.unwrap_or(self.meet),
            detected: self.meet,
            manual: self.manual,
            app: self.app.clone(),
            since_ms: self.since_ms,
        }
    }

    /// New detection input at `now`.
    pub fn observe(&mut self, call: &CallState, now: Instant, now_ms: i64) -> Flips {
        let before = self.state();
        let meet = call.active || call.recording;
        self.raw_call = call.active;
        self.raw_meet = meet;
        if meet {
            if call.active {
                self.app = call.app.clone();
            } else {
                self.app = Some("Granola".into());
            }
            if self.since_ms.is_none() {
                self.since_ms = Some(call.since_ms.filter(|s| *s > 0).unwrap_or(now_ms));
            }
        }
        if !call.active && self.call && self.call_fell.is_none() {
            self.call_fell = Some(now);
        }
        if !meet && self.meet && self.meet_fell.is_none() {
            self.meet_fell = Some(now);
        }
        self.settle(now, before)
    }

    /// Lands falls whose grace period ran out (called again by a timer after `GRACE`).
    pub fn tick(&mut self, now: Instant) -> Flips {
        let before = self.state();
        self.settle(now, before)
    }

    pub fn set_manual(&mut self, manual: Option<bool>) -> Option<MeetingState> {
        let before = self.state();
        self.manual = manual;
        let after = self.state();
        (after != before).then_some(after)
    }

    fn settle(&mut self, now: Instant, before: MeetingState) -> Flips {
        let mut flips = Flips::default();
        let expired = |fell: Option<Instant>| fell.is_some_and(|t| now.duration_since(t) >= GRACE);
        if self.raw_call {
            self.call_fell = None;
            if !self.call {
                self.call = true;
                flips.call = Some(true);
            }
        } else if self.call && expired(self.call_fell) {
            self.call = false;
            self.call_fell = None;
            flips.call = Some(false);
        }
        if self.raw_meet {
            self.meet_fell = None;
            self.meet = true;
        } else if self.meet && expired(self.meet_fell) {
            self.meet = false;
            self.meet_fell = None;
            self.app = None;
            self.since_ms = None;
            // « Off for this meeting » ends with the meeting.
            if self.manual == Some(false) {
                self.manual = None;
            }
        }
        let after = self.state();
        if after != before {
            flips.state = Some(after);
        }
        flips
    }

    fn pending(&self) -> bool {
        self.call_fell.is_some() || self.meet_fell.is_some()
    }
}

static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Tracker) -> T) -> T {
    let mut g = TRACKER.lock();
    f(g.get_or_insert_with(Tracker::default))
}

fn apply(app: &AppHandle, flips: Flips) {
    if let Some(active) = flips.call {
        crate::commands::on_call_changed(app, active);
    }
    if let Some(state) = flips.state {
        crate::win32::exit_log(&format!("meeting mode: {}", serde_json::to_string(&state).unwrap_or_default()));
        let _ = app.emit("meeting:changed", &state);
    }
}

/// Fed by the calls watcher on every read.
pub fn observe(app: &AppHandle, call: &CallState) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (flips, pending) = with(|t| {
        let was = t.pending();
        let flips = t.observe(call, Instant::now(), now_ms);
        (flips, !was && t.pending())
    });
    apply(app, flips);
    if pending {
        let app = app.clone();
        let _ = std::thread::Builder::new().name("lucent-meeting".into()).spawn(move || {
            std::thread::sleep(GRACE + Duration::from_millis(200));
            let flips = with(|t| t.tick(Instant::now()));
            apply(&app, flips);
        });
    }
}

pub fn state() -> MeetingState {
    with(|t| t.state())
}

/// Herzbar stays quiet: no toasts or popups.
pub fn quiet() -> bool {
    state().on
}

pub fn set_manual(app: &AppHandle, manual: Option<bool>) -> MeetingState {
    if let Some(state) = with(|t| t.set_manual(manual)) {
        apply(app, Flips { call: None, state: Some(state) });
    }
    state()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(active: bool, recording: bool) -> CallState {
        CallState { active, app: active.then(|| "Zoom".to_string()), since_ms: active.then_some(1_000), recording, ..Default::default() }
    }

    #[test]
    fn a_call_turns_it_on_at_once_and_off_after_the_grace() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        let f = t.observe(&call(true, false), t0, 5_000);
        assert_eq!(f.call, Some(true));
        let s = f.state.unwrap();
        assert!(s.on && s.detected);
        assert_eq!((s.app.as_deref(), s.since_ms), (Some("Zoom"), Some(1_000)));

        // The mic drops for 10 s (device switch): nothing changes.
        assert_eq!(t.observe(&call(false, false), t0 + Duration::from_secs(1), 6_000), Flips::default());
        assert_eq!(t.observe(&call(true, false), t0 + Duration::from_secs(11), 7_000), Flips::default());

        // Hung up: still on until 30 s later.
        assert_eq!(t.observe(&call(false, false), t0 + Duration::from_secs(60), 8_000), Flips::default());
        assert_eq!(t.tick(t0 + Duration::from_secs(80)), Flips::default());
        let f = t.tick(t0 + Duration::from_secs(91));
        assert_eq!(f.call, Some(false));
        assert!(!f.state.unwrap().on);
    }

    #[test]
    fn granola_alone_is_a_meeting_but_not_a_call() {
        let mut t = Tracker::default();
        let f = t.observe(&call(false, true), Instant::now(), 5_000);
        assert_eq!(f.call, None);
        let s = f.state.unwrap();
        assert!(s.on);
        assert_eq!((s.app.as_deref(), s.since_ms), (Some("Granola"), Some(5_000)));
    }

    #[test]
    fn off_for_this_meeting_ends_with_it_and_on_stays() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.observe(&call(true, false), t0, 0);
        assert!(!t.set_manual(Some(false)).unwrap().on);
        t.observe(&call(false, false), t0, 0);
        let s = t.tick(t0 + GRACE).state.unwrap();
        assert_eq!((s.on, s.manual), (false, None));
        // Back in a call later: automatic again.
        assert!(t.observe(&call(true, false), t0 + GRACE * 2, 0).state.unwrap().on);

        let mut t = Tracker::default();
        assert!(t.set_manual(Some(true)).unwrap().on);
        assert_eq!(t.tick(t0 + GRACE * 3), Flips::default());
        assert!(t.state().on);
    }
}
