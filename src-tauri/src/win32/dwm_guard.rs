//! Keeps Herzbar's hands off DWM while it is fragile.
//!
//! Richard's laptop (Intel Arc 140V, 3 monitors): dwm.exe faults in udwm.dll (c0000005), every time 1.5 to 2 min
//! after a resume from Modern Standby and an unlock (12-11 23:44Z, 12-13 04:25Z, 4 of the 7 earlier ones). In that
//! window the monitors come back one by one, and Herzbar was registering live thumbnails, genie thumbnails,
//! acrylic and Desktop Duplication on top. For a while after a resume, an unlock, a display change or a DWM
//! restart, those calls wait: previews show their still image, minimize / restore use Windows' own animation,
//! acrylic and liquid glass come back once it is quiet.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Wall-clock ms until which DWM is left alone.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Wall-clock ms until which every DWM-touching call is written to `dwm-trace.log` (the quiet period + 2 min).
static TRACE_UNTIL: AtomicU64 = AtomicU64::new(0);
const TRACE_AFTER_MS: u64 = 120_000;
/// Lines written in the current trace window (capped, so a call in a hot loop cannot fill the disk).
static TRACE_LINES: AtomicU64 = AtomicU64::new(0);
const TRACE_CAP: u64 = 5000;
/// The open log and its size.
static TRACE_FILE: parking_lot::Mutex<Option<(std::fs::File, u64)>> = parking_lot::Mutex::new(None);
const TRACE_MAX: u64 = 4 << 20;

/// Diagnostic (build 107; dwm.exe crashed in udwm.dll 78 s after a resume, inside a quiet period, 2026-12-13):
/// while tracing, each call Herzbar makes that touches DWM or a window's shape, position, style or z-order is logged
/// with a ms timestamp and its thread, so the crash time in the Event Log can be lined up with what Herzbar did.
pub fn trace(site: &str, hwnd: isize) {
    // Always kept in memory (build 171): dwm.exe crashed on 2026-12-16 with no quiet period running, so the file had
    // nothing for the minutes before it. The last calls are written out when the restart is seen.
    {
        let thread = std::thread::current();
        let mut ring = RECENT.lock();
        if ring.len() == RECENT_CAP {
            ring.pop_front();
        }
        ring.push_back(format!("{} {site}  hwnd {hwnd:#x}  [{}]", chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ"), thread.name().unwrap_or("?")));
    }
    if now_ms() >= TRACE_UNTIL.load(Ordering::Relaxed) {
        return;
    }
    let n = TRACE_LINES.fetch_add(1, Ordering::Relaxed);
    if n == TRACE_CAP {
        trace_line("trace cap reached: further calls in this window are not logged");
    }
    if n >= TRACE_CAP {
        return;
    }
    let thread = std::thread::current();
    trace_line(&format!("{site}  hwnd {hwnd:#x}  [{}]", thread.name().unwrap_or("?")));
}

/// The last DWM-touching calls, whether or not a trace window is open.
static RECENT: parking_lot::Mutex<std::collections::VecDeque<String>> = parking_lot::Mutex::new(std::collections::VecDeque::new());
const RECENT_CAP: usize = 400;

/// Writes the remembered calls to `dwm-trace.log` (their own timestamps kept), oldest first. Called when dwm.exe is
/// seen to have restarted: what Herzbar did before the crash.
pub fn dump_recent(why: &str) {
    let lines: Vec<String> = RECENT.lock().iter().cloned().collect();
    trace_line(&format!("=== {why}: the {} calls before it", lines.len()));
    for line in lines {
        trace_line(&format!("  before | {line}"));
    }
    trace_line("=== end of the calls before");
}

fn trace_line(text: &str) {
    use std::io::Write;
    let mut f = TRACE_FILE.lock();
    if f.is_none() {
        let Some(dir) = std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join(crate::storage::db::APP_DIR)) else { return };
        let path = dir.join("dwm-trace.log");
        // Kept small: a fresh file once it passes 4 MB. The full one stays beside it, it may hold the calls before a
        // crash.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > TRACE_MAX) {
            let _ = std::fs::rename(&path, dir.join("dwm-trace.1.log"));
        }
        *f = std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(|file| {
            let len = file.metadata().map_or(0, |m| m.len());
            // Could not be renamed (someone has it open): tried again after as much more, not on every line.
            (file, if len > TRACE_MAX { 0 } else { len })
        });
    }
    if let Some((file, len)) = f.as_mut() {
        let line = format!("{} {text}\n", chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ"));
        let _ = file.write_all(line.as_bytes());
        *len += line.len() as u64;
        if *len > TRACE_MAX {
            // Closed here, so the next line can rename it.
            *f = None;
        }
    }
}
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

/// True while Herzbar should not register thumbnails, set acrylic or start Desktop Duplication.
pub fn quiet() -> bool {
    now_ms() < QUIET_UNTIL.load(Ordering::SeqCst)
}

static LAST_WHY: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());

/// Starts (or extends) a quiet period.
pub fn hush(why: &str, secs: u64) {
    let now = now_ms();
    let prev = QUIET_UNTIL.fetch_max(now + secs * 1000, Ordering::SeqCst);
    let trace_prev = TRACE_UNTIL.fetch_max(now + secs * 1000 + TRACE_AFTER_MS, Ordering::SeqCst);
    if trace_prev <= now {
        TRACE_LINES.store(0, Ordering::Relaxed);
    }
    if prev <= now {
        super::window_previews::clear_live();
        super::exit_log(&format!("dwm guard: quiet for {secs} s ({why})"));
    }
    // The lock screen hushes every second: written once.
    let mut last = LAST_WHY.lock();
    if prev <= now || *last != why || why != "locked" {
        trace_line(&format!("=== quiet {secs} s ({why}), tracing until +{} s", secs + TRACE_AFTER_MS / 1000));
        *last = why.to_string();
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
        let mut last_displays: Option<[i32; 5]> = None;
        let mut was_locked = false;
        let mut open_for = 0u32;
        loop {
            let d = displays();
            let seen = watch.step(now_ms(), super::win_key::input_desktop_is_default(), d);
            let locked = matches!(seen, Some((Cause::Locked, _)));
            if was_locked && !locked {
                // The crashes came 1.5 to 2 min after this moment.
                trace_line("=== no longer locked");
            }
            was_locked = locked;
            // An unlock Windows never told: input on an open desktop for a while means somebody is here. (Wrong at worst
            // on the lock screen's picture, and then the loops only rest less.)
            open_for = if locked { 0 } else { open_for.saturating_add(1) };
            if open_for >= 5 && super::presence::away() && super::window_manager::idle_for() < Duration::from_secs(2) {
                super::presence::somebody_is_here();
            }
            if let Some((cause, secs)) = seen {
                hush(&format!("{cause:?}").to_lowercase(), secs);
            }
            // Monitors coming back one by one, in the trace.
            if last_displays != Some(d) {
                if last_displays.is_some() {
                    trace("displays now (count, x, y, w, h)", 0);
                    trace(&format!("  {d:?}"), 0);
                }
                last_displays = Some(d);
            }
            if !quiet() {
                let jobs: Vec<_> = DEFERRED.lock().drain(..).collect();
                for (key, job) in jobs {
                    trace(&format!("deferred job runs: {key}"), 0);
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
