//! « Windows 11 dark » theme (Richard, 2026-12-10: « make it better with the effects of the original Windows taskbar in
//! dark, something that has to do with blurriness »): the real acrylic the Windows taskbar uses, the windows and
//! wallpaper behind the bar blurred and tinted dark, drawn by DWM (no capture, no shader: no CPU cost).
//!
//! The dock's own window is larger than the bar (magnification headroom, flyouts), so the acrylic sits on a separate
//! click-through window exactly under the bar, kept just below the dock in z-order. It uses the accent policy
//! (SetWindowCompositionAttribute, ACCENT_ENABLE_ACRYLICBLURBEHIND), which keeps blurring while the window is
//! inactive; Windows 11's DWMWA_SYSTEMBACKDROP_TYPE turns flat when its window is not the active one, and this window
//! never is. With « Transparency effects » off in Windows, it falls back to a solid dark fill, as the taskbar does.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, WebviewWindow};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, CreateWindowExW, DefWindowProcW, LWA_ALPHA, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;


/// The taskbar's dark tint, ABGR (alpha first): #1C1C1C at about 70 %.
const TINT_ACRYLIC: u32 = 0xB31C_1C1C;
/// Transparency effects off: opaque, like the taskbar then.
const TINT_SOLID: u32 = 0xFF20_2020;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    gradient: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut core::ffi::c_void,
    size: usize,
}

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_GRADIENT: u32 = 1;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

/// Windows' « Transparency effects » switch (Settings › Personalization › Colors).
fn transparency_on() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value = 1u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    ok.is_err() || value != 0
}

