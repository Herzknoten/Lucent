//! Window layouts (build 135; Richard picked « window layouts save/restore », 2026-12-13). One saved arrangement per
//! context (« desk », « away »): where every open app window sits and whether it is maximized. Restoring moves the
//! windows that are open now back to those places; it starts nothing and closes nothing. Kept in `kv`, never logged.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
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

/// Moves the open windows to their saved places. Returns (moved, open windows). Windows of elevated apps refuse.
pub fn apply(saved: &[Saved]) -> (usize, usize) {
    let open = apps_enum::enumerate_windows();
    let pairs = |v: Vec<(String, String)>| v;
    let saved_keys = pairs(saved.iter().map(|s| (s.exe.clone(), s.title.clone())).collect());
    let open_keys = pairs(open.iter().map(|w| (w.exe.to_lowercase(), w.title.clone())).collect());
    let mut moved = 0;
    for (i, j) in plan(&saved_keys, &open_keys) {
        let (hwnd, s) = (open[i].hwnd, &saved[j]);
        let Some(mut p) = placement(hwnd) else { continue };
        let minimized = p.showCmd == SW_SHOWMINIMIZED.0 as u32;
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
        if unsafe { SetWindowPlacement(hwnd, &p) }.is_ok() {
            moved += 1;
        }
    }
    (moved, open.len())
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
    super::exit_log(&format!("window layout: moved {} of {} open windows ({} saved)", done.0, done.1, saved.len()));
    Ok(done)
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
}
