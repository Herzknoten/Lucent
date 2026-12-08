//! « Web panel »: one of the user's own web apps (a dashboard, Todoist, a console, a PWA) in a
//! frameless window that pops out of the dock next to the widget that opened it.
//!
//! * One window, label `web-panel`, reused across panels (it navigates when another panel opens):
//!   a WebView2 renderer costs tens of MB, so there is never more than one.
//! * It hides when it loses focus, like the dock's own flyouts, and is destroyed after
//!   `IDLE_DESTROY` hidden so it does not hold memory all day. Cookies stay in the WebView2
//!   profile, so sign-ins (SSO, Cloudflare Access, …) survive both.
//! * The page is remote content: no capability lists this label, so it gets no Tauri IPC.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::providers::stack::url_allowed;

pub const LABEL: &str = "web-panel";
const IDLE_DESTROY: Duration = Duration::from_secs(15 * 60);
/// A click on the dock tile first blurs (hides) the panel, then arrives as a toggle: a toggle this
/// soon after a blur-hide means "close", not "open again".
const BLUR_TOGGLE_GRACE: Duration = Duration::from_millis(400);
const GAP: f64 = 10.0;

static HIDDEN_AT: Lazy<Mutex<Option<(Instant, String)>>> = Lazy::new(|| Mutex::new(None));
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Where the panel goes (physical pixels): beside the anchor, on the side facing the middle of
/// the work area (above a bottom dock, below a top one, beside a vertical one), kept on screen.
pub fn place(anchor: Rect, panel_w: f64, panel_h: f64, work: Rect) -> (f64, f64) {
    let (cx, cy) = (anchor.x + anchor.w / 2.0, anchor.y + anchor.h / 2.0);
    let vertical_dock = anchor.h > anchor.w * 1.5 || (anchor.x - work.x < work.w * 0.15) || (work.x + work.w - (anchor.x + anchor.w) < work.w * 0.15);
    let (mut x, mut y) = if vertical_dock && (cy > work.y + work.h * 0.15 && cy < work.y + work.h * 0.85) {
        let x = if cx < work.x + work.w / 2.0 { anchor.x + anchor.w + GAP } else { anchor.x - panel_w - GAP };
        (x, cy - panel_h / 2.0)
    } else {
        let y = if cy > work.y + work.h / 2.0 { anchor.y - panel_h - GAP } else { anchor.y + anchor.h + GAP };
        (cx - panel_w / 2.0, y)
    };
    x = x.clamp(work.x + GAP, (work.x + work.w - panel_w - GAP).max(work.x + GAP));
    y = y.clamp(work.y + GAP, (work.y + work.h - panel_h - GAP).max(work.y + GAP));
    (x.round(), y.round())
}

fn same_page(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Open the panel on `url` beside `anchor` (CSS pixels inside `from`), or close it when it is
/// already showing that page. Returns whether the panel is now open.
///
/// Must run from an async command: creating a window from a sync one deadlocks WebView2.
pub fn toggle(app: &AppHandle, from: &WebviewWindow, url: &str, anchor_css: Rect, width: f64, height: f64) -> Result<bool, String> {
    let url = url.trim();
    if !url_allowed(url) {
        return Err("the panel URL must be https:// (or localhost)".into());
    }
    let parsed = Url::parse(url).map_err(|e| format!("invalid URL: {e}"))?;
    let existing = app.get_webview_window(LABEL);

    if let Some(window) = &existing {
        let visible = window.is_visible().unwrap_or(false);
        let current = window.url().map(|u| u.to_string()).unwrap_or_default();
        if visible && same_page(&current, url) {
            hide(app, window);
            return Ok(false);
        }
    }
    if let Some((at, last)) = HIDDEN_AT.lock().take() {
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
    let (pw, ph) = ((width.clamp(320.0, 1600.0) * scale).min(work.w - 2.0 * GAP), (height.clamp(240.0, 1200.0) * scale).min(work.h - 2.0 * GAP));
    let (x, y) = place(anchor, pw, ph, work);

    let window = match existing {
        Some(window) => {
            let current = window.url().map(|u| u.to_string()).unwrap_or_default();
            if !same_page(&current, url) {
                window.navigate(parsed).map_err(|e| e.to_string())?;
            }
            window
        }
        None => build(app, parsed)?,
    };
    let _ = window.set_size(PhysicalSize::new(pw.round() as u32, ph.round() as u32));
    let _ = window.set_position(PhysicalPosition::new(x as i32, y as i32));
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let _ = window.show();
    let _ = window.set_focus();
    Ok(true)
}

fn build(app: &AppHandle, url: Url) -> Result<WebviewWindow, String> {
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url))
        .title("Lucent web panel")
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(true)
        .shadow(true)
        .visible(false)
        .build()
        .map_err(|e| format!("could not create the web panel: {e}"))?;
    crate::app_icon::apply_to(&window);
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Focused(false) = event {
            if let Some(window) = handle.get_webview_window(LABEL) {
                hide(&handle, &window);
            }
        }
    });
    Ok(window)
}

fn hide(app: &AppHandle, window: &WebviewWindow) {
    let url = window.url().map(|u| u.to_string()).unwrap_or_default();
    *HIDDEN_AT.lock() = Some((Instant::now(), url));
    let _ = window.hide();
    let generation = GENERATION.load(Ordering::SeqCst);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(IDLE_DESTROY).await;
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            if !window.is_visible().unwrap_or(true) {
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
        let (x, y) = place(Rect { x: 900.0, y: 980.0, w: 60.0, h: 50.0 }, 400.0, 500.0, WORK);
        assert_eq!((x, y), (730.0, 470.0));
    }

    #[test]
    fn top_dock_opens_below_and_clamps_to_the_edge() {
        let (x, y) = place(Rect { x: 1880.0, y: 5.0, w: 30.0, h: 40.0 }, 400.0, 500.0, WORK);
        assert_eq!((x, y), (1510.0, 55.0));
    }

    #[test]
    fn left_dock_opens_to_the_right() {
        let (x, y) = place(Rect { x: 5.0, y: 500.0, w: 50.0, h: 50.0 }, 400.0, 300.0, WORK);
        assert_eq!((x, y), (65.0, 375.0));
    }

    #[test]
    fn trailing_slash_is_the_same_page() {
        assert!(same_page("https://app.todoist.com/", "https://app.todoist.com"));
        assert!(!same_page("https://a.dev/x", "https://a.dev/y"));
    }
}
