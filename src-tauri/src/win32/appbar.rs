//! « Réserver l'espace » (`windowOverlap: "reserve"`): the dock's band at its screen edge is taken off the work area
//! (`rcWork`) through shell appbars, so maximized and snapped windows stop above the dock instead of going under it.
//!
//! Safety, as for the taskbar (see taskbar.rs):
//! * A band is the bar plus its offset (`window_manager::reserved_thickness`, at most 120 logical px), never the
//!   dock window's popover space, and only while the dock stays on screen (no auto-hide).
//! * Every appbar is removed by `release_all`, called from `taskbar::restore` (every exit path, the emergency hotkey,
//!   session end, panics). It is lock-free: the registered windows sit in atomics.
//! * Their handles are mirrored to `%APPDATA%\lucent\appbars.json`; the guardian removes them after a hard kill
//!   (Explorer keeps a dead appbar's band otherwise), and so does the next launch.
//!
//! One appbar per docked monitor, each a 1x1 click-through window owned by the sentinel thread (an appbar needs a
//! window whose thread pumps messages for the shell's ABN_POSCHANGED). Other threads only post the wanted bands.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, LWA_ALPHA, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, WM_APP, WM_CLOSE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::window_manager::{DockEdge, MonitorRect};

/// The shell's notifications for our appbars (ABN_*), as `uCallbackMessage`.
const WM_APPBAR_NOTIFY: u32 = WM_APP + 0x31;
/// Monitors with a reserved band, at most.
const MAX_BANDS: usize = 8;

/// The band one docked monitor reserves, physical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub monitor: RECT,
    /// ABE_BOTTOM / ABE_TOP / ABE_LEFT / ABE_RIGHT.
    pub edge: u32,
    pub thickness: i32,
}

impl Band {
    /// `logical` px at `edge` of `monitor`, scaled to its DPI.
    pub fn new(monitor: MonitorRect, edge: DockEdge, logical: f64, scale: f64) -> Band {
        let monitor = RECT { left: monitor.x, top: monitor.y, right: monitor.x + monitor.width as i32, bottom: monitor.y + monitor.height as i32 };
        let edge = match edge {
            DockEdge::Bottom => ABE_BOTTOM,
            DockEdge::Top => ABE_TOP,
            DockEdge::Left => ABE_LEFT,
            DockEdge::Right => ABE_RIGHT,
        };
        Band { monitor, edge, thickness: (logical * scale).round().max(0.0) as i32 }
    }

    /// What we ask the shell for: the band flush with the monitor's edge.
    fn proposed(&self) -> RECT {
        let (m, t) = (self.monitor, self.thickness);
        match self.edge {
            ABE_BOTTOM => RECT { top: m.bottom - t, ..m },
            ABE_TOP => RECT { bottom: m.top + t, ..m },
            ABE_LEFT => RECT { right: m.left + t, ..m },
            _ => RECT { left: m.right - t, ..m },
        }
    }
}

/// The rect to set once ABM_QUERYPOS moved the proposed band clear of other appbars on that edge (`allowed`, a visible
/// Windows taskbar): still measured from the monitor's own edge, where the dock sits, so windows stop at the dock and not
/// one dock height above the taskbar. A taskbar as thick as the dock, or thicker, leaves nothing to reserve (empty band).
///
/// `unkept`: that taskbar hides itself, so Windows keeps no window above it. The band is then never empty but one pixel at
/// least, as the area ends where the band begins. Only a fallback: `taskbar::hide_once_away` lets the taskbar slide out of
/// the band first. (Richard's vertical monitor, 2026-12-28: a hidden taskbar still in its place, as thick as the dock, and
/// nothing reserved. That its place is what Windows counted is read from the log line below, not known.)
pub fn band_rect(band: &Band, allowed: RECT, unkept: bool) -> RECT {
    let (m, t, least) = (band.monitor, band.thickness, i32::from(unkept && band.thickness > 0));
    match band.edge {
        ABE_BOTTOM => RECT { top: (m.bottom - t).min(allowed.bottom - least), ..allowed },
        ABE_TOP => RECT { bottom: (m.top + t).max(allowed.top + least), ..allowed },
        ABE_LEFT => RECT { right: (m.left + t).max(allowed.left + least), ..allowed },
        _ => RECT { left: (m.right - t).min(allowed.right - least), ..allowed },
    }
}

