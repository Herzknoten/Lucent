//! « Windows 11 dark » theme (Richard, 2026-12-10: « make it better with the effects of the original Windows taskbar in
//! dark, something that has to do with blurriness »): the real acrylic the Windows taskbar uses, the windows and
//! wallpaper behind the bar blurred and tinted dark, drawn by DWM (no capture, no shader: no CPU cost).
//!
//! The dock's own window is larger than the bar (magnification headroom, flyouts), so the acrylic sits on a separate
//! click-through window exactly under the bar, kept just below the dock in z-order. It uses the accent policy
//! (SetWindowCompositionAttribute, ACCENT_ENABLE_ACRYLICBLURBEHIND), which keeps blurring while the window is
//! inactive; Windows 11's DWMWA_SYSTEMBACKDROP_TYPE turns flat when its window is not the active one, and this window
//! never is. With « Transparency effects » off in Windows, it falls back to a solid dark fill, as the taskbar does.

use std::sync::atomic::{AtomicIsize, Ordering};

use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, LWA_ALPHA, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static DOCK: AtomicIsize = AtomicIsize::new(0);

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

fn window() -> Option<HWND> {
    let existing = WINDOW.load(Ordering::SeqCst);
    if existing != 0 {
        return Some(HWND(existing as *mut core::ffi::c_void));
    }
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: w!("LucentBarBackdrop"), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("LucentBarBackdrop"),
            w!("Lucent bar backdrop"),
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
        let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        apply_accent(hwnd);
        WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
        start_keeper();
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
static WANT: parking_lot::Mutex<Option<Want>> = parking_lot::Mutex::new(None);
/// Last screen rect and region applied: SetWindowPos / SetWindowRgn only when they change.
static PLACED: parking_lot::Mutex<Option<([i32; 4], i32)>> = parking_lot::Mutex::new(None);

fn hwnd_of(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

/// Screen rect (x, y, w, h) and corner diameter in physical px for `want`, from the dock's client area.
fn screen_of(want: Want, dock: isize) -> Option<([i32; 4], i32)> {
    let (origin, scale) = super::window_manager::client_mapping(dock, want.css_width)?;
    let [x, y, w, h] = want.rect;
    let left = (origin.x as f64 + x * scale).round() as i32;
    let top = (origin.y as f64 + y * scale).round() as i32;
    let right = (origin.x as f64 + (x + w) * scale).round() as i32;
    let bottom = (origin.y as f64 + (y + h) * scale).round() as i32;
    (right > left && bottom > top).then(|| ([left, top, right - left, bottom - top], (want.radius * 2.0 * scale).round() as i32))
}

/// Place the acrylic under the bar, just below the dock (both topmost): the dock's tiles draw over it, every other
/// window stays under it. Rounded like the bar when it floats.
fn place(hwnd: HWND, dock: isize, at: ([i32; 4], i32)) {
    use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    let after = if dock != 0 { hwnd_of(dock) } else { HWND_TOPMOST };
    let ([x, y, w, h], diameter) = at;
    let mut placed = PLACED.lock();
    unsafe {
        if placed.map(|p| p.1) != Some(diameter) || placed.map(|p| (p.0[2], p.0[3])) != Some((w, h)) {
            let region = if diameter > 0 { Some(CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter)) } else { None };
            // The system owns the region once set.
            let _ = SetWindowRgn(hwnd, region, true);
        }
        let _ = SetWindowPos(hwnd, Some(after), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    *placed = Some(at);
}

fn hide() {
    let hwnd = WINDOW.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            let _ = ShowWindow(hwnd_of(hwnd), SW_HIDE);
        }
    }
    *PLACED.lock() = None;
}

/// Follows the dock ten times a second (a few window queries, no drawing): moves with it, hides with it (fullscreen
/// app, auto-hide, Mode Clear), goes back under it when another topmost window came between them.
fn start_keeper() {
    let _ = std::thread::Builder::new().name("lucent-backdrop".into()).spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let hwnd = WINDOW.load(Ordering::SeqCst);
        let dock = DOCK.load(Ordering::SeqCst);
        let Some(want) = *WANT.lock() else { continue };
        if hwnd == 0 || dock == 0 {
            continue;
        }
        let window = hwnd_of(hwnd);
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GetWindow, IsIconic, IsWindowVisible};
            if !IsWindowVisible(hwnd_of(dock)).as_bool() || IsIconic(hwnd_of(dock)).as_bool() {
                if IsWindowVisible(window).as_bool() {
                    hide();
                }
                continue;
            }
            let Some(at) = screen_of(want, dock) else { continue };
            let stacked = GetWindow(window, GW_HWNDPREV).ok().map(|w| w.0) == Some(hwnd_of(dock).0);
            if !IsWindowVisible(window).as_bool() || !stacked || *PLACED.lock() != Some(at) {
                place(window, dock, at);
            }
        }
    });
}

/// Show the acrylic under the bar (`rect` in CSS px inside a page `css_width` wide, corner `radius` in CSS px), or
/// hide it (`None`: another theme, the bar slid away or a fullscreen app). Main thread (the window is created there).
pub fn set(app: &AppHandle, rect: Option<[f64; 4]>, css_width: f64, radius: f64) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let dock = handle.get_webview_window("dock").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize).unwrap_or(0);
        DOCK.store(dock, Ordering::SeqCst);
        match rect {
            Some(r) if r[2] > 0.0 && r[3] > 0.0 && dock != 0 => {
                let want = Want { rect: r, css_width, radius: radius.max(0.0) };
                *WANT.lock() = Some(want);
                if let (Some(hwnd), Some(at)) = (window(), screen_of(want, dock)) {
                    place(hwnd, dock, at);
                }
            }
            _ => {
                *WANT.lock() = None;
                hide();
            }
        }
    });
}