fn apply_accent(hwnd: HWND) {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type Swca = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(proc) = GetProcAddress(user32, windows::core::s!("SetWindowCompositionAttribute")) else { return };
        let swca: Swca = std::mem::transmute(proc);
        let (state, gradient) = if transparency_on() { (ACCENT_ENABLE_ACRYLICBLURBEHIND, TINT_ACRYLIC) } else { (ACCENT_ENABLE_GRADIENT, TINT_SOLID) };
        let mut policy = AccentPolicy { state, flags: 0, gradient, animation: 0 };
        let mut data = CompositionData { attribute: WCA_ACCENT_POLICY, data: &mut policy as *mut _ as *mut core::ffi::c_void, size: size_of::<AccentPolicy>() };
        swca(hwnd, &mut data);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{MA_NOACTIVATE, WM_MOUSEACTIVATE, WM_SETTINGCHANGE};
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Transparency effects toggled in Windows: follow it.
        WM_SETTINGCHANGE => {
            apply_accent(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// A new acrylic window (one per dock: the main one and one per extra monitor). Main thread.
fn create_window() -> Option<HWND> {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
        REGISTERED.call_once(|| {
            let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: w!("LucentBarBackdrop"), ..Default::default() };
            RegisterClassW(&class);
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("LucentBarBackdrop"),
            w!("Herzbar bar backdrop"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        crate::win32::dwm_guard::trace("acrylic create+SWCA", hwnd.0 as isize);
        let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        apply_accent(hwnd);
        Some(hwnd)
    }
}

/// What the page last asked for: the bar's rect in CSS px inside the dock's page (`css_width` wide) and its corner
/// radius (CSS px; 0 on the full-width bar). The keeper maps it to the screen, so it follows the dock when it moves.
#[derive(Clone, Copy, PartialEq)]
struct Want {
    rect: [f64; 4],
    css_width: f64,
    radius: f64,
}

/// One acrylic window per dock window (keyed by the dock's hwnd).
struct Slot {
    window: isize,
    want: Option<Want>,
    /// Last screen rect and region applied: SetWindowPos / SetWindowRgn only when they change.
    placed: Option<([i32; 4], i32)>,
}
static SLOTS: parking_lot::Mutex<Vec<(isize, Slot)>> = parking_lot::Mutex::new(Vec::new());

fn hwnd_of(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

/// Screen rect (x, y, w, h) and corner diameter in physical px for `want`, from the dock's client area.
fn screen_of(want: Want, dock: isize) -> Option<([i32; 4], i32)> {
    let (origin, scale) = super::window_manager::client_mapping(dock, want.css_width)?;
    let [x, y, w, h] = want.rect;
    // Outward to whole pixels, one more on the long edges: at a fractional scale a rounded edge could start a pixel
    // inside the bar and leave a sharp, unblurred strip along it (Richard, 2026-12-10: the timeline side « bleeds »
    // with a window behind).
    let left = (origin.x as f64 + x * scale).floor() as i32;
    let top = (origin.y as f64 + y * scale).floor() as i32 - 1;
    let right = (origin.x as f64 + (x + w) * scale).ceil() as i32;
    let bottom = (origin.y as f64 + (y + h) * scale).ceil() as i32 + 1;
    (right > left && bottom > top).then(|| ([left, top, right - left, bottom - top], (want.radius * 2.0 * scale).round() as i32))
}

/// Place the acrylic under the bar, just below its dock (both topmost): the dock's tiles draw over it, every other
/// window stays under it. Rounded like the bar when it floats.
fn place(slot: &mut Slot, dock: isize, at: ([i32; 4], i32)) {
    use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    let hwnd = hwnd_of(slot.window);
    let ([x, y, w, h], diameter) = at;
    unsafe {
        if slot.placed.map(|p| (p.0[2], p.0[3], p.1)) != Some((w, h, diameter)) {
            let region = if diameter > 0 { Some(CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter)) } else { None };
            // The system owns the region once set.
            crate::win32::dwm_guard::trace("acrylic SetWindowRgn", hwnd.0 as isize);
            let _ = SetWindowRgn(hwnd, region, true);
        }
        crate::win32::dwm_guard::trace("acrylic SetWindowPos", hwnd.0 as isize);
        let _ = SetWindowPos(hwnd, Some(hwnd_of(dock)), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    slot.placed = Some(at);
}

fn hide(slot: &mut Slot) {
    unsafe {
        let _ = ShowWindow(hwnd_of(slot.window), SW_HIDE);
    }
    slot.placed = None;
}

/// Something may have moved the bars or the windows around them: the keeper follows at its fast pace again.
static WAKE: (parking_lot::Mutex<bool>, parking_lot::Condvar) = (parking_lot::Mutex::new(false), parking_lot::Condvar::new());

pub fn wake() {
    *WAKE.0.lock() = true;
    WAKE.1.notify_one();
}

const FAST: Duration = Duration::from_millis(100);
/// Nothing was due for `CALM_AFTER`.
const CALM: Duration = Duration::from_millis(300);
const CALM_AFTER: Duration = Duration::from_secs(5);
/// No bar wants acrylic (another theme, every bar slid away): `set` wakes the keeper, this is only a fallback.
const UNUSED: Duration = Duration::from_secs(10);
const AWAY: Duration = Duration::from_secs(2);

/// Follows each dock up to ten times a second (a few window queries, no drawing): moves with it, hides with it
/// (fullscreen app, auto-hide, Mode Clear, a monitor gone), goes back under it when another topmost window came
/// between them. Slower while nothing happens (see `wake`).
fn start_keeper(app: &AppHandle) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let app = app.clone();
    STARTED.call_once(move || {
        let mut busy_until = Instant::now() + CALM_AFTER;
        let _ = std::thread::Builder::new().name("lucent-backdrop".into()).spawn(move || loop {
            if super::window_manager::nobody_here() {
                super::presence::pause(FAST, AWAY);
                busy_until = Instant::now() + CALM_AFTER;
            } else if Instant::now() < busy_until {
                std::thread::sleep(FAST);
            } else {
                let wanted = SLOTS.lock().iter().any(|(_, slot)| slot.want.is_some());
                let mut woken = WAKE.0.lock();
                if !*woken {
                    let _ = WAKE.1.wait_for(&mut woken, if wanted { CALM } else { UNUSED });
                }
                if std::mem::take(&mut *woken) {
                    busy_until = Instant::now() + CALM_AFTER;
                }
            }
            // Read-only queries here; moving or hiding a window happens on the main thread that owns it (a
            // cross-thread SetWindowPos waits for that thread, which may itself be waiting for this lock).
            // While DWM is fragile (after a resume, unlock or dwm restart) the acrylic is only ever hidden, never
            // moved or re-stacked: those SetWindowPos calls repeated every ~2 s there (dwm-trace.log, build 110).
            let quiet = super::dwm_guard::quiet();
            let due = |dock: isize, slot: &Slot| needs_update(dock, slot) && (!quiet || target(dock, slot).is_none() || stranded(dock, slot));
            // The bar has no acrylic under it though it wants one (held back while DWM is fragile): the page fills
            // it with a plain dark surface meanwhile.
            let held = SLOTS.lock().iter().any(|(dock, slot)| target(*dock, slot).is_some() && !unsafe { IsWindowVisible(hwnd_of(slot.window)).as_bool() });
            if HELD.swap(held, std::sync::atomic::Ordering::Relaxed) != held {
                let _ = app.emit("backdrop:held", held);
            }
            let any_due = SLOTS.lock().iter().any(|(dock, slot)| due(*dock, slot));
            if any_due {
                busy_until = Instant::now() + CALM_AFTER;
                let _ = app.run_on_main_thread(move || {
                    let quiet = super::dwm_guard::quiet();
                    for (dock, slot) in SLOTS.lock().iter_mut() {
                        if !needs_update(*dock, slot) {
                            continue;
                        }
                        if !quiet || target(*dock, slot).is_none() {
                            update(*dock, slot);
                        } else if stranded(*dock, slot) {
                            // The dock moved (monitors changed right after an unlock) and the acrylic may not follow
                            // yet: hidden, not left as a dark strip across the screen where the bar used to be
                            // (Richard, 2026-12-16).
                            hide(slot);
                        }
                    }
                });
            }
        });
    });
}

static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For a page that loads while the acrylic is already held back.
pub fn held() -> bool {
    HELD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Showing, but no longer where the bar is.
fn stranded(dock: isize, slot: &Slot) -> bool {
    let visible = unsafe { IsWindowVisible(hwnd_of(slot.window)).as_bool() };
    visible && matches!(target(dock, slot), Some(at) if slot.placed != Some(at))
}

/// What `slot` should be now: hidden (`None`) or at this screen rect.
fn target(dock: isize, slot: &Slot) -> Option<([i32; 4], i32)> {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    let want = slot.want?;
    let shown = unsafe { IsWindowVisible(hwnd_of(dock)).as_bool() && !IsIconic(hwnd_of(dock)).as_bool() };
    if shown { screen_of(want, dock) } else { None }
}

fn needs_update(dock: isize, slot: &Slot) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GetWindow, IsWindowVisible};
    let visible = unsafe { IsWindowVisible(hwnd_of(slot.window)).as_bool() };
    match target(dock, slot) {
        None => visible,
        Some(at) => {
            let stacked = unsafe { GetWindow(hwnd_of(slot.window), GW_HWNDPREV) }.ok().map(|w| w.0) == Some(hwnd_of(dock).0);
            !visible || !stacked || slot.placed != Some(at)
        }
    }
}

/// Main thread.
fn update(dock: isize, slot: &mut Slot) {
    match target(dock, slot) {
        Some(at) => place(slot, dock, at),
        None => hide(slot),
    }
}

/// Show the acrylic under `dock`'s bar (`rect` in CSS px inside a page `css_width` wide, corner `radius` in CSS px),
/// or hide it (`None`: another theme, the bar slid away or a fullscreen app). Main thread (windows are created there).
pub fn set(app: &AppHandle, dock: &WebviewWindow, rect: Option<[f64; 4]>, css_width: f64, radius: f64) {
    let Ok(dock) = dock.hwnd().map(|h| h.0 as isize) else { return };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = handle;
        let mut slots = SLOTS.lock();
        let want = rect.filter(|r| r[2] > 0.0 && r[3] > 0.0).map(|r| Want { rect: r, css_width, radius: radius.max(0.0) });
        let index = match slots.iter().position(|(d, _)| *d == dock) {
            Some(i) => i,
            None if want.is_some() => {
                let Some(window) = create_window() else { return };
                start_keeper(&app);
                slots.push((dock, Slot { window: window.0 as isize, want: None, placed: None }));
                slots.len() - 1
            }
            None => return,
        };
        let slot = &mut slots[index].1;
        slot.want = want;
        update(dock, slot);
        wake();
    });
}
