//! « Keep awake »: holds off sleep (and optionally the screen turning off) with
//! `SetThreadExecutionState`, the documented way an app asks Windows to stay up, the same thing
//! PowerToys Awake does. No third-party tray app is needed.
//!
//! The request belongs to the thread that made it, so one dedicated thread owns it: it sets the
//! state, sleeps until the deadline (or a new request) and clears it. Quitting Herzbar ends the
//! thread, and Windows drops the request with it: the machine is never left awake by accident.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::OnceCell;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE, SetThreadExecutionState};

pub const EVENT: &str = "keepawake:update";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepAwake {
    pub active: bool,
    /// Unix milliseconds when it turns itself off; `None` while active means until turned off.
    pub until_ms: Option<u64>,
    /// Also keep the screen on (otherwise only the machine stays up and the screen may turn off).
    pub display: bool,
}

/// The state a request leads to: `minutes` 0 turns it off, `None` keeps awake until turned off.
pub fn requested(now_ms: u64, minutes: Option<u32>, display: bool) -> KeepAwake {
    match minutes {
        Some(0) => KeepAwake::default(),
        Some(m) => KeepAwake { active: true, until_ms: Some(now_ms + u64::from(m.min(24 * 60)) * 60_000), display },
        None => KeepAwake { active: true, until_ms: None, display },
    }
}

/// How long the owner thread may sleep before it has to act (`None`: until the next request).
pub fn remaining(state: &KeepAwake, now_ms: u64) -> Option<Duration> {
    match (state.active, state.until_ms) {
        (true, Some(until)) => Some(Duration::from_millis(until.saturating_sub(now_ms))),
        _ => None,
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn flags(state: &KeepAwake) -> EXECUTION_STATE {
    match (state.active, state.display) {
        (false, _) => ES_CONTINUOUS,
        (true, false) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
        (true, true) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
    }
}

static STATE: Mutex<KeepAwake> = Mutex::new(KeepAwake { active: false, until_ms: None, display: false });
static OWNER: OnceCell<Mutex<Sender<KeepAwake>>> = OnceCell::new();

pub fn current() -> KeepAwake {
    *STATE.lock()
}

pub fn set(app: &AppHandle, minutes: Option<u32>, display: bool) -> Result<KeepAwake, String> {
    let next = requested(now_ms(), minutes, display);
    let sender = OWNER.get_or_try_init(|| spawn_owner(app.clone()).map(Mutex::new))?;
    sender.lock().send(next).map_err(|_| "the keep-awake thread stopped".to_string())?;
    Ok(next)
}

fn publish(app: &AppHandle, state: KeepAwake) {
    *STATE.lock() = state;
    let _ = app.emit(EVENT, state);
}

fn spawn_owner(app: AppHandle) -> Result<Sender<KeepAwake>, String> {
    let (tx, rx) = mpsc::channel::<KeepAwake>();
    std::thread::Builder::new()
        .name("lucent-keep-awake".into())
        .spawn(move || {
            let mut state = KeepAwake::default();
            loop {
                let next = match remaining(&state, now_ms()) {
                    Some(wait) => match rx.recv_timeout(wait) {
                        Ok(next) => next,
                        Err(RecvTimeoutError::Timeout) => KeepAwake::default(),
                        Err(RecvTimeoutError::Disconnected) => break,
                    },
                    None => match rx.recv() {
                        Ok(next) => next,
                        Err(_) => break,
                    },
                };
                state = next;
                unsafe {
                    SetThreadExecutionState(flags(&state));
                }
                publish(&app, state);
            }
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        })
        .map_err(|e| format!("could not start the keep-awake thread: {e}"))?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_map_to_states() {
        assert_eq!(requested(1_000, Some(0), true), KeepAwake::default());
        assert_eq!(requested(1_000, None, false), KeepAwake { active: true, until_ms: None, display: false });
        assert_eq!(requested(1_000, Some(30), true), KeepAwake { active: true, until_ms: Some(1_000 + 1_800_000), display: true });
        // Capped at a day: a typo never keeps the machine up for weeks.
        assert_eq!(requested(0, Some(100_000), false).until_ms, Some(24 * 60 * 60_000));
    }

    #[test]
    fn owner_sleeps_until_the_deadline_only_when_timed() {
        let timed = requested(0, Some(1), false);
        assert_eq!(remaining(&timed, 20_000), Some(Duration::from_millis(40_000)));
        assert_eq!(remaining(&timed, 90_000), Some(Duration::ZERO));
        assert_eq!(remaining(&requested(0, None, false), 5), None);
        assert_eq!(remaining(&KeepAwake::default(), 5), None);
    }

    #[test]
    fn flags_follow_the_display_choice() {
        assert_eq!(flags(&KeepAwake::default()), ES_CONTINUOUS);
        assert_eq!(flags(&requested(0, None, false)), ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        assert_eq!(flags(&requested(0, None, true)), ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
    }
}
