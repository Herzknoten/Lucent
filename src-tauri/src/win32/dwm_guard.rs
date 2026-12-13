//! Keeps Lucent's hands off DWM while it is fragile.
//!
//! Richard's laptop (Intel Arc 140V, 3 monitors): dwm.exe faults in udwm.dll (c0000005), every time 1.5 to 2 min
//! after a resume from Modern Standby and an unlock (12-11 23:44Z, 12-13 04:25Z, 4 of the 7 earlier ones). In that
//! window the monitors come back one by one, and Lucent was registering live thumbnails, genie thumbnails,
//! acrylic and Desktop Duplication on top. For a while after a resume, an unlock, a display change or a DWM
//! restart, those calls wait: previews show their still image, minimize / restore use Windows' own animation,
//! acrylic and liquid glass come back once it is quiet.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Wall-clock ms until which DWM is left alone.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Work put off while quiet, by key (last one wins), run once it is over.
static DEFERRED: parking_lot::Mutex<Vec<(String, Box<dyn FnOnce() + Send>)>> = parking_lot::Mutex::new(Vec::new());

pub const AFTER_RESUME_S: u64 = 180;
pub const AFTER_UNLOCK_S: u64 = 180;
pub const AFTER_DISPLAYS_S: u64 = 45;
pub const AFTER_DWM_RESTART_S: u64 = 120;
/// A gap this long between two 1 s polls means the machine slept.
const RESUME_GAP_MS: u64 = 10_000;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// True while Lucent should not register thumbnails, set acrylic or start Desktop Duplication.
pub fn quiet() -> bool {
    now_ms() < QUIET_UNTIL.load(Ordering::SeqCst)
}

/// Starts (or extends) a quiet period.
pub fn hush(why: &str, secs: u64) {
    let now = now_ms();
    let prev = QUIET_UNTIL.fetch_max(now + secs * 1000, Ordering::SeqCst);
    if prev <= now {
        super::window_previews::clear_live();
        super::exit_log(&format!("dwm guard: quiet for {secs} s ({why})"));
    }
}

/// Runs `job` now, or once the quiet period is over (only the latest job per `key`).
pub fn when_settled(key: &str, job: impl FnOnce() + Send + 'static) {
    if !quiet() {
        return job();
    }
    let mut d = DEFERRED.lock();
    d.retain(|(k, _)| k != key);
    d.push((key.to_string(), Box::new(job)));
}

/// What one poll saw.
#[derive(Debug, PartialEq)]
pub enum Cause {
    Resume,
    Locked,
    Displays,
}

/// Turns successive polls into quiet periods.
#[derive(Default)]
pub struct Watch {
    last_ms: Option<u64>,
    displays: Option<[i32; 5]>,
}

impl Watch {
    /// `wall_ms`: wall clock; `unlocked`: the input desktop is the normal one; `displays`: monitor count + virtual screen.
    pub fn step(&mut self, wall_ms: u64, unlocked: bool, displays: [i32; 5]) -> Option<(Cause, u64)> {
        let slept = self.last_ms.is_some_and(|last| wall_ms.saturating_sub(last) > RESUME_GAP_MS);
        self.last_ms = Some(wall_ms);
        let moved = self.displays.is_some_and(|d| d != displays);
        self.displays = Some(displays);
        if !unlocked {
            Some((Cause::Locked, AFTER_UNLOCK_S))
        } else if slept {
            Some((Cause::Resume, AFTER_RESUME_S))
        } else if moved {
            Some((Cause::Displays, AFTER_DISPLAYS_S))
        } else {
            None
        }
    }
}

fn displays() -> [i32; 5] {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    unsafe { [SM_CMONITORS, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m)) }
}

/// Polls once a second for the rest of the process.
pub fn start() {
    let _ = std::thread::Builder::new().name("lucent-dwm-guard".into()).spawn(|| {
        let mut watch = Watch::default();
        loop {
            if let Some((cause, secs)) = watch.step(now_ms(), super::win_key::input_desktop_is_default(), displays()) {
                hush(&format!("{cause:?}").to_lowercase(), secs);
            }
            if !quiet() {
                let jobs: Vec<_> = DEFERRED.lock().drain(..).collect();
                for (_, job) in jobs {
                    job();
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Cause, Watch, AFTER_DISPLAYS_S, AFTER_RESUME_S, AFTER_UNLOCK_S};
    const D: [i32; 5] = [3, -1920, 0, 5760, 1440];

    #[test]
    fn steady_polls_stay_loud() {
        let mut w = Watch::default();
        assert_eq!(w.step(1_000, true, D), None);
        assert_eq!(w.step(2_000, true, D), None);
    }

    #[test]
    fn a_sleep_gap_hushes_for_the_resume() {
        let mut w = Watch::default();
        w.step(1_000, true, D);
        assert_eq!(w.step(3_601_000, true, D), Some((Cause::Resume, AFTER_RESUME_S)));
        assert_eq!(w.step(3_602_000, true, D), None);
    }

    #[test]
    fn the_lock_screen_hushes_every_poll() {
        let mut w = Watch::default();
        assert_eq!(w.step(1_000, false, D), Some((Cause::Locked, AFTER_UNLOCK_S)));
        assert_eq!(w.step(2_000, false, D), Some((Cause::Locked, AFTER_UNLOCK_S)));
    }

    #[test]
    fn a_monitor_change_hushes_briefly_but_not_the_first_sample() {
        let mut w = Watch::default();
        assert_eq!(w.step(1_000, true, D), None);
        assert_eq!(w.step(2_000, true, [2, 0, 0, 3840, 1440]), Some((Cause::Displays, AFTER_DISPLAYS_S)));
        assert_eq!(w.step(3_000, true, [2, 0, 0, 3840, 1440]), None);
    }
}
