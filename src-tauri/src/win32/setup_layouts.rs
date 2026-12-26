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
use windows::Win32::UI::Shell::{QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetClassNameW, GetWindowRect, IsIconic, IsZoomed, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WS_CAPTION};

use super::win_layouts::{self, Saved};
use super::{apps_enum, displays, tile};

type R = (i32, i32, i32, i32); // x, y, w, h

/// How long the displays must stand still before windows are put back, and before capturing starts again.
const SETTLE: Duration = Duration::from_secs(5);
/// The same, while DWM is in a quiet period (after a resume, an unlock, a display change).
const WHEN_QUIET: Duration = Duration::from_secs(20);
const CAPTURE_AFTER: Duration = Duration::from_secs(25);
const TICK: Duration = Duration::from_secs(5);
/// The tick while the PC is locked or its display off. Well under what `slept` takes for a sleep, and short enough that
/// a wake is still noticed soon when the lock screen stays up.
const TICK_AWAY: Duration = Duration::from_secs(10);
/// The displays are asked by name at least this often, and at once when a rect or a scale changed.
const NAMES_EVERY: Duration = Duration::from_secs(60);
/// No input for this long: nobody moved a window or an icon since the last look (icons: every sixth tick).
const UNTOUCHED: Duration = Duration::from_secs(90);
/// How long after a fullscreen app has left the front before anything is looked at again.
const AFTER_GAME: Duration = Duration::from_secs(20);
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

