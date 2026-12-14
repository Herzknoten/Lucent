//! Sticky notes (build 111, Richard 2026-12-13: « a sticky note feature similar to the Windows one, that stays in the
//! widget but can also live outside it, can be kept on top, and better perf »).
//!
//! Every note lives in the bar's « Sticky notes » widget. A note can also be put on the desktop: then it gets its own
//! small window (`sticky-<id>`), optionally always on top, that remembers where it was and comes back at the next
//! start. Closing that window puts the note back in the bar only; deleting removes it everywhere.
//!
//! Cost: one opaque, undecorated window per note on the desktop, whose page loads no data hub and polls nothing (the
//! text syncs on `stickies:changed`). All notes are one kv row (`sticky_notes`), part of the portable bundle.

use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const KEY: &str = "sticky_notes";
const LABEL_PREFIX: &str = "sticky-";
const MAX_NOTES: usize = 200;
const MAX_TEXT: usize = 100_000;
pub const COLORS: [&str; 7] = ["yellow", "green", "pink", "purple", "blue", "gray", "charcoal"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Sticky {
    pub id: String,
    pub text: String,
    pub color: String,
    /// On the desktop in its own window.
    pub out: bool,
    pub on_top: bool,
    /// Physical bounds of its window, once it was on the desktop.
    pub bounds: Option<[i32; 4]>,
    /// Unix ms of the last text change (newest first in the widget).
    pub updated: i64,
}

/// Plain identifiers only: the id becomes part of a window label and a URL.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// What gets stored: known colors, bounded text, newest first, at most `MAX_NOTES`.
pub fn tidy(mut notes: Vec<Sticky>) -> Vec<Sticky> {
    notes.retain(|n| valid_id(&n.id));
    for n in &mut notes {
        if !COLORS.contains(&n.color.as_str()) {
            n.color = COLORS[0].into();
        }
        if n.text.len() > MAX_TEXT {
            let mut cut = MAX_TEXT;
            while !n.text.is_char_boundary(cut) {
                cut -= 1;
            }
            n.text.truncate(cut);
        }
    }
    let mut seen = std::collections::HashSet::new();
    notes.retain(|n| seen.insert(n.id.clone()));
    notes.sort_by(|a, b| b.updated.cmp(&a.updated));
    notes.truncate(MAX_NOTES);
    notes
}

/// Upserts `note` into `notes`, keeping the stored window state when the caller only edited text or color.
pub fn upsert(notes: &mut Vec<Sticky>, note: Sticky) {
    match notes.iter_mut().find(|n| n.id == note.id) {
        Some(old) => {
            old.text = note.text;
            old.color = note.color;
            old.updated = note.updated;
        }
        None => notes.push(note),
    }
}

static LOCK: Mutex<()> = Mutex::new(());

pub fn load(app: &AppHandle) -> Vec<Sticky> {
    let raw = app.state::<crate::AppState>().db.kv_get(KEY);
    raw.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(app: &AppHandle, notes: Vec<Sticky>) -> Result<Vec<Sticky>, String> {
    let notes = tidy(notes);
    let text = serde_json::to_string(&notes).map_err(|e| e.to_string())?;
    app.state::<crate::AppState>().db.kv_set(KEY, &text).map_err(|e| e.to_string())?;
    let _ = app.emit("stickies:changed", &notes);
    Ok(notes)
}

/// Read, change, write, broadcast: one at a time.
fn edit(app: &AppHandle, f: impl FnOnce(&mut Vec<Sticky>) -> Result<(), String>) -> Result<Vec<Sticky>, String> {
    let _guard = LOCK.lock();
    let mut notes = load(app);
    f(&mut notes)?;
    store(app, notes)
}

pub fn save(app: &AppHandle, note: Sticky) -> Result<Vec<Sticky>, String> {
    if !valid_id(&note.id) {
        return Err("bad note id".into());
    }
    // The desktop window is named after the note, so Alt+Tab tells notes apart.
    if let Some(w) = app.get_webview_window(&label(&note.id)) {
        let _ = w.set_title(&window_title(&note.text));
    }
    edit(app, |notes| {
        // A late save from an editor that was still open (typed, then deleted within its 500 ms save delay) must not
        // bring a deleted note back (build 141; Richard: « takes a while before the note is deleted »).
        if !DELETED.lock().contains(&note.id) {
            upsert(notes, note);
        }
        Ok(())
    })
}

/// Ids deleted in this run. Undo saves the note again under a new id.
static DELETED: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

/// Pure: « Note: first line » (60 characters at most), or « Sticky note » while empty.
pub fn window_title(text: &str) -> String {
    match text.lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(line) => format!("Note: {}", line.chars().take(60).collect::<String>()),
        None => "Sticky note".to_string(),
    }
}

pub fn delete(app: &AppHandle, id: &str) -> Result<Vec<Sticky>, String> {
    close_window(app, id);
    {
        let mut gone = DELETED.lock();
        if gone.len() > 200 {
            gone.clear();
        }
        gone.push(id.to_string());
    }
    edit(app, |notes| {
        notes.retain(|n| n.id != id);
        Ok(())
    })
}

fn label(id: &str) -> String {
    format!("{LABEL_PREFIX}{id}")
}

fn close_window(app: &AppHandle, id: &str) {
    if let Some(w) = app.get_webview_window(&label(id)) {
        let _ = w.destroy();
    }
}

/// Puts a note on the desktop (`out`) or back in the bar only.
pub fn set_out(app: &AppHandle, id: &str, out: bool) -> Result<Vec<Sticky>, String> {
    let notes = edit(app, |notes| {
        let n = notes.iter_mut().find(|n| n.id == id).ok_or("no such note")?;
        n.out = out;
        Ok(())
    })?;
    if out {
        if let Some(n) = notes.iter().find(|n| n.id == id) {
            open_window(app, n)?;
        }
    } else {
        close_window(app, id);
    }
    Ok(notes)
}

/// Build 130, the note hotkey: a new empty note straight onto the desktop, focused, in the colour of the last one.
pub fn new_on_desktop(app: &AppHandle) -> Result<(), String> {
    let now = chrono::Utc::now().timestamp_millis();
    let color = load(app).iter().max_by_key(|n| n.updated).map(|n| n.color.clone()).unwrap_or_else(|| "yellow".into());
    let id = format!("{}-k{}", radix36(now as u64), now % 1000);
    save(app, Sticky { id: id.clone(), text: String::new(), color, out: false, on_top: false, bounds: None, updated: now })?;
    set_out(app, &id, true).map(|_| ())
}

fn radix36(mut n: u64) -> String {
    let mut out = Vec::new();
    while n > 0 {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// « Show all notes »: every note on the desktop comes to the front (the last one keeps the keyboard). Returns how many.
pub fn show_all(app: &AppHandle) -> usize {
    let mut shown = 0;
    for n in load(app).iter().filter(|n| n.out) {
        if open_window(app, n).is_ok() {
            shown += 1;
        }
    }
    shown
}

pub fn set_on_top(app: &AppHandle, id: &str, on_top: bool) -> Result<Vec<Sticky>, String> {
    if let Some(w) = app.get_webview_window(&label(id)) {
        let _ = w.set_always_on_top(on_top);
    }
    edit(app, |notes| {
        let n = notes.iter_mut().find(|n| n.id == id).ok_or("no such note")?;
        n.on_top = on_top;
        Ok(())
    })
}

/// Bounds still on some monitor, else `None` (the window is then centred on the main one).
fn visible_bounds(app: &AppHandle, b: [i32; 4]) -> Option<[i32; 4]> {
    let [x, y, w, _] = b;
    let monitors = app.available_monitors().ok()?;
    let inside = monitors.iter().any(|m| {
        let (p, s) = (m.position(), m.size());
        let (cx, cy) = (x + w.min(200) / 2, y + 16);
        cx >= p.x && cx < p.x + s.width as i32 && cy >= p.y && cy < p.y + s.height as i32
    });
    inside.then_some(b)
}

fn open_window(app: &AppHandle, n: &Sticky) -> Result<(), String> {
    let lbl = label(&n.id);
    if let Some(w) = app.get_webview_window(&lbl) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let mut builder = WebviewWindowBuilder::new(app, &lbl, WebviewUrl::App(format!("index.html?window=sticky&id={}", n.id).into()))
        .title(window_title(&n.text))
        .inner_size(260.0, 260.0)
        .min_inner_size(170.0, 120.0)
        .decorations(false)
        // Opaque: a transparent (layered) window costs DWM more for every frame.
        .transparent(false)
        .shadow(true)
        .resizable(true)
        .maximizable(false)
        .minimizable(false)
        // In Alt+Tab (Richard, 2026-12-13: a note out of the widget « is not in alt tab ... I couldn't find it anymore »).
        .skip_taskbar(false)
        .always_on_top(n.on_top)
        .visible(false);
    if let Some(args) = crate::win32::window_manager::shared_browser_args(app) {
        builder = builder.additional_browser_args(&args);
    }
    crate::win32::dwm_guard::trace("sticky window create", 0);
    let window = builder.build().map_err(|e| format!("could not open the note: {e}"))?;
    crate::app_icon::apply_to(&window);
    match n.bounds.and_then(|b| visible_bounds(app, b)) {
        Some([x, y, w, h]) => {
            let _ = window.set_size(PhysicalSize::new(w.max(120) as u32, h.max(100) as u32));
            let _ = window.set_position(PhysicalPosition::new(x, y));
        }
        None => {
            let _ = window.center();
        }
    }
    track_bounds(app, &window, n.id.clone());
    let _ = window.show();
    Ok(())
}

/// Moves and resizes are saved half a second after they stop (a drag fires dozens).
fn track_bounds(app: &AppHandle, window: &WebviewWindow, id: String) {
    static PENDING: Mutex<Vec<(String, [i32; 4], std::time::Instant)>> = Mutex::new(Vec::new());
    static WRITER: std::sync::Once = std::sync::Once::new();
    let handle = app.clone();
    WRITER.call_once(move || {
        let _ = std::thread::Builder::new().name("lucent-stickies".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_millis(250));
            let due: Vec<(String, [i32; 4])> = {
                let mut p = PENDING.lock();
                let (ready, keep): (Vec<_>, Vec<_>) = p.drain(..).partition(|(_, _, at)| at.elapsed() >= Duration::from_millis(500));
                *p = keep;
                ready.into_iter().map(|(id, b, _)| (id, b)).collect()
            };
            if due.is_empty() {
                continue;
            }
            let _ = edit(&handle, |notes| {
                for (id, b) in &due {
                    if let Some(n) = notes.iter_mut().find(|n| &n.id == id) {
                        n.bounds = Some(*b);
                    }
                }
                Ok(())
            });
        });
    });
    let w = window.clone();
    window.on_window_event(move |e| {
        if let WindowEvent::CloseRequested { .. } = e {
            // Closed from the keyboard (Alt+F4): back in the bar, not reopened at the next start.
            let (app, id) = (w.app_handle().clone(), id.clone());
            std::thread::spawn(move || {
                let _ = edit(&app, |notes| {
                    if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                        n.out = false;
                    }
                    Ok(())
                });
            });
            return;
        }
        if matches!(e, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
            let (Ok(p), Ok(s)) = (w.outer_position(), w.outer_size()) else { return };
            let b = [p.x, p.y, s.width as i32, s.height as i32];
            let mut pending = PENDING.lock();
            pending.retain(|(i, _, _)| i != &id);
            pending.push((id.clone(), b, std::time::Instant::now()));
        }
    });
}

