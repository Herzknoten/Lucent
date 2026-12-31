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
    use windows::Win32::Graphics::Gdi::{BLACKNESS, GetClipBox, HDC, InvalidateRect, PatBlt};
    use windows::Win32::UI::WindowsAndMessaging::{
        MA_NOACTIVATE, SC_MINIMIZE, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCACTIVATE, WM_NCPAINT, WM_SETTINGCHANGE, WM_SYSCOMMAND,
    };
    // Undocumented: the caption and the frame, asked for by themselves.
    const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
    const WM_NCUAHDRAWFRAME: u32 = 0x00AF;
    match msg {
        // Minimized for a moment (something did that during a game), Windows drew its classic stub into this window, a
        // white label with the title, and it stayed on the bar (build 254, Richard). There is no frame to draw here.
        WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => LRESULT(0),
        WM_NCACTIVATE => LRESULT(1),
        WM_SYSCOMMAND if wp.0 as u32 & 0xFFF0 == SC_MINIMIZE => LRESULT(0),
        // Empty pixels are what lets the acrylic through: anything drawn here is wiped.
        WM_ERASEBKGND => unsafe {
            let dc = HDC(wp.0 as *mut core::ffi::c_void);
            let mut r = Default::default();
            GetClipBox(dc, &mut r);
            let _ = PatBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, BLACKNESS);
            LRESULT(1)
        },
        WM_DISPLAYCHANGE => unsafe {
            let _ = InvalidateRect(Some(hwnd), None, true);
            DefWindowProcW(hwnd, msg, wp, lp)
        },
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
            w!(""),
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

/// What the page last asked for: the bar's rect in CSS px inside the dock's page (`css_width` wide), or one per island,
/// and its corner radius (CSS px; 0 on the full-width bar). The keeper maps it to the screen, so it follows the dock
/// when it moves.
#[derive(Clone, PartialEq)]
struct Want {
    rects: Vec<[f64; 4]>,
    css_width: f64,
    radius: f64,
}

/// Where the acrylic is on the screen, physical px.
#[derive(Clone, PartialEq, Debug)]
struct Placement {
    /// x, y, width, height of the window.
    bounds: [i32; 4],
    /// Corner diameter.
    diameter: i32,
    /// Islands: the capsules the window is cut to, relative to it (left, top, right, bottom). Empty: one bar.
    cuts: Vec<[i32; 4]>,
}

/// More islands than any bar has: the page's list is capped before it becomes a window region.
const MAX_ISLANDS: usize = 64;

/// One acrylic window per dock window (keyed by the dock's hwnd).
struct Slot {
    window: isize,
    want: Option<Want>,
    /// Last screen rect and region applied: SetWindowPos / SetWindowRgn only when they change.
    placed: Option<Placement>,
}
static SLOTS: parking_lot::Mutex<Vec<(isize, Slot)>> = parking_lot::Mutex::new(Vec::new());

