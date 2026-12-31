//! Window layouts (build 135; Richard picked « window layouts save/restore », 2026-12-13). One saved arrangement per
//! context (« desk », « away »): where every open app window sits and whether it is maximized. Restoring moves the
//! windows that are open now back to those places; it starts nothing and closes nothing. Kept in `kv`, never logged.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SetWindowPlacement, WINDOWPLACEMENT, WPF_ASYNCWINDOWPLACEMENT,
    WPF_RESTORETOMAXIMIZED,
};

use super::apps_enum;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Lowercase image path.
    pub exe: String,
    pub title: String,
    pub maximized: bool,
    /// The restored (not maximized) rectangle: left, top, right, bottom in workspace coordinates.
    pub rect: [i32; 4],
}

fn key(slot: &str) -> String {
    format!("window_layout_{}", if slot == "away" { "away" } else { "desk" })
}

fn placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(hwnd, &mut p) }.ok().map(|_| p)
}

pub fn capture() -> Vec<Saved> {
    apps_enum::enumerate_windows()
        .into_iter()
        .filter_map(|w| {
            let p = placement(w.hwnd)?;
            let minimized = p.showCmd == SW_SHOWMINIMIZED.0 as u32;
            let maximized = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (minimized && p.flags.contains(WPF_RESTORETOMAXIMIZED));
            let r = p.rcNormalPosition;
            Some(Saved { exe: w.exe.to_lowercase(), title: w.title, maximized, rect: [r.left, r.top, r.right, r.bottom] })
        })
        .collect()
}

/// Pure: which saved place each open window takes, as (open index, saved index). Per app, windows whose title is
/// unchanged go first; the rest pair up in order. A window with no saved place for its app is left alone.
pub fn plan(saved: &[(String, String)], open: &[(String, String)]) -> Vec<(usize, usize)> {
    let mut used = vec![false; saved.len()];
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut later: Vec<usize> = Vec::new();
    for (i, (exe, title)) in open.iter().enumerate() {
        match saved.iter().enumerate().position(|(j, s)| !used[j] && s.0 == *exe && s.1 == *title) {
            Some(j) => {
                used[j] = true;
                out.push((i, j));
            }
            None => later.push(i),
        }
    }
    for i in later {
        if let Some(j) = saved.iter().enumerate().position(|(j, s)| !used[j] && s.0 == open[i].0) {
            used[j] = true;
            out.push((i, j));
        }
    }
    out.sort();
    out
}

/// What `apply` did. Apps are named by image file only, never by window title.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Outcome {
    pub moved: usize,
    /// Already where they were saved: not touched at all.
    pub in_place: usize,
    pub open: usize,
    /// Saved places whose window is not open now.
    pub absent: Vec<String>,
    /// Windows that would not move (elevated apps).
    pub refused: Vec<String>,
}

/// Pure. A window that needs nothing: maximized on the screen it was saved on, or (not maximized) within a few px
/// of its saved rectangle (build 197; Richard, 2026-12-20: after a wake every maximized window was un-maximized and
/// maximized again although nothing had moved, a visible flash).
pub fn settled(now: [i32; 4], now_max: bool, saved: [i32; 4], saved_max: bool, same_screen: bool) -> bool {
    if saved_max { now_max && same_screen } else { !now_max && now.iter().zip(saved).all(|(a, b)| (a - b).abs() <= 4) }
}

/// Pure. « chrome.exe » of a lowercase image path.
pub fn image(exe: &str) -> String {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string()
}

fn screen_of(r: [i32; 4]) -> isize {
    let r = RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
    unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) }.0 as isize
}