/// Bands wanted by the last layout (any thread writes, the sentinel thread applies).
static DESIRED: Lazy<Mutex<Vec<Band>>> = Lazy::new(|| Mutex::new(Vec::new()));
/// Window of each slot whose appbar the shell knows, 0 = none. Atomics so `release_all` never waits on a lock.
static REGISTERED: [AtomicIsize; MAX_BANDS] = [const { AtomicIsize::new(0) }; MAX_BANDS];
static CLASS_READY: AtomicBool = AtomicBool::new(false);
/// Slots (one bit each) whose band Windows dropped: `sync` registers them anew.
static LOST: AtomicU32 = AtomicU32::new(0);
/// `sync` is at work: a band between its removal and its return is neither missing nor back.
static SYNCING: AtomicBool = AtomicBool::new(false);

/// Slots whose band was set and logged; `check` writes once that the work area shows it.
static UNCONFIRMED: AtomicU32 = AtomicU32::new(0);

/// Windows keep going under the dock on this screen: its work area reaches into the band.
fn reaches_into(band: &Band, work: RECT) -> bool {
    let (m, t) = (band.monitor, band.thickness);
    match band.edge {
        ABE_BOTTOM => work.bottom > m.bottom - t,
        ABE_TOP => work.top < m.top + t,
        ABE_LEFT => work.left < m.left + t,
        _ => work.right > m.right - t,
    }
}

/// When a dropped band is asked for again: once it has been missing for a moment (Windows sets work areas a little after
/// the screens), then less and less often, and no more after the last try until something changes.
#[derive(Default)]
struct Missing {
    bands: Vec<Band>,
    since: Option<Instant>,
    tries: usize,
}

const RETRY_AFTER: [Duration; 4] = [Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(120)];

impl Missing {
    fn step(&mut self, missing: &[Band], now: Instant) -> bool {
        if self.bands != missing {
            *self = Missing { bands: missing.to_vec(), since: Some(now), tries: 0 };
        }
        let (false, Some(since), Some(wait)) = (missing.is_empty(), self.since, RETRY_AFTER.get(self.tries)) else { return false };
        if now.duration_since(since) < *wait {
            return false;
        }
        self.since = Some(now);
        self.tries += 1;
        true
    }
}

static MISSING: Lazy<Mutex<Missing>> = Lazy::new(|| Mutex::new(Missing::default()));

/// A screen that goes and comes back (a dock unplugged for a moment, Richard's vertical monitor, 2026-12-25) returns with
/// its whole area free: Windows forgot the band, while the appbar still counts as registered and nothing here had changed.
/// Compares each band with the screen's real work area. Called about twice a second (window_manager's housekeeping).
pub fn check() {
    let busy = || SYNCING.load(Ordering::SeqCst) || LOST.load(Ordering::SeqCst) != 0 || super::taskbar::quitting() || super::taskbar::sliding();
    if busy() {
        return;
    }
    let (bits, missing) = missing_bands();
    // It began meanwhile: what was read may be half of its work.
    if busy() {
        return;
    }
    let fresh = UNCONFIRMED.load(Ordering::SeqCst) & !bits;
    if fresh != 0 {
        UNCONFIRMED.fetch_and(!fresh, Ordering::SeqCst);
        for band in DESIRED.lock().iter().enumerate().filter(|(i, _)| fresh & (1 << i) != 0).map(|(_, b)| b) {
            super::exit_log(&format!("reserved space in place on the screen at {},{}", band.monitor.left, band.monitor.top));
        }
    }
    let mut state = MISSING.lock();
    if state.step(&missing, Instant::now()) {
        for b in &missing {
            super::exit_log(&format!("reserved space missing on the screen at {},{}: asking for it again (try {})", b.monitor.left, b.monitor.top, state.tries));
        }
        // A hidden taskbar in the way is let out of it first, twice at most (it shows for a moment); the bands follow.
        if state.tries <= 2 && super::taskbar::slide_away_again() {
            return;
        }
        LOST.fetch_or(bits, Ordering::SeqCst);
        super::sentinel::post_appbar_sync();
    }
}

