//! Window layouts that follow the display setup (build 191; Richard, 2026-12-19: he moves between a 4K monitor, an
//! ultrawide and the laptop alone, and the desktop was a mess after every switch).
//!
//! A « setup » is the set of connected displays by name and size (`displays::layout_key`). For each one Herzbar keeps
//! where the open windows sit (`win_layouts::Saved`), captured by itself once an arrangement has stood still, and
//! puts them back when that setup returns. A setup seen for the first time only gets its off-screen windows pulled
//! back; « Tidy now » lays every screen's windows out in a neat grid. Each setup has its own on/off switch.
//! Kept in `kv`, never logged beyond counts.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

use super::win_layouts::{self, Saved};
use super::{apps_enum, displays, tile};

type R = (i32, i32, i32, i32); // x, y, w, h

/// How long the displays must stand still before windows are put back, and before capturing starts again.
const SETTLE: Duration = Duration::from_secs(5);
const CAPTURE_AFTER: Duration = Duration::from_secs(25);
const TICK: Duration = Duration::from_secs(5);
/// More windows than this on one screen are left where they are by « Tidy now »: the frames would be too small.
const MAX_TIDY: usize = 8;

// ---------------------------------------------------------------------------------------------
// Pure
// ---------------------------------------------------------------------------------------------

fn overlap(a: R, b: R) -> i64 {
    let w = (a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0);
    let h = (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1);
    if w > 0 && h > 0 { w as i64 * h as i64 } else { 0 }
}

/// Pure. Where a window goes when it cannot be reached: `None` while at least 80 px of its top 40 px strip (the
/// title bar he grabs) is on a screen. Otherwise it moves onto the screen it overlaps most (the first one when it
/// overlaps none), shrunk to fit and kept as close to where it was as the screen allows.
pub fn rescue(window: R, works: &[R]) -> Option<R> {
    let strip = (window.0, window.1, window.2, 40.min(window.3));
    let reachable = works.iter().any(|w| {
        let width = (strip.0 + strip.2).min(w.0 + w.2) - strip.0.max(w.0);
        width >= 80.min(window.2) && overlap(strip, *w) > 0
    });
    if reachable || works.is_empty() {
        return None;
    }
    let home = works.iter().copied().max_by_key(|w| overlap(window, *w)).filter(|w| overlap(window, *w) > 0).unwrap_or(works[0]);
    let (w, h) = (window.2.min(home.2), window.3.min(home.3));
    let x = window.0.clamp(home.0, home.0 + home.2 - w);
    let y = window.1.clamp(home.1, home.1 + home.3 - h);
    Some((x, y, w, h))
}

/// Pure. The grid (columns, rows) for `n` windows on a screen of this work area: one window fills it; an ultrawide
/// (2:1 or wider) gets columns, then two rows; a portrait screen stacks rows; any other screen gets halves, quadrants,
/// then three columns.
pub fn tidy_grid(work: R, n: usize) -> (i32, i32) {
    let n = n.clamp(1, MAX_TIDY) as i32;
    if n == 1 {
        return (1, 1);
    }
    let (w, h) = (work.2.max(1), work.3.max(1));
    if w >= 2 * h {
        if n <= 4 { (n, 1) } else { ((n + 1) / 2, 2) }
    } else if h > w {
        if n <= 3 { (1, n) } else { (2, (n + 1) / 2) }
    } else if n == 2 {
        (2, 1)
    } else if n <= 4 {
        (2, 2)
    } else {
        ((n + 1) / 2, 2)
    }
}

/// Pure. One frame per window (at most `MAX_TIDY`), filling the work area with shared edges; the last window takes
/// what is left of its row. `small` (a laptop panel: under 1700 logical px wide): every window is maximized instead.
/// Frames are edges (left, top, right, bottom), as `tile::place` takes them; the bool is « the whole work area »
/// (it maximizes there).
pub fn tidy_frames(work: R, n: usize, small: bool) -> Vec<(R, bool)> {
    let n = n.min(MAX_TIDY);
    let edges = (work.0, work.1, work.0 + work.2, work.1 + work.3);
    if small || n <= 1 {
        return vec![(edges, true); n];
    }
    let (cols, rows) = tidy_grid(work, n);
    (0..n as i32)
        .filter_map(|i| {
            let (col, row) = (i % cols, i / cols);
            let span = if i == n as i32 - 1 { cols - col } else { 1 };
            tile::cell(edges, (cols, rows), (col, row), (span, 1)).map(|r| (r, false))
        })
        .collect()
}