/// Moves the open windows that are not at their saved places back to them; the others are not touched.
/// Windows of elevated apps refuse.
pub fn apply(saved: &[Saved]) -> Outcome {
    let open = apps_enum::enumerate_windows();
    let saved_keys: Vec<(String, String)> = saved.iter().map(|s| (s.exe.clone(), s.title.clone())).collect();
    let open_keys: Vec<(String, String)> = open.iter().map(|w| (w.exe.to_lowercase(), w.title.clone())).collect();
    let mut out = Outcome { open: open.len(), ..Default::default() };
    let mut taken = vec![false; saved.len()];
    for (i, j) in plan(&saved_keys, &open_keys) {
        taken[j] = true;
        let (hwnd, s) = (open[i].hwnd, &saved[j]);
        let Some(mut p) = placement(hwnd) else { continue };
        let minimized = p.showCmd == SW_SHOWMINIMIZED.0 as u32;
        let now_max = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (minimized && p.flags.contains(WPF_RESTORETOMAXIMIZED));
        let n = p.rcNormalPosition;
        let now = [n.left, n.top, n.right, n.bottom];
        let screen = if minimized { screen_of(now) } else { unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize };
        if settled(now, now_max, s.rect, s.maximized, screen == screen_of(s.rect)) {
            out.in_place += 1;
            continue;
        }
        p.rcNormalPosition = RECT { left: s.rect[0], top: s.rect[1], right: s.rect[2], bottom: s.rect[3] };
        // Posted, not sent: an app whose window thread hangs cannot hold up the others (build 193).
        p.flags |= WPF_ASYNCWINDOWPLACEMENT;
        // A minimized window stays minimized and comes back at its saved place; nothing takes the focus.
        if minimized {
            p.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
            if s.maximized { p.flags |= WPF_RESTORETOMAXIMIZED } else { p.flags &= !WPF_RESTORETOMAXIMIZED }
        } else if s.maximized {
            // Onto the saved screen first, then maximized there.
            p.showCmd = SW_SHOWNOACTIVATE.0 as u32;
            let _ = unsafe { SetWindowPlacement(hwnd, &p) };
            p.showCmd = SW_SHOWMAXIMIZED.0 as u32;
        } else {
            p.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        }
        if unsafe { SetWindowPlacement(hwnd, &p) }.is_ok() { out.moved += 1 } else { out.refused.push(image(&s.exe)) }
    }
    out.absent = saved.iter().zip(&taken).filter(|(_, t)| !**t).map(|(s, _)| image(&s.exe)).collect();
    out
}

pub fn save(db: &crate::storage::db::Db, slot: &str) -> Result<usize, String> {
    let windows = capture();
    let text = serde_json::to_string(&windows).map_err(|e| e.to_string())?;
    db.kv_set(&key(slot), &text).map_err(|e| e.to_string())?;
    super::exit_log(&format!("window layout: saved {} windows ({})", windows.len(), if slot == "away" { "away" } else { "desk" }));
    Ok(windows.len())
}

fn load(db: &crate::storage::db::Db, slot: &str) -> Vec<Saved> {
    db.kv_get(&key(slot)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn restore(db: &crate::storage::db::Db, slot: &str) -> Result<(usize, usize), String> {
    let saved = load(db, slot);
    if saved.is_empty() {
        return Err("No window layout saved here yet".into());
    }
    let done = apply(&saved);
    super::exit_log(&format!("window layout: moved {} of {} open windows ({} saved, {} already in place)", done.moved, done.open, saved.len(), done.in_place));
    Ok((done.moved + done.in_place, done.open))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn same_titles_first_then_the_rest_in_order() {
        let saved = w(&[("chrome", "Mail"), ("chrome", "Docs"), ("zoom", "Meeting"), ("word", "a.docx")]);
        // Chrome's second window changed tab; Excel was not open when saving; Word is closed now.
        let open = w(&[("chrome", "News"), ("chrome", "Mail"), ("excel", "b.xlsx"), ("zoom", "Meeting")]);
        assert_eq!(plan(&saved, &open), vec![(0, 1), (1, 0), (3, 2)]);
        // More windows open than saved for an app: the extra one stays.
        assert_eq!(plan(&w(&[("chrome", "Mail")]), &w(&[("chrome", "A"), ("chrome", "B")])), vec![(0, 0)]);
        assert_eq!(plan(&[], &open), vec![]);
    }

    #[test]
    fn a_window_already_at_its_saved_place_is_left_alone() {
        let at = [100, 100, 900, 700];
        // Within a few px: nothing to do. Further off, or maximized when it was not: moved.
        assert!(settled([102, 97, 903, 700], false, at, false, true));
        assert!(!settled([110, 100, 910, 700], false, at, false, true));
        assert!(!settled(at, true, at, false, true));
        // Saved maximized: only the screen counts, the restored rectangle underneath does not.
        assert!(settled([0, 0, 50, 50], true, at, true, true));
        assert!(!settled(at, true, at, true, false));
        assert!(!settled(at, false, at, true, true));
        assert_eq!(image("c:\\program files\\google\\chrome.exe"), "chrome.exe");
    }
}
