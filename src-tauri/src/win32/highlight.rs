//! An amber ring around the window a session jump brought up (Richard, 2026-12-10: « when i click alt win c it adds a
//! yellow strip for that window edge till i start any action like scrolling or typing for that window so its good for
//! me to locate in mulimonitor or split screen situation »).
//!
//! A plain per-pixel-alpha layered window (no DWM thumbnail, no backdrop: the 12-08 DWM crashes), click-through,
//! topmost and never activated, drawn once per size on the CPU. It hugs the target's visible frame
//! (DWMWA_EXTENDED_FRAME_BOUNDS), follows it on EVENT_OBJECT_LOCATIONCHANGE, hides while it is minimized or cloaked,
//! and goes away on the first key press, click or wheel in that window, after 2 s on another window, or after 60 s.

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetMonitorInfoW, HDC, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LMENU, VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE, GA_ROOT, GetAncestor,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HHOOK, IsIconic, IsWindow, IsZoomed, KBDLLHOOKSTRUCT, KillTimer, MSG,
    MSLLHOOKSTRUCT, OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SetTimer, SetWindowsHookExW,
    ShowWindow, TranslateMessage, ULW_ALPHA, UnhookWindowsHookEx, UpdateLayeredWindow, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_TIMER,
    WM_USER, WM_XBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

/// The « needs you » amber (--lb-amber), BGR.
const AMBER: (u8, u8, u8) = (0x40, 0xb3, 0xff);
/// Logical px of ring outside and inside the window's edge.
const OUT: f32 = 3.0;
const IN: f32 = 1.5;
/// Windows 11's window corner radius, logical px.
const CORNER: f32 = 8.0;
const LIFETIME: Duration = Duration::from_secs(60);
const AWAY: Duration = Duration::from_secs(2);
/// Input this soon after the jump is the hotkey itself (its key-ups, a late repeat).
const GRACE: Duration = Duration::from_millis(400);
const PULSE: Duration = Duration::from_millis(900);
const WM_FOLLOW: u32 = WM_USER + 7;

/// The ring now on screen and its target (0 when none); read by the hook callbacks.
static RING: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
static STARTED: Lazy<Mutex<Instant>> = Lazy::new(|| Mutex::new(Instant::now()));
/// Each jump's number: only the latest jump's ring is published, and a ring only clears what is still its own
/// (Codex review 2026-12-10, F13).
static GEN: AtomicU64 = AtomicU64::new(0);

/// Pure: how much of the pixel at (x, y) the ring covers, in a w x h box whose outer edge is a rounded rectangle of
/// `radius`, the ring `band` px wide inside that edge (antialiased over one pixel).
pub fn coverage(x: f32, y: f32, w: f32, h: f32, radius: f32, band: f32) -> f32 {
    let (px, py) = (x + 0.5 - w / 2.0, y + 0.5 - h / 2.0);
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let (qx, qy) = (px.abs() - (w / 2.0 - r), py.abs() - (h / 2.0 - r));
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let d = outside + qx.max(qy).min(0.0) - r; // < 0 inside the outer edge
    ((0.5 - d).clamp(0.0, 1.0) * (d + band + 0.5).clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

/// Pure: the ring's box on screen, from the window's visible frame and its monitor, and whether it was cut to the
/// monitor (a maximized window: the ring then sits just inside the screen edge, square).
pub fn ring_rect(frame: RECT, monitor: RECT, scale: f32) -> (RECT, bool) {
    let out = (OUT * scale).round() as i32;
    let r = RECT { left: frame.left - out, top: frame.top - out, right: frame.right + out, bottom: frame.bottom + out };
    let cut = RECT { left: r.left.max(monitor.left), top: r.top.max(monitor.top), right: r.right.min(monitor.right), bottom: r.bottom.min(monitor.bottom) };
    let clipped = cut.left != r.left || cut.top != r.top || cut.right != r.right || cut.bottom != r.bottom;
    (cut, clipped)
}

/// Shows the ring around `target`, replacing any ring already up.
pub fn show(target: HWND) {
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    spawn(target, generation);
}

fn spawn(target: HWND, generation: u64) {
    let target = target.0 as isize;
    let _ = std::thread::Builder::new().name("lucent-highlight".into()).spawn(move || run(HWND(target as _), generation));
}

/// After a claude:// link: the Claude window it brings up within 3 s gets the ring.
pub fn show_when_claude_comes_up() {
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    close_ring(); // the old ring goes now, not when the Claude window shows
    let _ = std::thread::Builder::new().name("lucent-highlight-wait".into()).spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && GEN.load(Ordering::SeqCst) == generation {
            std::thread::sleep(Duration::from_millis(100));
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_invalid() && super::apps_enum::claude_window_session(fg).is_some() {
                spawn(fg, generation);
                return;
            }
        }
    });
}