/// Pure. What decides whether a capture is worth saving again: places, not titles (a browser tab changes its title
/// every few seconds).
fn places(list: &[Saved]) -> Vec<(String, bool, [i32; 4])> {
    let mut v: Vec<(String, bool, [i32; 4])> = list.iter().map(|s| (s.exe.clone(), s.maximized, s.rect)).collect();
    v.sort();
    v
}

/// Pure. « AW3423DWF + DELL U2720QM », or the one display's name.
pub fn label_of(names: &[String]) -> String {
    let mut names: Vec<&str> = names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).collect();
    names.sort();
    if names.is_empty() { "This display".into() } else { names.join(" + ") }
}

// ---------------------------------------------------------------------------------------------
// Screens and windows
// ---------------------------------------------------------------------------------------------

/// Every monitor: (whole rect, work area, DPI).
fn monitors() -> Vec<(R, R, u32)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<(R, R, u32)>) };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let r = |r: RECT| (r.left, r.top, r.right - r.left, r.bottom - r.top);
            out.push((r(info.rcMonitor), r(info.rcWork), dx.max(48)));
        }
        true.into()
    }
    let mut out: Vec<(R, R, u32)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out.sort_unstable();
    out
}

fn rect_of(hwnd: HWND) -> Option<R> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok().map(|_| (r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// Pulls back every open window that cannot be reached. Returns how many moved.
fn rescue_all() -> usize {
    let works: Vec<R> = monitors().into_iter().map(|m| m.1).collect();
    let mut moved = 0;
    for w in apps_enum::enumerate_windows() {
        unsafe {
            if IsIconic(w.hwnd).as_bool() || IsZoomed(w.hwnd).as_bool() {
                continue;
            }
        }
        let Some(to) = rect_of(w.hwnd).and_then(|r| rescue(r, &works)) else { continue };
        super::dwm_guard::trace("setup layout rescue SetWindowPos", w.hwnd.0 as isize);
        if unsafe { SetWindowPos(w.hwnd, None, to.0, to.1, to.2, to.3, SWP_NOACTIVATE | SWP_NOZORDER) }.is_ok() {
            moved += 1;
        }
    }
    moved
}

/// « Tidy now »: on each screen, its open (not minimized) windows side by side in a grid, left to right as they
/// were. Returns (windows placed, windows open).
pub fn tidy() -> (usize, usize) {
    let screens = monitors();
    let open: Vec<(isize, R)> =
        apps_enum::enumerate_windows().into_iter().filter(|w| unsafe { !IsIconic(w.hwnd).as_bool() }).filter_map(|w| rect_of(w.hwnd).map(|r| (w.hwnd.0 as isize, r))).collect();
    let mut targets: Vec<(isize, R, bool)> = Vec::new();
    for (i, (whole, work, dpi)) in screens.iter().enumerate() {
        // A window belongs to the screen it overlaps most; one that is on no screen goes to the first.
        let home = |r: R| screens.iter().enumerate().max_by_key(|(_, s)| overlap(r, s.0)).filter(|(_, s)| overlap(r, s.0) > 0).map_or(0, |(j, _)| j);
        let mut here: Vec<(isize, R)> = open.iter().copied().filter(|(_, r)| home(*r) == i).collect();
        here.sort_by_key(|(_, r)| (r.0, r.1));
        let _ = whole;
        let small = (work.2 as i64 * 96 / *dpi as i64) < 1700;
        if here.len() > MAX_TIDY {
            continue;
        }
        for ((hwnd, _), (frame, full)) in here.iter().zip(tidy_frames(*work, here.len(), small)) {
            targets.push((*hwnd, frame, full));
        }
    }
    let placed = tile::place(&targets);
    super::exit_log(&format!("setup layout: tidy placed {placed} of {} open windows on {} screen(s)", open.len(), screens.len()));
    (placed, open.len())
}

// ---------------------------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------------------------

type Db = crate::storage::db::Db;

fn layout_key(setup: &str) -> String {
    format!("setup_layout:{setup}")
}

fn saved(db: &Db, setup: &str) -> Vec<Saved> {
    db.kv_get(&layout_key(setup)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn known(db: &Db) -> serde_json::Map<String, serde_json::Value> {
    db.kv_get("setup_layouts_known").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn off(db: &Db) -> Vec<String> {
    db.kv_get("setup_layouts_off").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn enabled(db: &Db, setup: &str) -> bool {
    !off(db).iter().any(|k| k == setup)
}

/// The setup connected now: (key, label).
pub fn current() -> (String, String) {
    let now: Vec<displays::SavedDisplay> = displays::layout_snapshot().into_iter().map(|(_, d)| d).collect();
    (displays::layout_key(&now), label_of(&now.iter().map(|d| d.name.clone()).collect::<Vec<_>>()))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub key: String,
    pub label: String,
    pub enabled: bool,
    /// Windows in its saved layout (0: nothing saved yet).
    pub windows: usize,
    pub current: bool,
}

/// Every setup seen so far, the connected one first.
pub fn list(db: &Db) -> Vec<Setup> {
    let (now, now_label) = current();
    let mut all = known(db);
    all.entry(now.clone()).or_insert(serde_json::Value::String(now_label));
    let mut out: Vec<Setup> = all
        .iter()
        .map(|(key, label)| Setup { key: key.clone(), label: label.as_str().unwrap_or(key).to_string(), enabled: enabled(db, key), windows: saved(db, key).len(), current: *key == now })
        .collect();
    out.sort_by(|a, b| b.current.cmp(&a.current).then_with(|| a.label.cmp(&b.label)));
    out
}

pub fn set_enabled(db: &Db, setup: &str, on: bool) -> Result<(), String> {
    let mut list = off(db);
    list.retain(|k| k != setup);
    if !on {
        list.push(setup.to_string());
    }
    db.kv_set("setup_layouts_off", &serde_json::to_string(&list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    super::exit_log(&format!("setup layout: {} for one setup", if on { "on" } else { "off" }));
    Ok(())
}

fn remember(db: &Db, setup: &str, label: &str) {
    let mut all = known(db);
    if all.get(setup).and_then(|v| v.as_str()) != Some(label) {
        all.insert(setup.to_string(), serde_json::Value::String(label.to_string()));
        let _ = db.kv_set("setup_layouts_known", &serde_json::Value::Object(all).to_string());
    }
}

// ---------------------------------------------------------------------------------------------
// The watcher
// ---------------------------------------------------------------------------------------------

/// Started once. Every few seconds: a display change, once it has stood still (and DWM is no longer fragile), puts
/// the arriving setup's windows back; otherwise an arrangement that has not moved between two looks is saved.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("lucent-setup-layouts".into()).spawn(move || {
        let fingerprint = || monitors();
        let mut print = fingerprint();
        let mut changed_at: Option<Instant> = None;
        let mut setup: Option<String> = None;
        let mut capture_from = Instant::now() + CAPTURE_AFTER;
        let mut last_look: Option<Vec<(String, bool, [i32; 4])>> = None;
        let mut last_saved: Option<Vec<(String, bool, [i32; 4])>> = None;
        loop {
            std::thread::sleep(TICK);
            let Some(state) = app.try_state::<crate::AppState>() else { continue };
            let db = &state.db;
            let now_print = fingerprint();
            if now_print != print {
                print = now_print;
                changed_at = Some(Instant::now());
                last_look = None;
                continue;
            }
            if setup.is_none() {
                // First look after start: nothing is moved, the setup is only noted.
                let (key, label) = current();
                remember(db, &key, &label);
                last_saved = Some(places(&saved(db, &key)));
                setup = Some(key);
                continue;
            }
            if let Some(at) = changed_at {
                if at.elapsed() < SETTLE || super::dwm_guard::quiet() {
                    continue;
                }
                changed_at = None;
                capture_from = Instant::now() + CAPTURE_AFTER;
                last_look = None;
                let (key, label) = current();
                remember(db, &key, &label);
                let arrived = setup.as_deref() != Some(key.as_str());
                if enabled(db, &key) {
                    let layout = saved(db, &key);
                    let put_back = if arrived && !layout.is_empty() { win_layouts::apply(&layout).0 } else { 0 };
                    let rescued = rescue_all();
                    super::exit_log(&format!(
                        "setup layout: {} ({} display(s)), {put_back} window(s) put back of {} saved, {rescued} pulled back on screen",
                        if arrived { "setup changed" } else { "displays moved" },
                        print.len(),
                        layout.len()
                    ));
                }
                last_saved = Some(places(&saved(db, &key)));
                setup = Some(key);
                continue;
            }
            let Some(key) = setup.as_deref() else { continue };
            if Instant::now() < capture_from || !enabled(db, key) {
                continue;
            }
            let look = win_layouts::capture();
            if look.is_empty() {
                continue;
            }
            let now_places = places(&look);
            // Saved only when it stood still between two looks and differs from what is stored.
            if last_look.as_ref() == Some(&now_places) && last_saved.as_ref() != Some(&now_places) {
                if let Ok(text) = serde_json::to_string(&look) {
                    if db.kv_set(&layout_key(key), &text).is_ok() {
                        last_saved = Some(now_places.clone());
                    }
                }
            }
            last_look = Some(now_places);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: R = (0, 0, 3440, 1392);
    const TALL: R = (3440, -884, 1440, 2512);

    #[test]
    fn a_window_he_can_still_grab_is_left_alone_and_a_lost_one_comes_back_shrunk_to_fit() {
        // Half off the right edge, title bar still on the ultrawide: left alone.
        assert_eq!(rescue((3000, 200, 900, 600), &[WIDE]), None);
        // On a monitor that is gone: onto the remaining screen, same size, as near as the screen allows.
        assert_eq!(rescue((4000, 100, 1200, 800), &[WIDE]), Some((2240, 100, 1200, 800)));
        // Above the top of the screen (title bar out of reach) though most of it shows: pulled down.
        assert_eq!(rescue((500, -300, 800, 900), &[WIDE]), Some((500, 0, 800, 900)));
        // Bigger than the screen it lands on: shrunk to the work area.
        assert_eq!(rescue((9000, 9000, 5000, 3000), &[WIDE]), Some((0, 0, 3440, 1392)));
        // Straddling two screens with the title bar on the second: fine.
        assert_eq!(rescue((3300, 0, 900, 600), &[WIDE, TALL]), None);
        assert_eq!(rescue((0, 0, 100, 100), &[]), None);
    }

    #[test]
    fn each_kind_of_screen_gets_its_grid() {
        assert_eq!(tidy_grid(WIDE, 1), (1, 1));
        assert_eq!((tidy_grid(WIDE, 3), tidy_grid(WIDE, 4), tidy_grid(WIDE, 5), tidy_grid(WIDE, 8)), ((3, 1), (4, 1), (3, 2), (4, 2)));
        let uhd: R = (0, 0, 3840, 2112);
        assert_eq!((tidy_grid(uhd, 2), tidy_grid(uhd, 3), tidy_grid(uhd, 4), tidy_grid(uhd, 6)), ((2, 1), (2, 2), (2, 2), (3, 2)));
        assert_eq!((tidy_grid(TALL, 2), tidy_grid(TALL, 3), tidy_grid(TALL, 4)), ((1, 2), (1, 3), (2, 2)));
    }

    #[test]
    fn frames_fill_the_screen_and_the_last_one_takes_the_rest_of_its_row() {
        let uhd: R = (0, 0, 3840, 2112);
        let three = tidy_frames(uhd, 3, false);
        assert_eq!(three, vec![((0, 0, 1920, 1056), false), ((1920, 0, 3840, 1056), false), ((0, 1056, 3840, 2112), false)]);
        // Together they cover the work area exactly once.
        assert_eq!(three.iter().map(|(r, _)| (r.2 - r.0) as i64 * (r.3 - r.1) as i64).sum::<i64>(), 3840 * 2112);
        // One window, or a laptop panel: maximized.
        assert_eq!(tidy_frames(uhd, 1, false), vec![(uhd, true)]);
        // A screen that does not start at the origin: edges, not sizes.
        assert_eq!(tidy_frames(TALL, 2, false), vec![((3440, -884, 4880, 372), false), ((3440, 372, 4880, 1628), false)]);
        assert_eq!(tidy_frames((0, 0, 2880, 1704), 3, true), vec![((0, 0, 2880, 1704), true); 3]);
        assert_eq!(tidy_frames(WIDE, 12, false).len(), MAX_TIDY);
    }

    #[test]
    fn a_changed_title_is_not_a_changed_layout_and_setups_are_named_by_their_displays() {
        let s = |title: &str, x: i32| Saved { exe: "chrome.exe".into(), title: title.into(), maximized: false, rect: [x, 0, x + 800, 600] };
        assert_eq!(places(&[s("Mail", 0), s("Docs", 900)]), places(&[s("Docs - edited", 900), s("News", 0)]));
        assert_ne!(places(&[s("Mail", 0)]), places(&[s("Mail", 10)]));
        assert_eq!(label_of(&["DELL U2720QM".into(), " AW3423DWF ".into()]), "AW3423DWF + DELL U2720QM");
        assert_eq!(label_of(&[]), "This display");
    }
}
