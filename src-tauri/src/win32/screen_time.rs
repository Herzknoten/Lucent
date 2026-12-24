//! 1 s foreground sampler -> hourly aggregates in SQLite.
//!
//! For browsers the active tab's domain is read from the address bar through UI Automation
//! (cached per window+title so the UIA tree walk only happens when the tab changes).

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{Local, Timelike};
use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId,
    UIA_ValueValuePropertyId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::apps_enum::{process_image_path, window_pid, window_title};
use super::presence;
use crate::AppState;

const IDLE_CUTOFF_MS: u32 = 5 * 60 * 1000;
const FLUSH_EVERY: Duration = Duration::from_secs(15);
/// Locked or display off: nothing to count, only the day change and the hourly prune are left.
const AWAY_EVERY: Duration = Duration::from_secs(60);
const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "zen", "librewolf"];

fn idle_ms() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() { GetTickCount().wrapping_sub(info.dwTime) } else { 0 }
    }
}

/// "https://www.github.com/foo" / "github.com/foo" -> "github.com"
pub fn domain_from_url(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() || text.contains(' ') {
        return None;
    }
    let without_scheme = text.split_once("://").map(|(_, rest)| rest).unwrap_or(text);
    let host = without_scheme.split(['/', '?', '#']).next()?.split('@').next_back()?;
    let host = host.split(':').next()?.trim_start_matches("www.").to_ascii_lowercase();
    if host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        Some(host)
    } else {
        None
    }
}

fn browser_url(automation: &IUIAutomation, hwnd: HWND) -> Option<String> {
    unsafe {
        let root = automation.ElementFromHandle(hwnd).ok()?;
        let condition = automation
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0))
            .ok()?;
        let edit = root.FindFirst(TreeScope_Descendants, &condition).ok()?;
        let value = edit.GetCurrentPropertyValue(UIA_ValueValuePropertyId).ok()?;
        let text = windows::core::BSTR::try_from(&value).ok()?.to_string();
        if text.is_empty() { None } else { Some(text) }
    }
}

fn app_label(exe: &str) -> String {
    Path::new(exe)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// Build 150: today's focus numbers, fed by the sampler below (`crate::focus`).
static FOCUS: parking_lot::Mutex<Option<crate::focus::Tracker>> = parking_lot::Mutex::new(None);

fn focus_days(app: &AppHandle) -> std::collections::BTreeMap<String, crate::focus::FocusDay> {
    app.state::<AppState>().db.kv_get(crate::focus::KV_KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

/// The focus numbers of `day` (today: live, up to the second).
pub fn focus_day(app: &AppHandle, day: &str) -> crate::focus::FocusDay {
    if let Some(t) = FOCUS.lock().as_ref().filter(|t| t.day == day) {
        return t.stats.clone();
    }
    focus_days(app).remove(day).unwrap_or_default()
}

fn focus_tick(app: &AppHandle, front: Option<&str>, secs: i64) {
    let day = Local::now().format("%Y-%m-%d").to_string();
    let mut guard = FOCUS.lock();
    let tracker = guard.get_or_insert_with(|| crate::focus::Tracker::resume(&day, focus_days(app).remove(&day).unwrap_or_default()));
    tracker.tick(&day, front, secs);
}

/// `saved`: what the last call wrote or found stored, so an unchanged day does not read the database.
fn focus_save(app: &AppHandle, saved: &mut Option<(String, crate::focus::FocusDay)>) {
    let Some((day, stats)) = FOCUS.lock().as_ref().map(|t| (t.day.clone(), t.stats.clone())) else { return };
    if saved.as_ref().is_some_and(|(d, s)| *d == day && *s == stats) {
        return;
    }
    let days = focus_days(app);
    if days.get(&day) != Some(&stats) {
        let Ok(json) = serde_json::to_string(&crate::focus::with_day(days, &day, &stats)) else { return };
        if app.state::<AppState>().db.kv_set(crate::focus::KV_KEY, &json).is_err() {
            return;
        }
    }
    *saved = Some((day, stats));
}

pub fn start(app: AppHandle) {
    std::thread::Builder::new()
        .name("lucent-screentime".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let automation: Option<IUIAutomation> =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
            let mut pending: HashMap<(String, u32, String, String), i64> = HashMap::new();
            let mut domain_cache: HashMap<(isize, String), Option<String>> = HashMap::new();
            let mut last_flush = Instant::now();
            let mut focus_saved = None;
            let mut last_prune = Instant::now() - Duration::from_secs(3600);

            // Perf (2026-12-09): the foreground window's app is resolved once per window, not every second (an
            // OpenProcess + path query each time), and the loop slows to 5 s while the user is away.
            let mut last_app: Option<(isize, u32, String)> = None;
            let mut away = false;
            loop {
                presence::pause(Duration::from_secs(if away { 5 } else { 1 }), AWAY_EVERY);

                let fg = unsafe { GetForegroundWindow() };
                let gone = presence::away();
                away = gone || idle_ms() >= IDLE_CUTOFF_MS;
                if !fg.is_invalid() && !away {
                    let pid = window_pid(fg);
                    let cached = last_app.as_ref().filter(|(h, p, _)| *h == fg.0 as isize && *p == pid).map(|(_, _, l)| l.clone());
                    let label = cached.or_else(|| {
                        let label = app_label(&process_image_path(pid)?);
                        last_app = Some((fg.0 as isize, pid, label.clone()));
                        Some(label)
                    });
                    if let Some(label) = label {
                        let lower = label.to_ascii_lowercase();
                        // Our own windows never count, whatever the executable is called (lucent.exe / Herzbar.exe).
                        // Herzbar's own windows neither end a stay nor count as a change of app.
                        if lower == "lockapp" {
                            focus_tick(&app, None, 1);
                        } else if pid != std::process::id() {
                            focus_tick(&app, Some(&label), 1);
                        }
                        if lower != "lockapp" && pid != std::process::id() {
                            let mut domain = String::new();
                            if BROWSERS.contains(&lower.as_str()) {
                                if let Some(automation) = &automation {
                                    let title = window_title(fg);
                                    let key = (fg.0 as isize, title);
                                    let cached = domain_cache
                                        .entry(key)
                                        .or_insert_with(|| browser_url(automation, fg).and_then(|u| domain_from_url(&u)));
                                    if let Some(d) = cached {
                                        domain = d.clone();
                                    }
                                    if domain_cache.len() > 512 {
                                        domain_cache.clear();
                                    }
                                }
                            }
                            let now = Local::now();
                            let day = now.format("%Y-%m-%d").to_string();
                            *pending.entry((day, now.hour(), label, domain)).or_insert(0) += 1;
                        }
                    }
                }

                if away {
                    focus_tick(&app, None, 0);
                }
                // At once when the screen is locked or dark: the next pass can be a minute away.
                let flush = gone || last_flush.elapsed() >= FLUSH_EVERY;
                if flush {
                    focus_save(&app, &mut focus_saved);
                    last_flush = Instant::now();
                }
                if flush && !pending.is_empty() {
                    let entries: Vec<(String, u32, String, String, i64)> =
                        pending.drain().map(|((d, h, a, dm), s)| (d, h, a, dm, s)).collect();
                    let db = &app.state::<AppState>().db;
                    if let Err(err) = db.add_screen_time(&entries) {
                        eprintln!("[lucent] screen time flush failed: {err}");
                    }
                }
                if last_prune.elapsed() >= Duration::from_secs(3600) {
                    let _ = app.state::<AppState>().db.prune_screen_time(60);
                    last_prune = Instant::now();
                }
            }
        })
        .expect("spawn screen time sampler");
}