/// At start (called by the dock page): every note left on the desktop comes back, once DWM is settled.
pub fn restore(app: &AppHandle) {
    for n in load(app).into_iter().filter(|n| n.out) {
        let handle = app.clone();
        crate::win32::dwm_guard::when_settled(&format!("sticky:{}", n.id), move || {
            let h = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                let _ = open_window(&h, &n);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, updated: i64) -> Sticky {
        Sticky { id: id.into(), text: "x".into(), color: "yellow".into(), updated, ..Default::default() }
    }

    #[test]
    fn tidy_sorts_dedups_and_cleans() {
        let mut bad = note("a b", 5);
        bad.color = "red".into();
        let mut odd = note("c", 3);
        odd.color = "magenta".into();
        let out = tidy(vec![note("a", 1), note("b", 9), note("a", 2), bad, odd]);
        let ids: Vec<_> = out.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
        assert_eq!(out[1].color, "yellow");
        let mut big = note("big", 0);
        big.text = "é".repeat(MAX_TEXT);
        assert!(tidy(vec![big])[0].text.len() <= MAX_TEXT);
    }

    #[test]
    fn upsert_keeps_window_state() {
        let mut notes = vec![Sticky { out: true, on_top: true, bounds: Some([1, 2, 3, 4]), ..note("a", 1) }];
        upsert(&mut notes, Sticky { text: "new".into(), color: "blue".into(), ..note("a", 7) });
        assert_eq!(notes[0].text, "new");
        assert_eq!(notes[0].color, "blue");
        assert!(notes[0].out && notes[0].on_top);
        assert_eq!(notes[0].bounds, Some([1, 2, 3, 4]));
        upsert(&mut notes, note("b", 2));
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn ids_are_plain() {
        assert!(valid_id("k3x9-a1"));
        assert!(!valid_id(""));
        assert!(!valid_id("../x"));
        assert!(!valid_id(&"a".repeat(33)));
    }
}