/// The Windows taskbars are out of the way (`taskbar::hide_once_away`): set the bands, anew where one is missing.
pub fn taskbars_settled() {
    if !super::taskbar::quitting() {
        LOST.fetch_or(missing_bands().0, Ordering::SeqCst);
        super::sentinel::post_appbar_sync();
    }
}

/// Slots (as bits) and bands that are registered while their screen's work area does not show it.
fn missing_bands() -> (u32, Vec<Band>) {
    let desired = DESIRED.lock().clone();
    let mut bits = 0u32;
    let mut missing = Vec::new();
    for (i, band) in desired.iter().enumerate() {
        // Not registered: given back on purpose, or about to be registered.
        if REGISTERED[i].load(Ordering::SeqCst) != 0 && work_area(band.monitor).is_some_and(|work| reaches_into(band, work)) {
            bits |= 1 << i;
            missing.push(*band);
        }
    }
    (bits, missing)
}

/// The work area of the screen that is exactly `monitor`; None while there is no such screen.
fn work_area(monitor: RECT) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect};
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let found = unsafe { GetMonitorInfoW(MonitorFromRect(&monitor, MONITOR_DEFAULTTONULL), &mut info) }.as_bool();
    (found && info.rcMonitor == monitor).then_some(info.rcWork)
}

/// Sentinel-thread state: each slot's window and the rect last set for it.
struct Slot {
    hwnd: HWND,
    applied: Option<RECT>,
}

thread_local! {
    static SLOTS: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
}

/// Ask for these bands (none = give the whole screen back). Applied on the sentinel thread.
pub fn set_bands(bands: Vec<Band>) {
    let bands = if super::taskbar::quitting() { Vec::new() } else { bands.into_iter().take(MAX_BANDS).collect() };
    {
        let mut desired = DESIRED.lock();
        // Registered too: after an exit that was called off (an update whose installer never started) the same bands are
        // wanted, but `release_all` has given them back.
        if *desired == bands && REGISTERED.iter().take(bands.len()).all(|r| r.load(Ordering::SeqCst) != 0) {
            return;
        }
        *desired = bands;
    }
    super::sentinel::post_appbar_sync();
}

/// Explorer restarted: it forgot every appbar. Register them again.
pub fn explorer_restarted() {
    for slot in &REGISTERED {
        slot.store(0, Ordering::SeqCst);
    }
    super::sentinel::post_appbar_sync();
}

fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

fn remove(hwnd: isize) {
    let mut abd = appbar_data(HWND(hwnd as *mut core::ffi::c_void));
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

/// Give the whole screen back now (every exit path, via `taskbar::restore`). Lock-free and idempotent.
pub fn release_all() {
    let mut any = false;
    for slot in &REGISTERED {
        let hwnd = slot.swap(0, Ordering::SeqCst);
        if hwnd != 0 {
            remove(hwnd);
            any = true;
        }
    }
    if any {
        clear_persisted();
    }
}

/// Guardian / next launch: remove the appbars a killed Herzbar left behind.
pub fn repair_from_persisted() {
    let Some(path) = state_file() else { return };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    for hwnd in serde_json::from_str::<Vec<isize>>(&text).unwrap_or_default() {
        remove(hwnd);
    }
    let _ = std::fs::remove_file(path);
}

fn state_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join(crate::storage::db::APP_DIR).join("appbars.json"))
}

