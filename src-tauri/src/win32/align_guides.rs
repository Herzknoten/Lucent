//! The two guide lines of « Line up displays » (see display_align.rs): plain solid, click-through, topmost windows
//! that never take the focus. No DWM effects on them. Created and moved on the main thread only.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, WM_MOUSEACTIVATE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::display_align::Rect;

static WINDOWS: parking_lot::Mutex<[isize; 2]> = parking_lot::Mutex::new([0, 0]);

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn create() -> Option<HWND> {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
        REGISTERED.call_once(|| {
            // Amber (COLORREF is 0x00BBGGRR), the colour of Herzbar's other « look here » marks.
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: w!("HerzbarAlignGuide"),
                hbrBackground: CreateSolidBrush(COLORREF(0x0000_B4FF)),
                ..Default::default()
            };
            RegisterClassW(&class);
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("HerzbarAlignGuide"),
            w!("Herzbar display guide"),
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
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        Some(hwnd)
    }
}

/// Main thread. Shows (or moves) the two lines at these screen rects, physical px.
pub fn show(lines: [Rect; 2]) {
    let mut windows = WINDOWS.lock();
    for (slot, r) in windows.iter_mut().zip(lines) {
        if *slot == 0 {
            *slot = create().map_or(0, |h| h.0 as isize);
        }
        if *slot != 0 {
            let hwnd = HWND(*slot as *mut core::ffi::c_void);
            super::dwm_guard::trace("align guide SetWindowPos", *slot);
            unsafe {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

/// Main thread.
pub fn hide() {
    for slot in WINDOWS.lock().iter() {
        if *slot != 0 {
            unsafe {
                let _ = ShowWindow(HWND(*slot as *mut core::ffi::c_void), SW_HIDE);
            }
        }
    }
}
