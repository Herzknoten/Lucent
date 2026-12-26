//! The two guide lines of « Line up displays » (see display_align.rs): plain solid, click-through, topmost windows
//! that never take the focus, plus a handle on the second line that he drags (build 189; Richard, 2026-12-19: « i need
//! to be able to drag the line, right now i can only click »). No DWM effects on them. Created and moved on the main
//! thread only.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, HWND_TOPMOST, IDC_SIZENS, IDC_SIZEWE, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetCursor, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::display_align::Rect;

/// Line on the first display, line on the second, the handle on the second line.
static WINDOWS: parking_lot::Mutex<[isize; 3]> = parking_lot::Mutex::new([0, 0, 0]);
/// Where the second line and its handle were last put (the drag starts from there).
static PLACED: parking_lot::Mutex<Option<(Rect, Rect)>> = parking_lot::Mutex::new(None);
/// Cursor position along the drag axis when the button went down.
static DRAG_FROM: parking_lot::Mutex<Option<i32>> = parking_lot::Mutex::new(None);
/// Told how many px the line was dragged, once the button is released.
type Dragged = Box<dyn Fn(i32) + Send + Sync>;
static ON_DRAG: parking_lot::Mutex<Option<Dragged>> = parking_lot::Mutex::new(None);

/// Pure. The handle of a guide line: a square centred on it, big enough to grab (at least 22 px, 7 line widths).
pub fn handle_of(line: Rect) -> Rect {
    let thick = line.w.min(line.h);
    let size = (thick * 7).max(22);
    Rect { x: line.x + line.w / 2 - size / 2, y: line.y + line.h / 2 - size / 2, w: size, h: size }
}

/// Pure. A line that lies flat moves up and down; one that stands moves left and right.
pub fn moves_vertically(line: Rect) -> bool {
    line.w >= line.h
}

/// Pure. `r` moved `by` px along the line's drag axis.
pub fn dragged(r: Rect, line: Rect, by: i32) -> Rect {
    if moves_vertically(line) { Rect { y: r.y + by, ..r } } else { Rect { x: r.x + by, ..r } }
}

fn cursor_along(line: Rect) -> i32 {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    if moves_vertically(line) { p.y } else { p.x }
}

fn place(slot: isize, r: Rect) {
    if slot != 0 {
        super::dwm_guard::trace("align guide SetWindowPos", slot);
        unsafe {
            let _ = SetWindowPos(HWND(slot as *mut core::ffi::c_void), Some(HWND_TOPMOST), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    // Only the handle gets the mouse: the lines are click-through.
    let placed = *PLACED.lock();
    if let Some((line, handle)) = placed {
        match msg {
            WM_SETCURSOR => {
                unsafe {
                    if let Ok(cursor) = LoadCursorW(None, if moves_vertically(line) { IDC_SIZENS } else { IDC_SIZEWE }) {
                        SetCursor(Some(cursor));
                    }
                }
                return LRESULT(1);
            }
            WM_LBUTTONDOWN => {
                *DRAG_FROM.lock() = Some(cursor_along(line));
                unsafe {
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let from = *DRAG_FROM.lock();
                if let Some(from) = from.filter(|_| unsafe { GetCapture() } == hwnd) {
                    let by = cursor_along(line) - from;
                    let windows = *WINDOWS.lock();
                    place(windows[1], dragged(line, line, by));
                    place(windows[2], dragged(handle, line, by));
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let from = DRAG_FROM.lock().take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(from) = from {
                    let by = cursor_along(line) - from;
                    // The page recomputes the mark (clamped to the edge) and shows the lines again where they belong.
                    if let Some(tell) = ON_DRAG.lock().as_ref() {
                        tell(by);
                    }
                }
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                *DRAG_FROM.lock() = None;
                return LRESULT(0);
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn create(grab: bool) -> Option<HWND> {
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
        let through = if grab { Default::default() } else { WS_EX_TRANSPARENT };
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | through,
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

/// Main thread. Shows (or moves) the two lines at these screen rects, physical px, with the handle on the second.
/// `on_drag(px)` is called when he lets go of the handle.
pub fn show(lines: [Rect; 2], on_drag: impl Fn(i32) + Send + Sync + 'static) {
    *ON_DRAG.lock() = Some(Box::new(on_drag));
    let handle = handle_of(lines[1]);
    *PLACED.lock() = Some((lines[1], handle));
    let slots = {
        let mut windows = WINDOWS.lock();
        for (i, slot) in windows.iter_mut().enumerate() {
            if *slot == 0 {
                *slot = create(i == 2).map_or(0, |h| h.0 as isize);
            }
        }
        *windows
    };
    for (slot, r) in slots.into_iter().zip([lines[0], lines[1], handle]) {
        place(slot, r);
    }
}

/// Main thread.
pub fn hide() {
    *PLACED.lock() = None;
    *DRAG_FROM.lock() = None;
    *ON_DRAG.lock() = None;
    let slots = *WINDOWS.lock();
    for slot in slots {
        if slot != 0 {
            unsafe {
                let _ = ShowWindow(HWND(slot as *mut core::ffi::c_void), SW_HIDE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_sits_on_the_line_and_both_follow_the_drag_along_one_axis() {
        // A flat line on a side-by-side pair: 4 px thick, it moves up and down.
        let flat = Rect { x: 3440, y: 700, w: 360, h: 4 };
        let handle = handle_of(flat);
        assert_eq!(handle, Rect { x: 3440 + 180 - 14, y: 702 - 14, w: 28, h: 28 });
        assert!(moves_vertically(flat));
        assert_eq!(dragged(flat, flat, -25), Rect { y: 675, ..flat });
        assert_eq!(dragged(handle, flat, -25), Rect { y: handle.y - 25, ..handle });
        // A standing line on a stacked pair moves left and right; a thin line still gets a 22 px handle.
        let standing = Rect { x: 900, y: 0, w: 3, h: 240 };
        assert!(!moves_vertically(standing));
        assert_eq!(handle_of(standing).w, 22);
        assert_eq!(dragged(standing, standing, 40), Rect { x: 940, ..standing });
    }
}