/// Pure. Where a window goes when it cannot be reached: `None` while a grabbable piece of its top 40 px strip (the
/// title bar) is on a screen. Otherwise it moves onto the screen it overlaps most (the first one when it
/// overlaps none), shrunk to fit and kept as close to where it was as the screen allows.
pub fn rescue(window: R, works: &[R]) -> Option<R> {
    let strip = (window.0, window.1, window.2, 40.min(window.3));
    // At least 80 px of it across and 20 px down: one row of pixels at a screen's edge is not a title bar.
    let reachable = works.iter().any(|w| {
        let width = (strip.0 + strip.2).min(w.0 + w.2) - strip.0.max(w.0);
        let height = (strip.1 + strip.3).min(w.1 + w.3) - strip.1.max(w.1);
        width >= 80.min(window.2) && height >= 20.min(strip.3)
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

/// Pure. A window that covers a whole monitor edge to edge (not just its work area): a fullscreen game, video or
/// presentation, when it also has no title bar (`captioned` false). A maximized app keeps its caption style.
pub fn is_fullscreen(window: R, captioned: bool, monitors: &[R]) -> bool {
    !captioned && monitors.iter().any(|m| window.0 <= m.0 && window.1 <= m.1 && window.0 + window.2 >= m.0 + m.2 && window.1 + window.3 >= m.1 + m.3)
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
/// every few seconds). An app with several windows keeps its titles in the comparison: two of its windows trading
/// places is a change, and titles are what tells them apart when they are put back.
fn places(list: &[Saved]) -> Vec<(String, String, bool, [i32; 4])> {
    let mut v: Vec<(String, String, bool, [i32; 4])> = list
        .iter()
        .map(|s| {
            let several = list.iter().filter(|o| o.exe == s.exe).count() > 1;
            (s.exe.clone(), if several { s.title.clone() } else { String::new() }, s.maximized, s.rect)
        })
        .collect();
    v.sort();
    v
}

/// Pure. Two setup keys (`name@WxH|name@WxH`) name the same displays, whatever their resolutions: what a game that
/// switched the resolution leaves behind is the same setup, not a new one.
pub fn same_outputs(a: &str, b: &str) -> bool {
    let names = |k: &str| -> Vec<String> {
        let mut v: Vec<String> = k.split('|').map(|d| d.rsplit_once('@').map_or(d, |(n, _)| n).to_string()).collect();
        v.sort();
        v
    };
    names(a) == names(b)
}

/// Pure. The time between two looks says the machine slept: the watcher looks every `TICK`, and a look itself (a
/// restore, a slow Explorer) can take a while, so only a gap of a minute or more counts.
pub fn slept(gap: Duration) -> bool {
    gap >= Duration::from_secs(60)
}

/// Pure. The one small display Windows makes up when no real one is on (undocked with the lid closed: 1024x768,
/// seen on the XPS 2026-12-20). Nothing is saved or put back for it.
pub fn stand_in(screens: &[(R, u32)]) -> bool {
    matches!(screens, [((_, _, w, h), _)] if *w <= 1024 && *h <= 768)
}

/// Pure. The screens' scales, left to right then top to bottom: « 96,144 ». Positions saved at one scale are not
/// put back at another (px mean something else, and Explorer lays the icons out anew).
pub fn scale_tag(screens: &[(R, u32)]) -> String {
    let mut all: Vec<&(R, u32)> = screens.iter().collect();
    all.sort_by_key(|(r, _)| (r.0, r.1));
    all.iter().map(|(_, dpi)| dpi.to_string()).collect::<Vec<_>>().join(",")
}

/// Pure. What is different between two looks at the screens, for the log: « 2 -> 1 display(s) », « scale 96 ->
/// 144 », « size or place ».
pub fn difference(before: &[(R, u32)], now: &[(R, u32)]) -> String {
    if before.len() != now.len() {
        return format!("{} -> {} display(s)", before.len(), now.len());
    }
    let rects = |v: &[(R, u32)]| { let mut r: Vec<R> = v.iter().map(|m| m.0).collect(); r.sort(); r };
    if rects(before) != rects(now) {
        return "size or place".into();
    }
    if scale_tag(before) != scale_tag(now) {
        return format!("scale {} -> {}", scale_tag(before), scale_tag(now));
    }
    "other displays of the same size".into()
}

/// Saved at this scale (or before scales were noted)?
fn scale_fits(db: &Db, record: &str, scale: &str) -> bool {
    db.kv_get(&format!("{record}~scale")).is_none_or(|was| was == scale)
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

fn fullscreen_window(hwnd: HWND, screens: &[(R, R, u32)]) -> bool {
    let captioned = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CAPTION.0 == WS_CAPTION.0;
    let whole: Vec<R> = screens.iter().map(|s| s.0).collect();
    rect_of(hwnd).is_some_and(|r| is_fullscreen(r, captioned, &whole))
}

/// A game, a fullscreen video or a presentation is in front: Windows reports exclusive fullscreen or presentation
/// mode, or the foreground window is another app's borderless, not maximized window covering a whole monitor. The
/// desktop itself and Herzbar's own windows never count, nor does the bar being hidden (« only on the desktop »
/// hides it for every app). Nothing is saved, moved or re-read meanwhile (Richard, 2026-12-20: a game switching
/// resolution must not count as a new setup, nor be saved as a layout).
fn game_in_front() -> bool {
    if unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE) {
        return true;
    }
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || unsafe { IsZoomed(fg).as_bool() } {
        return false;
    }
    let mut pid = 0u32;
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut pid)) };
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(fg, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..n]);
    pid != std::process::id() && !super::window_manager::SHELL_CLASSES.contains(&class.as_str()) && fullscreen_window(fg, &monitors())
}

