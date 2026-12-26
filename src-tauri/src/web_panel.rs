//! « Web panel »: one of the user's own web apps (a dashboard, Todoist, a console, a PWA) in a
//! frameless window that pops out of the dock next to the widget that opened it.
//!
//! * One window, label `web-panel`, reused across panels (it navigates when another panel opens):
//!   a WebView2 renderer costs tens of MB, so there is never more than one.
//! * It hides when it loses focus, like the dock's own flyouts, and is destroyed after
//!   `IDLE_DESTROY` hidden so it does not hold memory all day. Cookies stay in the WebView2
//!   profile, so sign-ins (SSO, Cloudflare Access, …) survive both.
//! * The page is remote content: no capability lists this label (no Tauri IPC), and the `glass`
//!   and `wgmedia` protocols refuse it (lib.rs), so it can read none of Herzbar's resources.
//! * Alt+F4 hides it (lib.rs): closing the panel never quits Herzbar.

use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::AppState;
use crate::providers::stack::url_allowed;

pub const LABEL: &str = "web-panel";
const IDLE_DESTROY: Duration = Duration::from_secs(15 * 60);
/// A click on the dock tile first blurs (hides) the panel, then arrives as a toggle: a toggle this
/// soon after a blur-hide means "close", not "open again".
const BLUR_TOGGLE_GRACE: Duration = Duration::from_millis(400);
const GAP: f64 = 10.0;

/// Which panel the window shows (the configured URL, not wherever the page navigated since), when it
/// was last hidden, and a generation that every show bumps. One lock serializes toggles with the idle
/// destroy, so a panel reopened at the 15-minute mark is never destroyed under the user.
struct Panel {
    shown: Option<String>,
    hidden_at: Option<(Instant, String)>,
    generation: u64,
}

static PANEL: Lazy<Mutex<Panel>> = Lazy::new(|| Mutex::new(Panel { shown: None, hidden_at: None, generation: 0 }));

pub fn forbidden() -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder().status(403).body(Vec::new()).expect("static response")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Where the panel goes (physical pixels): on the dock's inward side of the anchor (above a bottom
/// dock, below a top one, right of a left dock, left of a right one), kept on the work area.
pub fn place(anchor: Rect, panel_w: f64, panel_h: f64, work: Rect, edge: &str) -> (f64, f64) {
    let (cx, cy) = (anchor.x + anchor.w / 2.0, anchor.y + anchor.h / 2.0);
    let (mut x, mut y) = match edge {
        "left" => (anchor.x + anchor.w + GAP, cy - panel_h / 2.0),
        "right" => (anchor.x - panel_w - GAP, cy - panel_h / 2.0),
        "top" => (cx - panel_w / 2.0, anchor.y + anchor.h + GAP),
        _ => (cx - panel_w / 2.0, anchor.y - panel_h - GAP),
    };
    x = x.clamp(work.x + GAP, (work.x + work.w - panel_w - GAP).max(work.x + GAP));
    y = y.clamp(work.y + GAP, (work.y + work.h - panel_h - GAP).max(work.y + GAP));
    (x.round(), y.round())
}

fn same_page(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Open the panel on `url` beside `anchor` (CSS pixels inside `from`), or close it when it is
/// already showing that panel. Returns whether the panel is now open.
///
/// Must run from an async command: creating a window from a sync one deadlocks WebView2.
pub fn toggle(app: &AppHandle, from: &WebviewWindow, url: &str, anchor_css: Rect, width: f64, height: f64) -> Result<bool, String> {
    let url = url.trim();
    if !url_allowed(url) {
        return Err("the panel URL must be https:// (or http://localhost)".into());
    }
    let parsed = Url::parse(url).map_err(|e| format!("invalid URL: {e}"))?;
    let mut panel = PANEL.lock();
    let existing = app.get_webview_window(LABEL);

    if let Some(window) = &existing {
        if window.is_visible().unwrap_or(false) && panel.shown.as_deref().is_some_and(|s| same_page(s, url)) {
            hide_locked(app, window, &mut panel);
            return Ok(false);
        }
    }
    if let Some((at, last)) = panel.hidden_at.take() {
        if at.elapsed() < BLUR_TOGGLE_GRACE && same_page(&last, url) {
            return Ok(false);
        }
    }

    let scale = from.scale_factor().unwrap_or(1.0);
    let origin = from.inner_position().map_err(|e| e.to_string())?;
    let anchor = Rect {
        x: origin.x as f64 + anchor_css.x * scale,
        y: origin.y as f64 + anchor_css.y * scale,
        w: anchor_css.w * scale,
        h: anchor_css.h * scale,
    };
    let work = from
        .current_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let a = m.work_area();
            Rect { x: a.position.x as f64, y: a.position.y as f64, w: a.size.width as f64, h: a.size.height as f64 }
        })
        .unwrap_or(Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 });
    let edge = app.state::<AppState>().settings.read().position.clone();
    let pw = (width.clamp(320.0, 1600.0) * scale).min(work.w - 2.0 * GAP);
    let ph = (height.clamp(240.0, 1200.0) * scale).min(work.h - 2.0 * GAP);
    let (x, y) = place(anchor, pw, ph, work, &edge);

    let window = match existing {
        Some(window) => {
            if !panel.shown.as_deref().is_some_and(|s| same_page(s, url)) {
                window.navigate(parsed).map_err(|e| e.to_string())?;
            }
            window
        }
        None => build(app, parsed)?,
    };
    crate::win32::dwm_guard::trace("web panel set_size", window.hwnd().map(|h| h.0 as isize).unwrap_or(0));
    let _ = window.set_size(PhysicalSize::new(pw.round() as u32, ph.round() as u32));
    let _ = window.set_position(PhysicalPosition::new(x as i32, y as i32));
    panel.shown = Some(url.to_string());
    panel.generation += 1;
    let _ = window.show();
    let _ = window.set_focus();
    Ok(true)
}