fn hwnd_of(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

/// Where `want` is on the screen, from the dock's client area.
fn screen_of(want: &Want, dock: isize) -> Option<Placement> {
    let (origin, scale) = super::window_manager::client_mapping(dock, want.css_width)?;
    placement(&want.rects, want.radius, (origin.x as f64, origin.y as f64), scale)
}

/// Pure: CSS rects to the acrylic window and the shape it is cut to.
fn placement(rects: &[[f64; 4]], radius: f64, origin: (f64, f64), scale: f64) -> Option<Placement> {
    let diameter = (radius * 2.0 * scale).round() as i32;
    if let [[x, y, w, h]] = *rects {
        // Outward to whole pixels, one more on the long edges: at a fractional scale a rounded edge could start a pixel
        // inside the bar and leave a sharp, unblurred strip along it (Richard, 2026-12-10: the timeline side « bleeds »
        // with a window behind).
        let left = (origin.0 + x * scale).floor() as i32;
        let top = (origin.1 + y * scale).floor() as i32 - 1;
        let right = (origin.0 + (x + w) * scale).ceil() as i32;
        let bottom = (origin.1 + (y + h) * scale).ceil() as i32 + 1;
        return (right > left && bottom > top).then(|| Placement { bounds: [left, top, right - left, bottom - top], diameter, cuts: Vec::new() });
    }
    // Islands: inward instead. A window region has no smooth edge, so the page's own rim has to cover its steps.
    let cuts: Vec<[i32; 4]> = rects
        .iter()
        .map(|[x, y, w, h]| {
            [
                (origin.0 + x * scale).ceil() as i32,
                (origin.1 + y * scale).ceil() as i32,
                (origin.0 + (x + w) * scale).floor() as i32,
                (origin.1 + (y + h) * scale).floor() as i32,
            ]
        })
        .filter(|[l, t, r, b]| r > l && b > t)
        .collect();
    let left = cuts.iter().map(|c| c[0]).min()?;
    let top = cuts.iter().map(|c| c[1]).min()?;
    let right = cuts.iter().map(|c| c[2]).max()?;
    let bottom = cuts.iter().map(|c| c[3]).max()?;
    let cuts = cuts.into_iter().map(|[l, t, r, b]| [l - left, t - top, r - left, b - top]).collect();
    Some(Placement { bounds: [left, top, right - left, bottom - top], diameter, cuts })
}

/// The window region for `at`: the rounded bar, the islands together, or none (a square bar). The caller gives it to
/// the system.
fn region_of(at: &Placement) -> Option<windows::Win32::Graphics::Gdi::HRGN> {
    use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_OR};
    let [_, _, w, h] = at.bounds;
    unsafe {
        if at.cuts.is_empty() {
            return (at.diameter > 0).then(|| CreateRoundRectRgn(0, 0, w + 1, h + 1, at.diameter, at.diameter));
        }
        let all = CreateRectRgn(0, 0, 0, 0);
        for &[l, t, r, b] in &at.cuts {
            // Never rounder than the capsule itself.
            let d = at.diameter.min(b - t).min(r - l);
            let one = CreateRoundRectRgn(l, t, r + 1, b + 1, d, d);
            CombineRgn(Some(all), Some(all), Some(one), RGN_OR);
            let _ = DeleteObject(one.into());
        }
        Some(all)
    }
}

/// Back from a minimize that nobody asked for: `SetWindowPos` alone would show it minimized still.
fn restore(hwnd: HWND) {
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_SHOWNOACTIVATE};
    unsafe {
        if IsIconic(hwnd).as_bool() {
            super::exit_log("the bar's acrylic was minimized: put back");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }
}

fn iconic(slot: &Slot) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd_of(slot.window)).as_bool() }
}