fn persist() {
    let live: Vec<isize> = REGISTERED.iter().map(|s| s.load(Ordering::SeqCst)).filter(|h| *h != 0).collect();
    if live.is_empty() {
        return clear_persisted();
    }
    if let (Some(path), Ok(json)) = (state_file(), serde_json::to_string(&live)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

fn clear_persisted() {
    if let Some(path) = state_file() {
        let _ = std::fs::remove_file(path);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Another appbar (the Windows taskbar) moved: check ours on the next turn of the loop, never from inside a
        // shell call that is dispatching this message to us.
        WM_APPBAR_NOTIFY => {
            if wparam.0 as u32 == ABN_POSCHANGED {
                super::sentinel::post_appbar_sync();
            }
            LRESULT(0)
        }
        // A graceful `taskkill` closes every window: the sentinel quits the app, this one just stays until then.
        WM_CLOSE => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// A 1x1, fully transparent, click-through window that is never activated: the shell's handle for one appbar.
fn create_window() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = w!("LucentAppBarWindow");
        if !CLASS_READY.swap(true, Ordering::SeqCst) {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            class,
            w!("lucent appbar"),
            WS_POPUP,
            -32000,
            -32000,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        crate::win32::dwm_guard::trace("appbar create", hwnd.0 as isize);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Some(hwnd)
    }
}

/// Sentinel thread only: register / move / remove appbars until they match the wanted bands. Each rect is set only when
/// it changes (every ABM_SETPOS makes Windows resize all maximized windows), so a re-check is cheap and loop-free.
pub(crate) fn sync() {
    // Everything is being given back (`release_all`), on another thread. Or the taskbars are still sliding out of the
    // bands' place: `taskbars_settled` asks again when they have.
    if super::taskbar::quitting() || super::taskbar::sliding() {
        return;
    }
    SYNCING.store(true, Ordering::SeqCst);
    sync_bands();
    SYNCING.store(false, Ordering::SeqCst);
}

/// What the shell made of a new band, or of one that something was in the way of. Not the same line twice in a row.
fn log_band(band: &Band, allowed: RECT, asked: RECT, given: RECT) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let side = |r: RECT| format!("{},{},{},{}", r.left, r.top, r.right, r.bottom);
    let bars: Vec<String> = super::taskbar::rects().into_iter().map(side).collect();
    let work = work_area(band.monitor).map_or("none".into(), side);
    let line = format!(
        "reserved space on the screen at {},{}: wanted {}, free {}, asked {}, given {}, work area {}, taskbars {}",
        band.monitor.left,
        band.monitor.top,
        side(band.proposed()),
        side(allowed),
        side(asked),
        side(given),
        work,
        bars.join(" | ")
    );
    let mut last = LAST.lock();
    if *last != line {
        super::exit_log(&line);
        *last = line;
    }
}

fn sync_bands() {
    let desired = DESIRED.lock().clone();
    let lost = LOST.swap(0, Ordering::SeqCst);
    let mut changed = false;
    let icons = std::cell::OnceCell::new();
    SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        while slots.len() < desired.len() {
            let Some(hwnd) = create_window() else { break };
            slots.push(Slot { hwnd, applied: None });
        }
        for (i, slot) in slots.iter_mut().enumerate() {
            let Some(band) = desired.get(i) else {
                let hwnd = REGISTERED[i].swap(0, Ordering::SeqCst);
                if hwnd != 0 {
                    icons.get_or_init(super::desktop_icons::snapshot);
                    remove(hwnd);
                    changed = true;
                }
                slot.applied = None;
                continue;
            };
            if lost & (1 << i) != 0 {
                // Setting the same rect again changes nothing for the shell: the appbar starts over.
                // The icons first: that can take a while, and `release_all` must find the appbar until it is removed.
                icons.get_or_init(super::desktop_icons::snapshot);
                let hwnd = REGISTERED[i].swap(0, Ordering::SeqCst);
                if hwnd != 0 {
                    remove(hwnd);
                }
            }
            if super::taskbar::quitting() {
                break;
            }
            let mut abd = appbar_data(slot.hwnd);
            let mut first = false;
            if REGISTERED[i].load(Ordering::SeqCst) == 0 {
                abd.uCallbackMessage = WM_APPBAR_NOTIFY;
                unsafe {
                    SHAppBarMessage(ABM_NEW, &mut abd);
                }
                REGISTERED[i].store(slot.hwnd.0 as isize, Ordering::SeqCst);
                slot.applied = None;
                first = true;
                // Quit in between: `release_all` may have passed this slot already.
                if super::taskbar::quitting() {
                    let hwnd = REGISTERED[i].swap(0, Ordering::SeqCst);
                    if hwnd != 0 {
                        remove(hwnd);
                    }
                    break;
                }
            }
            abd.uEdge = band.edge;
            abd.rc = band.proposed();
            unsafe {
                SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            }
            let allowed = abd.rc;
            // Only asked for when something is in the way.
            let unkept = allowed != band.proposed() && super::taskbar::hides_itself();
            let rect = band_rect(band, allowed, unkept);
            // A whole band stays: one pixel less would only resize every maximized window.
            if slot.applied == Some(rect) || (unkept && slot.applied == Some(band.proposed())) {
                continue;
            }
            icons.get_or_init(super::desktop_icons::snapshot);
            abd.rc = rect;
            unsafe {
                SHAppBarMessage(ABM_SETPOS, &mut abd);
                // Kept on its band's monitor: the shell may look up an appbar's monitor from its window.
                crate::win32::dwm_guard::trace("appbar SetWindowPos", slot.hwnd.0 as isize);
                let _ = SetWindowPos(slot.hwnd, None, rect.left, rect.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            slot.applied = Some(rect);
            changed = true;
            if first || allowed != band.proposed() {
                log_band(band, allowed, rect, abd.rc);
                UNCONFIRMED.fetch_or(1 << i, Ordering::SeqCst);
            }
        }
    });
    if changed {
        persist();
        // A smaller work area re-flows the desktop icons (« mes raccourcis se mélangent »): put them back.
        if let Some(Some(icons)) = icons.into_inner() {
            let _ = std::thread::Builder::new().name("lucent-icons-settle".into()).spawn(move || icons.settle(&[250, 800, 2000]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QHD: MonitorRect = MonitorRect { x: 0, y: 0, width: 2560, height: 1440 };

    #[test]
    fn a_band_is_measured_from_the_monitor_edge_at_its_dpi() {
        let b = Band::new(QHD, DockEdge::Bottom, 58.0, 1.0);
        assert_eq!(b.proposed(), RECT { left: 0, top: 1382, right: 2560, bottom: 1440 });
        let second = MonitorRect { x: -2560, y: 0, width: 2560, height: 1440 };
        let t = Band::new(second, DockEdge::Top, 58.0, 1.5);
        assert_eq!(t.proposed(), RECT { left: -2560, top: 0, right: 0, bottom: 87 });
        let l = Band::new(QHD, DockEdge::Left, 70.0, 1.0);
        assert_eq!(l.proposed(), RECT { left: 0, top: 0, right: 70, bottom: 1440 });
    }

    #[test]
    fn a_band_windows_dropped_is_noticed() {
        // Read on the XPS, 2026-12-25: 72 px reserved on the vertical monitor, its work area the whole screen.
        let vertical = Band::new(MonitorRect { x: 3440, y: -884, width: 2160, height: 3840 }, DockEdge::Bottom, 48.0, 1.5);
        assert_eq!(vertical.proposed().top, 2884);
        assert!(reaches_into(&vertical, vertical.monitor));
        assert!(!reaches_into(&vertical, RECT { bottom: 2884, ..vertical.monitor }));
        // A taller taskbar above the band leaves more free than asked.
        assert!(!reaches_into(&vertical, RECT { bottom: 2860, ..vertical.monitor }));
        for (edge, work) in [
            (DockEdge::Top, RECT { left: 0, top: 58, right: 2560, bottom: 1440 }),
            (DockEdge::Left, RECT { left: 58, top: 0, right: 2560, bottom: 1440 }),
            (DockEdge::Right, RECT { left: 0, top: 0, right: 2502, bottom: 1440 }),
        ] {
            let band = Band::new(QHD, edge, 58.0, 1.0);
            assert!(!reaches_into(&band, work));
            assert!(reaches_into(&band, band.monitor));
        }
    }

    #[test]
    fn a_dropped_band_is_asked_for_again_but_not_forever() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let band = Band::new(QHD, DockEdge::Bottom, 58.0, 1.0);
        let mut m = Missing::default();
        assert!(!m.step(&[band], at(0)), "Windows may still be setting the work areas");
        assert!(m.step(&[band], at(3)));
        assert!(!m.step(&[band], at(4)));
        assert!(m.step(&[band], at(13)));
        assert!(m.step(&[band], at(43)));
        assert!(m.step(&[band], at(163)));
        assert!(!m.step(&[band], at(9999)), "given up");
        // Back in place, then dropped again: starts over.
        assert!(!m.step(&[], at(10_000)));
        assert!(!m.step(&[band], at(10_001)));
        assert!(m.step(&[band], at(10_004)));
    }

    #[test]
    fn alone_on_its_edge_the_band_is_what_was_proposed() {
        let b = Band::new(QHD, DockEdge::Bottom, 58.0, 1.0);
        assert_eq!(band_rect(&b, b.proposed(), true), b.proposed());
        let r = Band::new(QHD, DockEdge::Right, 70.0, 1.0);
        assert_eq!(band_rect(&r, r.proposed(), true), RECT { left: 2490, top: 0, right: 2560, bottom: 1440 });
    }

    #[test]
    fn a_visible_taskbar_below_shrinks_the_band_to_the_part_above_it() {
        let b = Band::new(QHD, DockEdge::Bottom, 58.0, 1.0);
        // The shell lifted the proposed band above a 48 px taskbar.
        let allowed = RECT { left: 0, top: 1334, right: 2560, bottom: 1392 };
        assert_eq!(band_rect(&b, allowed, false), RECT { left: 0, top: 1382, right: 2560, bottom: 1392 }, "windows stop at the dock's top");
        // A taskbar thicker than the dock already keeps windows above it: nothing left to reserve.
        let tall = RECT { left: 0, top: 1310, right: 2560, bottom: 1368 };
        let rect = band_rect(&b, tall, false);
        assert_eq!(rect.bottom - rect.top, 0);
    }

    #[test]
    fn a_hidden_taskbar_as_thick_as_the_dock_leaves_the_space_reserved() {
        // Read on the XPS, 2026-12-28: the second screen's hidden taskbar still at 3440,2884,5600,2956, the dock's own band.
        let vertical = Band::new(MonitorRect { x: 3440, y: -884, width: 2160, height: 3840 }, DockEdge::Bottom, 48.0, 1.5);
        let lifted = RECT { left: 3440, top: 2812, right: 5600, bottom: 2884 };
        assert_eq!(band_rect(&vertical, lifted, true), RECT { left: 3440, top: 2883, right: 5600, bottom: 2884 });
        assert!(!reaches_into(&vertical, RECT { bottom: 2883, ..vertical.monitor }));
        // The other edges, each with a taskbar of the dock's own thickness.
        for (edge, free, rect) in [
            (DockEdge::Top, RECT { left: 0, top: 58, right: 2560, bottom: 116 }, RECT { left: 0, top: 58, right: 2560, bottom: 59 }),
            (DockEdge::Left, RECT { left: 58, top: 0, right: 116, bottom: 1440 }, RECT { left: 58, top: 0, right: 59, bottom: 1440 }),
            (DockEdge::Right, RECT { left: 2444, top: 0, right: 2502, bottom: 1440 }, RECT { left: 2501, top: 0, right: 2502, bottom: 1440 }),
        ] {
            assert_eq!(band_rect(&Band::new(QHD, edge, 58.0, 1.0), free, true), rect);
        }
    }
}