fn close_ring() {
    let ring = RING.load(Ordering::SeqCst);
    if ring != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(ring as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn is_target(h: HWND) -> bool {
    let target = TARGET.load(Ordering::SeqCst);
    target != 0 && !h.is_invalid() && (h.0 as isize == target || unsafe { GetAncestor(h, GA_ROOT) }.0 as isize == target)
}

fn down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN) && STARTED.lock().elapsed() > GRACE {
        let vk = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
        let modifier = [VK_LWIN, VK_RWIN, VK_MENU, VK_LMENU, VK_RMENU].iter().any(|k| k.0 == vk);
        // Win/Alt held: another shortcut (the jump again, Alt+Tab), not typing in the window.
        let chord = down(VK_LWIN.0) || down(VK_RWIN.0) || down(VK_MENU.0);
        if !modifier && !chord && is_target(unsafe { GetForegroundWindow() }) {
            close_ring();
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let m = wparam.0 as u32;
    if code >= 0 && matches!(m, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL) && STARTED.lock().elapsed() > GRACE {
        let pt = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt };
        // The ring is click-through: the point's window is the one under it.
        if is_target(unsafe { windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(pt) }) {
            close_ring();
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn moved(_: HWINEVENTHOOK, _: u32, hwnd: HWND, id_object: i32, _: i32, _: u32, _: u32) {
    if id_object == OBJID_WINDOW.0 && hwnd.0 as isize == TARGET.load(Ordering::SeqCst) {
        let ring = RING.load(Ordering::SeqCst);
        if ring != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(ring as _)), WM_FOLLOW, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct Bitmap {
    dc: HDC,
    bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    size: (i32, i32),
}

impl Bitmap {
    /// The ring drawn once for this size (premultiplied BGRA).
    fn new(w: i32, h: i32, radius: f32, band: f32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            px.fill(0);
            // Only the edges can be covered: the rows near the top and bottom, and the side columns between them.
            let edge = (band + radius + 2.0).ceil() as i32;
            let put = |px: &mut [u32], x: i32, y: i32| {
                let a = coverage(x as f32, y as f32, w as f32, h as f32, radius, band);
                if a > 0.0 {
                    let pm = |c: u8| (c as f32 * a).round() as u32;
                    px[(y * w + x) as usize] = ((a * 255.0).round() as u32) << 24 | pm(AMBER.2) << 16 | pm(AMBER.1) << 8 | pm(AMBER.0);
                }
            };
            for y in 0..h {
                if y < edge || y >= h - edge {
                    for x in 0..w {
                        put(px, x, y);
                    }
                } else {
                    for x in (0..edge.min(w)).chain((w - edge).max(0)..w) {
                        put(px, x, y);
                    }
                }
            }
            let old = SelectObject(dc, bmp.into());
            Some(Bitmap { dc, bmp, old, size: (w, h) })
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn frame(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut RECT as _, size_of::<RECT>() as u32) }.ok()?;
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut u32 as _, size_of::<u32>() as u32) }.is_ok() && c != 0
}

fn run(target: HWND, generation: u64) {
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: instance.into(), lpszClassName: w!("LucentJumpRing"), ..Default::default() };
        RegisterClassW(&class); // fails harmlessly once registered
        let Ok(ring) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("LucentJumpRing"),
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
        ) else {
            return;
        };
        // A newer jump may have started meanwhile: the latest one wins.
        if GEN.load(Ordering::SeqCst) != generation {
            let _ = DestroyWindow(ring);
            return;
        }
        let timer = SetTimer(Some(ring), 1, 40, None);
        if timer == 0 {
            let _ = DestroyWindow(ring); // without the tick nothing would ever take it down (F14)
            return;
        }
        let old = RING.swap(ring.0 as isize, Ordering::SeqCst);
        if old != 0 && old != ring.0 as isize {
            let _ = PostMessageW(Some(HWND(old as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        TARGET.store(target.0 as isize, Ordering::SeqCst);
        *STARTED.lock() = Instant::now();
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(target, Some(&mut pid));
        let follow = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(moved), pid, tid, WINEVENT_OUTOFCONTEXT);
        let keys: Option<HHOOK> = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance.into()), 0).ok();
        let mouse: Option<HHOOK> = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(instance.into()), 0).ok();

        let start = Instant::now();
        let mut away: Option<Instant> = None;
        let mut bitmap: Option<Bitmap> = None;
        let mut placed: Option<(RECT, u8)> = None;
        let mut shown = false;
        let mut tick = |bitmap: &mut Option<Bitmap>| -> bool {
            if !IsWindow(Some(target)).as_bool() || start.elapsed() > LIFETIME {
                return false;
            }
            if is_target(GetForegroundWindow()) {
                away = None;
            } else if away.get_or_insert_with(Instant::now).elapsed() > AWAY {
                return false;
            }
            let hidden = IsIconic(target).as_bool() || cloaked(target);
            let Some(fr) = frame(target).filter(|_| !hidden) else {
                if shown {
                    let _ = ShowWindow(ring, SW_HIDE);
                    shown = false;
                }
                return true;
            };
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST), &mut info);
            let scale = GetDpiForWindow(target).max(96) as f32 / 96.0;
            let (rect, clipped) = ring_rect(fr, info.rcMonitor, scale);
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            if w <= 0 || h <= 0 {
                return true;
            }
            // Two soft pulses, then steady.
            let t = start.elapsed();
            let alpha = if t < PULSE { (175.0 + 80.0 * (t.as_secs_f32() / 0.45 * std::f32::consts::TAU).cos()) as u8 } else { 255 };
            if bitmap.as_ref().map(|b| b.size) != Some((w, h)) {
                let radius = if clipped || IsZoomed(target).as_bool() { 0.0 } else { (CORNER + OUT) * scale };
                *bitmap = Bitmap::new(w, h, radius, (OUT + IN) * scale);
                placed = None;
            }
            let Some(b) = bitmap.as_ref() else { return false };
            if placed != Some((rect, alpha)) {
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
                let pos = POINT { x: rect.left, y: rect.top };
                let size = SIZE { cx: w, cy: h };
                let src = POINT::default();
                let _ = UpdateLayeredWindow(ring, None, Some(&pos), Some(&size), Some(b.dc), Some(&src), Default::default(), Some(&blend), ULW_ALPHA);
                placed = Some((rect, alpha));
            }
            if !shown {
                let _ = ShowWindow(ring, SW_SHOWNOACTIVATE);
                shown = true;
            }
            true
        };

        if tick(&mut bitmap) {
            let mut msg = MSG::default();
            // 0 is WM_QUIT, -1 an error: both end here, through the cleanup below.
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if (msg.message == WM_TIMER || msg.message == WM_FOLLOW) && msg.hwnd == ring {
                    if !tick(&mut bitmap) {
                        let _ = DestroyWindow(ring);
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        } else {
            let _ = DestroyWindow(ring);
        }

        let _ = KillTimer(Some(ring), 1);
        if let Some(h) = keys {
            let _ = UnhookWindowsHookEx(h);
        }
        if let Some(h) = mouse {
            let _ = UnhookWindowsHookEx(h);
        }
        let _ = UnhookWinEvent(follow);
        drop(bitmap);
        // Clear only what is still ours: a newer ring may have taken over (same target or not).
        if RING.compare_exchange(ring.0 as isize, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            TARGET.store(0, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_covers_the_edge_band_only() {
        let (w, h) = (200.0, 100.0);
        assert!(coverage(0.0, 50.0, w, h, 0.0, 4.0) > 0.99, "left edge");
        assert!(coverage(3.0, 50.0, w, h, 0.0, 4.0) > 0.99, "inside the band");
        assert_eq!(coverage(6.0, 50.0, w, h, 0.0, 4.0), 0.0, "past the band");
        assert_eq!(coverage(100.0, 50.0, w, h, 0.0, 4.0), 0.0, "centre");
        assert_eq!(coverage(0.0, 0.0, w, h, 11.0, 4.0), 0.0, "a rounded corner leaves the very corner empty");
        let half = coverage(4.0, 50.0, w, h, 0.0, 4.5);
        assert!(half > 0.4 && half < 0.6, "antialiased inner edge: {half}");
    }

    #[test]
    fn the_ring_box_hugs_the_frame_and_is_cut_to_the_monitor() {
        let mon = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let (r, cut) = ring_rect(RECT { left: 100, top: 100, right: 900, bottom: 700 }, mon, 1.5);
        // 3 logical px at 150 % rounds to 5 physical.
        assert_eq!((r.left, r.top, r.right, r.bottom, cut), (95, 95, 905, 705, false));
        let (r, cut) = ring_rect(RECT { left: 0, top: 0, right: 1920, bottom: 1040 }, mon, 1.0);
        assert_eq!((r.left, r.top, r.right, r.bottom, cut), (0, 0, 1920, 1043, true));
    }
}