fn rect_of(hwnd: HWND) -> Option<R> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok().map(|_| (r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// Pulls back every open window that cannot be reached. Returns how many moved.
fn rescue_all() -> usize {
    let screens = monitors();
    let works: Vec<R> = screens.iter().map(|m| m.1).collect();
    let mut moved = 0;
    for w in apps_enum::enumerate_windows() {
        unsafe {
            if IsIconic(w.hwnd).as_bool() || IsZoomed(w.hwnd).as_bool() {
                continue;
            }
        }
        if fullscreen_window(w.hwnd, &screens) {
            continue;
        }
        let Some(to) = rect_of(w.hwnd).and_then(|r| rescue(r, &works)) else { continue };
        super::dwm_guard::trace("setup layout rescue SetWindowPos", w.hwnd.0 as isize);
        if unsafe { SetWindowPos(w.hwnd, None, to.0, to.1, to.2, to.3, SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS) }.is_ok() {
            moved += 1;
        }
    }
    moved
}

/// « Tidy now »: on each screen, its open (not minimized) windows side by side in a grid, left to right as they
/// were. Returns (windows placed, windows open).
pub fn tidy() -> (usize, usize) {
    let screens = monitors();
    if game_in_front() {
        super::exit_log("setup layout: tidy skipped, a fullscreen app is in front");
        return (0, 0);
    }
    // A fullscreen window on another screen (a game, a video) is not a window to tile.
    let open: Vec<(isize, R)> =
        apps_enum::enumerate_windows().into_iter().filter(|w| unsafe { !IsIconic(w.hwnd).as_bool() } && !fullscreen_window(w.hwnd, &screens)).filter_map(|w| rect_of(w.hwnd).map(|r| (w.hwnd.0 as isize, r))).collect();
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

/// One window layout per setup and per virtual desktop: windows on another desktop are hidden from the capture, so
/// one record for all desktops would be overwritten by whichever desktop is showing.
fn layout_key(setup: &str, desktop: usize) -> String {
    if desktop == 0 { format!("setup_layout:{setup}") } else { format!("setup_layout:{setup}#d{desktop}") }
}

fn saved(db: &Db, setup: &str, desktop: usize) -> Vec<Saved> {
    db.kv_get(&layout_key(setup, desktop)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn desktop_now() -> usize {
    super::desktops::list().current
}

fn icons_key(setup: &str) -> String {
    format!("setup_icons:{setup}")
}

fn saved_icons(db: &Db, setup: &str) -> Vec<super::desktop_icons::Named> {
    db.kv_get(&icons_key(setup)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// « Tidy now » for the desktop icons: a grid sorted by name over the main display's work area. The desktop view's
/// coordinates start at the top left of the whole desktop (all screens). Where they sat is written, with the setup
/// it was on, under `setup_icons_before_tidy` first, and nothing moves unless that worked: one tidy can be taken back.
fn tidy_icons(db: &Db) -> Option<usize> {
    let screens = monitors();
    let main = screens.iter().find(|s| s.0.0 == 0 && s.0.1 == 0).or(screens.first())?;
    let origin = (screens.iter().map(|s| s.0.0).min()?, screens.iter().map(|s| s.0.1).min()?);
    let before = super::desktop_icons::named()?;
    let record = serde_json::json!({ "setup": current().0, "icons": before });
    db.kv_set("setup_icons_before_tidy", &record.to_string()).ok()?;
    let n = super::desktop_icons::tidy((main.1.0 - origin.0, main.1.1 - origin.1), (main.1.2, main.1.3))?;
    super::exit_log(&format!("setup layout: tidy put {n} of {} desktop icon(s) in a grid", before.len()));
    Some(n)
}

/// Puts the icons back where they were before the last « Tidy now », on the setup it was done on only (the
/// coordinates mean something else with other displays). Returns how many moved.
pub fn undo_icon_tidy(db: &Db) -> Result<usize, String> {
    let record: serde_json::Value = db.kv_get("setup_icons_before_tidy").and_then(|t| serde_json::from_str(&t).ok()).ok_or("No icon tidy to take back")?;
    if record.get("setup").and_then(|v| v.as_str()) != Some(current().0.as_str()) {
        return Err("That tidy was done with other displays connected".into());
    }
    let before: Vec<super::desktop_icons::Named> = record.get("icons").cloned().and_then(|v| serde_json::from_value(v).ok()).ok_or("No icon tidy to take back")?;
    super::desktop_icons::place_named(before).ok_or_else(|| "The desktop icons cannot be moved right now (auto arrange is on, or Explorer is busy)".to_string())
}

/// « Tidy now », everything: windows into grids and, when `icons`, the desktop icons too. Nothing at all while a
/// fullscreen app is in front.
pub fn tidy_all(db: &Db, icons: bool) -> (usize, usize, Option<usize>) {
    if game_in_front() {
        super::exit_log("setup layout: tidy skipped, a fullscreen app is in front");
        return (0, 0, None);
    }
    let (placed, open) = tidy();
    (placed, open, if icons { tidy_icons(db) } else { None })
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
    let now = displays::setup_snapshot();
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
    /// Desktop icons in its saved layout.
    pub icons: usize,
    pub current: bool,
}

/// Every setup seen so far, the connected one first.
pub fn list(db: &Db) -> Vec<Setup> {
    let (now, now_label) = current();
    let mut all = known(db);
    all.entry(now.clone()).or_insert(serde_json::Value::String(now_label));
    let mut out: Vec<Setup> = all
        .iter()
        .map(|(key, label)| Setup { key: key.clone(), label: label.as_str().unwrap_or(key).to_string(), enabled: enabled(db, key), windows: saved(db, key, desktop_now()).len(), icons: saved_icons(db, key).len(), current: *key == now })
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

/// The layout he kept for the displays connected now, if any.
fn kept_displays(db: &Db) -> Option<Vec<displays::SavedDisplay>> {
    let all: serde_json::Map<String, serde_json::Value> = db.kv_get("display_layouts").and_then(|j| serde_json::from_str(&j).ok())?;
    all.get(&displays::layout_key(&displays::setup_snapshot())).cloned().and_then(|v| serde_json::from_value(v).ok())
}

/// The display layout he kept for the displays connected now (`display_layouts`, written by « Keep » in the display
/// panel), when they do not sit that way: put back, at most twice in ten minutes (a layout Windows will not hold must
/// not be tried forever). True when the displays were moved: the watcher then waits for them to settle again.
fn align_displays(db: &Db, tries: &mut Vec<Instant>) -> bool {
    tries.retain(|t| t.elapsed() < Duration::from_secs(600));
    if tries.len() >= 2 {
        return false;
    }
    let now = displays::setup_snapshot();
    let all: serde_json::Map<String, serde_json::Value> = match db.kv_get("display_layouts").and_then(|j| serde_json::from_str(&j).ok()) {
        Some(all) => all,
        None => return false,
    };
    let Some(kept) = all.get(&displays::layout_key(&now)).cloned().and_then(|v| serde_json::from_value::<Vec<displays::SavedDisplay>>(v).ok()) else { return false };
    match displays::restore_kept(&kept) {
        Ok(Some(moved)) => {
            tries.push(Instant::now());
            super::exit_log(&format!("display layout: put back saved alignment ({moved})"));
            true
        }
        Ok(None) => {
            // Handed to Windows' display database only when this exact arrangement was not handed over before
            // (build 197: the save re-applies the configuration, which must not happen on every start).
            let (key, text) = (displays::layout_key(&now), serde_json::to_string(&kept).unwrap_or_default());
            let mut done: serde_json::Map<String, serde_json::Value> = db.kv_get("display_layouts_in_windows").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
            if done.get(&key).and_then(|v| v.as_str()) != Some(text.as_str()) && displays::persist_kept(&kept) {
                done.insert(key, serde_json::Value::String(text));
                let _ = db.kv_set("display_layouts_in_windows", &serde_json::Value::Object(done).to_string());
            }
            false
        }
        Err(why) => {
            tries.push(Instant::now());
            super::exit_log(&format!("display layout: saved alignment not put back ({why})"));
            false
        }
    }
}

fn rects() -> Vec<(R, u32)> {
    monitors().into_iter().map(|m| (m.0, m.2)).collect()
}

/// What the watcher compares from one look to the next: each monitor's rect and DPI (not its work area: Herzbar's
/// own bar changes that) and the setup key, so a different monitor of the same size on the same port is a change.
fn observe() -> (Vec<(R, u32)>, String, String) {
    let (key, label) = current();
    (rects(), key, label)
}

/// Started once. Every few seconds: a display change, once it has stood still (and DWM is no longer fragile), puts
/// the windows and icons of the setup that is there back; otherwise an arrangement that has not moved between two
/// looks is saved for it. Nothing happens while a fullscreen app is in front.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("lucent-setup-layouts".into()).spawn(move || {
        let mut seen = observe();
        let mut changed_at: Option<Instant> = None;
        // The setup the windows were last settled on (None until the first look).
        let mut setup: Option<String> = None;
        let mut capture_from = Instant::now() + CAPTURE_AFTER;
        let mut desktop = desktop_now();
        let mut last_look: Option<Vec<(String, String, bool, [i32; 4])>> = None;
        let mut last_saved: Option<Vec<(String, String, bool, [i32; 4])>> = None;
        // Desktop icons: looked at every sixth tick (each look is a round of calls into Explorer).
        let mut tick = 0u32;
        let mut icons_look: Option<Vec<super::desktop_icons::Named>> = None;
        let mut icons_saved: Option<Vec<super::desktop_icons::Named>> = None;
        // A saved icon layout that could not be put back yet (Explorer restarting): retried, and nothing is saved
        // over it meanwhile.
        let mut icons_owed = false;
        // (last seen in front, first seen in front) of a fullscreen app.
        let mut game: Option<(Instant, Instant)> = None;
        let mut align_tries: Vec<Instant> = Vec::new();
        let mut last_tick = std::time::SystemTime::now();
        let mut woke_pending = false;
        let mut named_at = Instant::now();
        loop {
            super::presence::pause(TICK, TICK_AWAY);
            let Some(state) = app.try_state::<crate::AppState>() else { continue };
            let db = &state.db;
            // A long gap between two ticks is a sleep (build 195; Richard, 2026-12-20: every sleep disconnects his
            // monitors, dock or not, and they reconnect on wake). The displays can look exactly as before by the
            // time this runs, with every window already thrown onto one screen in between: a wake counts as a
            // display change, so the setup that is there gets its displays, windows and icons put back.
            let woke = slept(last_tick.elapsed().unwrap_or_default());
            last_tick = std::time::SystemTime::now();
            if woke && setup.is_some() {
                super::exit_log("setup layout: back from sleep, treating it as a display change");
                changed_at = Some(Instant::now());
                woke_pending = true;
                last_look = None;
                icons_look = None;
            }
            if game_in_front() {
                if game.is_none() {
                    super::exit_log("setup layout: paused, a fullscreen app is in front");
                }
                game = Some((Instant::now(), game.map_or_else(Instant::now, |g| g.1)));
                last_look = None;
                icons_look = None;
                continue;
            }
            // Asking Windows for the displays' names is a driver round trip per screen: skipped while nothing is going
            // on and every rect and scale is as before. A same-size screen swapped on the same port changes only the
            // name, so it is asked again each minute (and by `still` before anything is saved or moved).
            let now = if !woke && game.is_none() && changed_at.is_none() && named_at.elapsed() < NAMES_EVERY && rects() == seen.0 {
                seen.clone()
            } else {
                named_at = Instant::now();
                observe()
            };
            if let Some((last, first)) = game {
                if last.elapsed() < AFTER_GAME {
                    continue;
                }
                // Still the game's resolution on the same displays (it is in the background): not a new setup. Given
                // up after half an hour, in case he changed the resolution himself.
                let games_mode = setup.as_deref().is_some_and(|s| s != now.1 && same_outputs(s, &now.1));
                if games_mode && first.elapsed() < Duration::from_secs(30 * 60) {
                    continue;
                }
                game = None;
                super::exit_log("setup layout: resumed");
                // Windows may have shuffled the windows while the resolution was different: put them back.
                seen = now;
                changed_at = Some(Instant::now());
                continue;
            }
            if now != seen {
                super::exit_log(&format!("setup layout: displays look different ({})", difference(&seen.0, &now.0)));
                seen = now;
                changed_at = Some(Instant::now());
                last_look = None;
                icons_look = None;
                continue;
            }
            // A made-up display while no real one is on: no setup of his, nothing to save or put back.
            if stand_in(&seen.0) {
                changed_at = Some(Instant::now());
                last_look = None;
                icons_look = None;
                continue;
            }
            let key = seen.1.clone();
            let scale = scale_tag(&seen.0);
            if setup.is_none() && changed_at.is_none() {
                // First look after start with the displays standing still. The displays go back to the layout he kept
                // if they lost it; otherwise nothing is moved, the setup is noted.
                if enabled(db, &key) && !super::dwm_guard::quiet() && align_displays(db, &mut align_tries) {
                    changed_at = Some(Instant::now());
                    continue;
                }
                remember(db, &key, &seen.2);
                desktop = desktop_now();
                last_saved = Some(places(&saved(db, &key, desktop)));
                icons_saved = Some(saved_icons(db, &key));
                setup = Some(key);
                continue;
            }
            // Nothing is moved or saved unless the displays are still what was seen and no game came to the front.
            let still = |seen: &(Vec<(R, u32)>, String, String)| observe() == *seen && !game_in_front();
            if let Some(at) = changed_at {
                // The fragile minutes after a resume are for Herzbar's own DWM effects. Looking needs no wait, and
                // moving a window that is out of place is what Windows itself does then: 20 s, not the whole quiet
                // period (build 197; Richard, 2026-12-20: the restore came three minutes after the wake).
                let quiet = super::dwm_guard::quiet();
                if at.elapsed() < if quiet { WHEN_QUIET } else { SETTLE } {
                    continue;
                }
                // Moving a display is another matter: that waits for the quiet period to end, and the windows with it.
                if quiet && enabled(db, &key) && kept_displays(db).is_some_and(|kept| displays::kept_differs(&kept)) {
                    continue;
                }
                let why = if std::mem::take(&mut woke_pending) { "back from sleep" } else { "displays changed" };
                changed_at = None;
                capture_from = Instant::now() + CAPTURE_AFTER;
                last_look = None;
                icons_look = None;
                remember(db, &key, &seen.2);
                desktop = desktop_now();
                icons_owed = false;
                if enabled(db, &key) {
                    if !still(&seen) {
                        changed_at = Some(Instant::now());
                        continue;
                    }
                    // The displays first: windows and icons then land on the corrected geometry, after it settled.
                    if align_displays(db, &mut align_tries) {
                        changed_at = Some(Instant::now());
                        continue;
                    }
                    let fits = (scale_fits(db, &layout_key(&key, desktop), &scale), scale_fits(db, &icons_key(&key), &scale));
                    if fits != (true, true) {
                        super::exit_log(&format!("setup layout: saved at another scale, not put back (windows {}, icons {})", !fits.0, !fits.1));
                    }
                    let layout = if fits.0 { saved(db, &key, desktop) } else { Vec::new() };
                    let done = win_layouts::apply(&layout);
                    let rescued = rescue_all();
                    // Explorer re-flows the icons a moment after the change, sometimes twice: looked at twice. An
                    // icon already on its saved spot is not written, so a desktop that is fine is only read.
                    let icons = if fits.1 { saved_icons(db, &key) } else { Vec::new() };
                    let mut icons_moved = (Some(0), Some(0));
                    if !icons.is_empty() {
                        let first = super::desktop_icons::place_named(icons.clone());
                        std::thread::sleep(Duration::from_secs(3));
                        let second = if still(&seen) { super::desktop_icons::place_named(icons.clone()) } else { None };
                        icons_owed = second.is_none();
                        icons_moved = (first, second);
                    }
                    if done.moved == 0 && rescued == 0 && done.refused.is_empty() && icons_moved == (Some(0), Some(0)) {
                        super::exit_log(&format!("setup layout: {why}, everything already in place ({} window(s), {} icon(s) checked)", done.in_place, icons.len()));
                    } else {
                        super::exit_log(&format!(
                            "setup layout: {why} ({} display(s), {}), {} window(s) put back, {} already in place, of {} saved, {rescued} pulled back on screen",
                            seen.0.len(),
                            if setup.as_deref() == Some(key.as_str()) { "same setup" } else { "another setup" },
                            done.moved,
                            done.in_place,
                            layout.len()
                        ));
                        if !icons.is_empty() {
                            super::exit_log(&format!("setup layout: desktop icons put back, {:?} then {:?} moved of {} saved", icons_moved.0, icons_moved.1, icons.len()));
                        }
                    }
                    if !done.absent.is_empty() || !done.refused.is_empty() {
                        super::exit_log(&format!("setup layout: not put back: not open now [{}], refused [{}]", done.absent.join(", "), done.refused.join(", ")));
                    }
                }
                last_saved = Some(places(&saved(db, &key, desktop)));
                icons_saved = Some(saved_icons(db, &key));
                setup = Some(key);
                continue;
            }
            if Instant::now() < capture_from || !enabled(db, &key) {
                continue;
            }
            // What stands was looked at after the last input, and it is what is saved: nothing to read again.
            let untouched = super::window_manager::idle_for() >= UNTOUCHED;
            tick = tick.wrapping_add(1);
            if tick % 6 == 0 && (icons_owed || !untouched || icons_look.is_none() || icons_look != icons_saved) {
                if icons_owed {
                    if still(&seen) && scale_fits(db, &icons_key(&key), &scale) && super::desktop_icons::place_named(saved_icons(db, &key)).is_some() {
                        icons_owed = false;
                        icons_look = None;
                        super::exit_log("setup layout: desktop icons put back on a later try");
                    }
                } else if let Some(now_icons) = super::desktop_icons::named() {
                    if icons_look.as_ref() == Some(&now_icons) && icons_saved.as_ref() != Some(&now_icons) && still(&seen) {
                        if let Ok(text) = serde_json::to_string(&now_icons) {
                            if db.kv_set(&icons_key(&key), &text).is_ok() {
                                let _ = db.kv_set(&format!("{}~scale", icons_key(&key)), &scale);
                                icons_saved = Some(now_icons.clone());
                            }
                        }
                    }
                    icons_look = Some(now_icons);
                }
            }
            if untouched && last_look.is_some() && last_look == last_saved {
                continue;
            }
            // Another virtual desktop shows other windows: its own record, and two fresh looks before saving.
            let desktop_here = desktop_now();
            if desktop_here != desktop {
                desktop = desktop_here;
                last_look = None;
                last_saved = Some(places(&saved(db, &key, desktop)));
                continue;
            }
            let look = win_layouts::capture();
            if look.is_empty() {
                continue;
            }
            let now_places = places(&look);
            // Saved only when it stood still between two looks, differs from what is stored, and the displays and
            // the desktop are still the ones it was read on.
            if last_look.as_ref() == Some(&now_places) && last_saved.as_ref() != Some(&now_places) && still(&seen) && desktop_now() == desktop {
                if let Ok(text) = serde_json::to_string(&look) {
                    if db.kv_set(&layout_key(&key, desktop), &text).is_ok() {
                        let _ = db.kv_set(&format!("{}~scale", layout_key(&key, desktop)), &scale);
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
        // One row of pixels of its top edge at the bottom of the screen is not a title bar: pulled up.
        assert_eq!(rescue((100, 1391, 800, 600), &[WIDE]), Some((100, 792, 800, 600)));
        // Straddling two screens with the title bar on the second: fine.
        assert_eq!(rescue((3300, 0, 900, 600), &[WIDE, TALL]), None);
        assert_eq!(rescue((0, 0, 100, 100), &[]), None);
    }

    #[test]
    fn a_borderless_window_over_a_whole_monitor_is_fullscreen_and_a_maximized_app_is_not() {
        let monitor: R = (0, 0, 3440, 1440);
        assert!(is_fullscreen((0, 0, 3440, 1440), false, &[monitor]));
        // A maximized window hangs over the edges by its borders but has a title bar.
        assert!(!is_fullscreen((-8, -8, 3456, 1456), true, &[monitor]));
        // Borderless but only the work area (the bar's strip is free), or a smaller window: not fullscreen.
        assert!(!is_fullscreen((0, 0, 3440, 1392), false, &[monitor]));
        assert!(!is_fullscreen((100, 100, 1280, 720), false, &[monitor]));
        // On the second screen.
        assert!(is_fullscreen((3440, -884, 1440, 2560), false, &[monitor, (3440, -884, 1440, 2560)]));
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
    fn a_changed_title_is_not_a_changed_layout_but_two_windows_trading_places_is() {
        let s = |exe: &str, title: &str, x: i32| Saved { exe: exe.into(), title: title.into(), maximized: false, rect: [x, 0, x + 800, 600] };
        // One window of an app: its title does not matter, its place does.
        assert_eq!(places(&[s("chrome.exe", "Mail", 0), s("code.exe", "a.rs", 900)]), places(&[s("code.exe", "b.rs", 900), s("chrome.exe", "News", 0)]));
        assert_ne!(places(&[s("chrome.exe", "Mail", 0)]), places(&[s("chrome.exe", "Mail", 10)]));
        // Two windows of one app swapped: the same rectangles, but a different arrangement.
        assert_ne!(places(&[s("code.exe", "a.txt", 0), s("code.exe", "b.txt", 900)]), places(&[s("code.exe", "b.txt", 0), s("code.exe", "a.txt", 900)]));
        assert_eq!(label_of(&["DELL U2720QM".into(), " AW3423DWF ".into()]), "AW3423DWF + DELL U2720QM");
        assert_eq!(label_of(&[]), "This display");
    }

    #[test]
    fn only_a_gap_of_a_minute_or_more_between_looks_is_a_sleep() {
        assert!(!slept(TICK));
        assert!(!slept(Duration::from_secs(25)));
        assert!(slept(Duration::from_secs(60)));
        assert!(slept(Duration::from_secs(8 * 3600)));
    }

    #[test]
    fn a_resolution_change_on_the_same_displays_is_the_same_outputs() {
        assert!(same_outputs("dell u2720qm@3840x2160", "dell u2720qm@1920x1080"));
        assert!(same_outputs("aw3423dwf@3440x1440|built-in display@2880x1800", "built-in display@1440x900|aw3423dwf@3440x1440"));
        assert!(!same_outputs("dell u2720qm@3840x2160", "aw3423dwf@3440x1440"));
        assert!(!same_outputs("aw3423dwf@3440x1440|built-in display@2880x1800", "built-in display@2880x1800"));
    }

    #[test]
    fn a_made_up_display_is_no_setup_and_a_scale_change_is_named() {
        let dock = vec![((0, 0, 3440, 1440), 96), ((3440, -884, 2160, 3840), 144)];
        let laptop = vec![((0, 0, 2880, 1800), 192)];
        assert!(stand_in(&[((0, 0, 1024, 768), 96)]));
        assert!(!stand_in(&laptop));
        assert!(!stand_in(&dock));
        // Scales read left to right, whatever order Windows lists the screens in.
        assert_eq!(scale_tag(&dock), "96,144");
        assert_eq!(scale_tag(&[dock[1], dock[0]]), "96,144");
        assert_eq!(difference(&dock, &laptop), "2 -> 1 display(s)");
        assert_eq!(difference(&laptop, &[((0, 0, 2880, 1800), 240)]), "scale 192 -> 240");
        assert_eq!(difference(&laptop, &[((0, 0, 1920, 1200), 192)]), "size or place");
        assert_eq!(difference(&laptop, &laptop), "other displays of the same size");
    }
}