/// Place the acrylic under the bar, just below its dock (both topmost): the dock's tiles draw over it, every other
/// window stays under it. Rounded like the bar when it floats, cut into capsules for islands.
fn place(slot: &mut Slot, dock: isize, at: Placement) {
    use windows::Win32::Graphics::Gdi::SetWindowRgn;
    let hwnd = hwnd_of(slot.window);
    let [x, y, w, h] = at.bounds;
    restore(hwnd);
    unsafe {
        let same_shape = slot.placed.as_ref().is_some_and(|p| p.bounds[2..] == at.bounds[2..] && p.diameter == at.diameter && p.cuts == at.cuts);
        if !same_shape {
            // The system owns the region once set.
            crate::win32::dwm_guard::trace("acrylic SetWindowRgn", hwnd.0 as isize);
            let _ = SetWindowRgn(hwnd, region_of(&at), true);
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

/// Showing, but no longer where the bar is, or minimized.
fn stranded(dock: isize, slot: &Slot) -> bool {
    let visible = unsafe { IsWindowVisible(hwnd_of(slot.window)).as_bool() };
    visible && target(dock, slot).is_some_and(|at| iconic(slot) || slot.placed.as_ref() != Some(&at))
}

/// What `slot` should be now: hidden (`None`) or at this screen rect.
fn target(dock: isize, slot: &Slot) -> Option<Placement> {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    let want = slot.want.as_ref()?;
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
            !visible || iconic(slot) || !stacked || slot.placed.as_ref() != Some(&at)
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

/// While DWM is fragile: remember what the page wants now, and hide acrylic that no longer fits it (hiding is the one
/// step allowed then). The keeper shows it again at the new place once Windows has settled.
pub fn note(app: &AppHandle, dock: &WebviewWindow, rects: Vec<[f64; 4]>, css_width: f64, radius: f64) {
    let Ok(dock) = dock.hwnd().map(|h| h.0 as isize) else { return };
    let _ = app.run_on_main_thread(move || {
        if let Some((_, slot)) = SLOTS.lock().iter_mut().find(|(d, _)| *d == dock) {
            slot.want = want_of(rects, css_width, radius);
            if slot.placed.is_some() && (target(dock, slot).is_none() || stranded(dock, slot)) {
                hide(slot);
            }
        }
        wake();
    });
}

fn want_of(rects: Vec<[f64; 4]>, css_width: f64, radius: f64) -> Option<Want> {
    let rects: Vec<[f64; 4]> = rects.into_iter().filter(|r| r[2] > 0.0 && r[3] > 0.0).take(MAX_ISLANDS).collect();
    (!rects.is_empty()).then(|| Want { rects, css_width, radius: radius.max(0.0) })
}

/// Show the acrylic under `dock`'s bar (`rects` in CSS px inside a page `css_width` wide: the bar, or its islands; corner
/// `radius` in CSS px), or hide it (none: another theme, the bar slid away or a fullscreen app). Main thread (windows are created there).
pub fn set(app: &AppHandle, dock: &WebviewWindow, rects: Vec<[f64; 4]>, css_width: f64, radius: f64) {
    let Ok(dock) = dock.hwnd().map(|h| h.0 as isize) else { return };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = handle;
        let mut slots = SLOTS.lock();
        let want = want_of(rects, css_width, radius);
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

#[cfg(test)]
mod tests {
    use super::{Placement, create_window, placement, restore};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    /// Pixels drawn in the corner where Windows puts a minimized window's stub, after a minimize and a restore.
    unsafe fn stub_pixels(hwnd: HWND) -> usize {
        use windows::Win32::Graphics::Gdi::{CLR_INVALID, GetPixel, GetWindowDC, ReleaseDC};
        let pump = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(150);
            let mut msg = MSG::default();
            while std::time::Instant::now() < until {
                while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 400, 60, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            pump();
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            // As Windows did on his bar: placed and painted while minimized.
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 400, 60, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED);
            SendMessageW(hwnd, WM_NCPAINT, Some(WPARAM(1)), Some(LPARAM(0)));
            pump();
            restore(hwnd);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 400, 60, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            pump();
            assert!(!IsIconic(hwnd).as_bool());
            let dc = GetWindowDC(Some(hwnd));
            let drawn = (0..160).step_by(4).flat_map(|x| (0..28).step_by(2).map(move |y| (x, y))).filter(|&(x, y)| !matches!(GetPixel(dc, x, y).0, 0 | CLR_INVALID)).count();
            ReleaseDC(Some(hwnd), dc);
            drawn
        }
    }

    /// Live, shows a strip in the main screen's top-left corner for about a second. Also says what a window that leaves its frame to Windows
    /// keeps after the same steps.
    #[test]
    #[ignore]
    fn live_a_minimized_acrylic_keeps_no_label() {
        unsafe extern "system" fn plain(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        unsafe {
            let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap();
            let class = WNDCLASSW { lpfnWndProc: Some(plain), hInstance: module.into(), lpszClassName: w!("HerzbarStubTest"), ..Default::default() };
            RegisterClassW(&class);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let old = CreateWindowExW(ex, w!("HerzbarStubTest"), w!("Herzbar bar backdrop"), WS_POPUP, 0, 0, 1, 1, None, None, Some(module.into()), None).unwrap();
            let _ = SetLayeredWindowAttributes(old, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
            println!("a window with Windows' own frame keeps {} drawn pixels", stub_pixels(old));
            let _ = DestroyWindow(old);
            let ours = create_window().unwrap();
            let drawn = stub_pixels(ours);
            let _ = DestroyWindow(ours);
            println!("the acrylic keeps {drawn}");
            assert_eq!(drawn, 0);
        }
    }

    #[test]
    fn one_bar_is_a_single_shape_grown_outward() {
        let at = placement(&[[0.0, 100.0, 1000.0, 48.0]], 0.0, (10.0, 20.0), 1.0).unwrap();
        assert_eq!(at, Placement { bounds: [10, 119, 1000, 50], diameter: 0, cuts: vec![] });
    }

    #[test]
    fn islands_are_cuts_inside_one_window() {
        let at = placement(&[[100.0, 100.0, 50.0, 40.0], [160.0, 97.0, 200.0, 46.0]], 20.0, (0.0, 0.0), 1.5).unwrap();
        assert_eq!(at.bounds, [150, 146, 390, 68]);
        assert_eq!(at.diameter, 60);
        // 97 * 1.5 = 145.5 and 143 * 1.5 = 214.5: inward to whole pixels.
        assert_eq!(at.cuts, vec![[0, 4, 75, 64], [90, 0, 390, 68]]);
        assert!(placement(&[], 20.0, (0.0, 0.0), 1.0).is_none());
    }
}