fn build(app: &AppHandle, url: Url) -> Result<WebviewWindow, String> {
    crate::win32::dwm_guard::trace("web panel create", 0);
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url))
        .title("Herzbar web panel")
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(true)
        .shadow(true)
        .visible(false);
    // Same WebView2 environment as every other Herzbar window (shared user-data folder): different
    // browser arguments would make WebView2 refuse to create this one.
    if let Some(args) = crate::win32::window_manager::shared_browser_args(app) {
        builder = builder.additional_browser_args(&args);
    }
    let window = builder.build().map_err(|e| format!("could not create the web panel: {e}"))?;
    crate::app_icon::apply_to(&window);
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Focused(false) = event {
            // Main thread: never wait on the lock. A toggle holding it waits on this thread itself
            // (window calls are marshalled here), and that toggle decides visibility anyway.
            if let (Some(window), Some(mut panel)) = (handle.get_webview_window(LABEL), PANEL.try_lock()) {
                if window.is_visible().unwrap_or(false) {
                    hide_locked(&handle, &window, &mut panel);
                }
            }
        }
    });
    Ok(window)
}

fn hide_locked(app: &AppHandle, window: &WebviewWindow, panel: &mut Panel) {
    if let Some(shown) = panel.shown.clone() {
        panel.hidden_at = Some((Instant::now(), shown));
    }
    let _ = window.hide();
    let generation = panel.generation;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(IDLE_DESTROY).await;
        let mut panel = PANEL.lock();
        if panel.generation != generation {
            return;
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            if !window.is_visible().unwrap_or(true) {
                panel.shown = None;
                let _ = window.destroy();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1040.0 };

    #[test]
    fn bottom_dock_opens_above_the_tile() {
        let (x, y) = place(Rect { x: 900.0, y: 980.0, w: 60.0, h: 50.0 }, 400.0, 500.0, WORK, "bottom");
        assert_eq!((x, y), (730.0, 470.0));
    }

    #[test]
    fn top_dock_opens_below_and_clamps_to_the_edge() {
        let (x, y) = place(Rect { x: 1880.0, y: 5.0, w: 30.0, h: 40.0 }, 400.0, 500.0, WORK, "top");
        assert_eq!((x, y), (1510.0, 55.0));
    }

    #[test]
    fn side_docks_open_inward_even_near_a_corner() {
        assert_eq!(place(Rect { x: 5.0, y: 500.0, w: 50.0, h: 50.0 }, 400.0, 300.0, WORK, "left"), (65.0, 375.0));
        // Review F17: a left-dock tile near the top used to open along the dock, covering it.
        assert_eq!(place(Rect { x: 5.0, y: 50.0, w: 50.0, h: 50.0 }, 440.0, 640.0, WORK, "left"), (65.0, 10.0));
        assert_eq!(place(Rect { x: 1865.0, y: 500.0, w: 50.0, h: 50.0 }, 400.0, 300.0, WORK, "right"), (1455.0, 375.0));
    }

    #[test]
    fn trailing_slash_is_the_same_page() {
        assert!(same_page("https://app.todoist.com/", "https://app.todoist.com"));
        assert!(!same_page("https://a.dev/x", "https://a.dev/y"));
    }
}
