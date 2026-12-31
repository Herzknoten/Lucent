//! Placing windows on frames for « Arrange windows » (Richard, 2026-12-18: four or five Claude windows on the
//! ultrawide plus one on the portrait screen; Windows' own snap layouts stop at three columns). Nothing of Windows'
//! snapping is touched: the windows are simply moved and sized, and stay ordinary windows he can drag away.

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowRect, HWND_TOP, MINMAXINFO, SM_CXMINTRACK, SM_CYMINTRACK, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETMINMAXINFO, IsIconic, IsWindow, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
};

/// One frame of a `cols` x `rows` grid over `work`, spanning `col_span` x `row_span` cells from (`col`, `row`). Edges
/// are whole-number divisions of the work area, so neighbouring frames share theirs exactly. None when the cell does
/// not lie inside the grid. Pure.
pub fn cell(work: (i32, i32, i32, i32), grid: (i32, i32), at: (i32, i32), span: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let ((cols, rows), (col, row), (cs, rs)) = (grid, at, span);
    if !(1..=12).contains(&cols) || !(1..=12).contains(&rows) || col < 0 || row < 0 || cs < 1 || rs < 1 || col + cs > cols || row + rs > rows {
        return None;
    }
    let (w, h) = ((work.2 - work.0).max(0) as i64, (work.3 - work.1).max(0) as i64);
    let x = |i: i32| work.0 + (w * i as i64 / cols as i64) as i32;
    let y = |i: i32| work.1 + (h * i as i64 / rows as i64) as i32;
    Some((x(col), y(row), x(col + cs), y(row + rs)))
}

/// The window rect that makes the *visible* frame land on `target`: Windows 10/11 windows carry invisible resize
/// borders (`frame` is the visible part of `window`), which would otherwise leave gaps between the columns. Pure.
pub fn outer_for(target: (i32, i32, i32, i32), window: (i32, i32, i32, i32), frame: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (l, t, r, b) = (frame.0 - window.0, frame.1 - window.1, window.2 - frame.2, window.3 - frame.3);
    // A border larger than any real one means the two rects were read at different moments: no correction.
    let ok = |v: i32| (0..=40).contains(&v);
    if !(ok(l) && ok(t) && ok(r) && ok(b)) {
        return target;
    }
    (target.0 - l, target.1 - t, target.2 + r, target.3 + b)
}

fn rect_of(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some((r.left, r.top, r.right, r.bottom))
}

fn frame_of(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut RECT as _, std::mem::size_of::<RECT>() as u32) }.ok()?;
    Some((r.left, r.top, r.right, r.bottom))
}

/// The windows whose corners this module squared, so they get their round corners back when they leave the layout.
static SQUARED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

/// Windows 11 rounds every window's corners, so where arranged windows meet the wallpaper shows through in little
/// wedges (Richard, 2026-12-18: « edges and things bleeding in between windows »). Windows squares the corners of
/// its own snapped windows; this asks the same for arranged ones, as FancyZones does. Not available on Windows 10,
/// where corners are square anyway.
fn set_corners(window: isize, square: bool) {
    let preference: DWM_WINDOW_CORNER_PREFERENCE = if square { DWMWCP_DONOTROUND } else { DWMWCP_DEFAULT };
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(window as *mut core::ffi::c_void),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const DWM_WINDOW_CORNER_PREFERENCE as _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

/// Square corners for exactly `now`: windows squared earlier and no longer arranged are rounded again.
fn square_corners(now: &[isize]) {
    let mut squared = SQUARED.lock().unwrap_or_else(|e| e.into_inner());
    for old in squared.iter().filter(|h| !now.contains(h)) {
        set_corners(*old, false);
    }
    for h in now {
        set_corners(*h, true);
    }
    *squared = now.to_vec();
}

/// Moves each window so its visible frame fills its rectangle. Minimized and maximized ones are restored first, and
/// the placed windows come to the front without taking the keyboard. A window whose frame is the whole work area
/// (`whole`) is maximized there instead: the only placement Windows guarantees to be flush on every edge (build 182:
/// on the 150 % portrait screen a « full » window left the wallpaper showing at the edges). Returns how many were placed.
pub fn place(targets: &[(isize, (i32, i32, i32, i32), bool)]) -> usize {
    let list: Vec<(HWND, (i32, i32, i32, i32), bool)> =
        targets.iter().map(|(w, r, whole)| (HWND(*w as *mut core::ffi::c_void), *r, *whole)).filter(|(h, _, _)| unsafe { IsWindow(Some(*h)).as_bool() }).collect();
    let mut restored = false;
    for (h, _, _) in &list {
        unsafe {
            if IsIconic(*h).as_bool() || IsZoomed(*h).as_bool() {
                let _ = ShowWindow(*h, SW_RESTORE);
                restored = true;
            }
        }
    }
    if restored {
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    // Until every visible frame sits on its rectangle (four tries at most): a window that changes screens is rescaled
    // by Windows on the first move, its borders change with it, and that can take longer than one short wait.
    for pass in 0..4 {
        let mut moved = false;
        for (h, target, _) in &list {
            let outer = match (rect_of(*h), frame_of(*h)) {
                (Some(_), Some(f)) if f == *target && pass > 0 => continue,
                (Some(w), Some(f)) => outer_for(*target, w, f),
                _ => *target,
            };
            super::dwm_guard::trace("arrange SetWindowPos", h.0 as isize);
            unsafe {
                let _ = SetWindowPos(*h, Some(HWND_TOP), outer.0, outer.1, outer.2 - outer.0, outer.3 - outer.1, SWP_NOACTIVATE);
            }
            moved = true;
        }
        if !moved {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(if pass == 0 { 200 } else { 120 }));
    }
    square_corners(&list.iter().map(|(h, _, _)| h.0 as isize).collect::<Vec<_>>());
    for (h, target, whole) in &list {
        if *whole {
            // It is on the right screen now, so maximizing fills that screen's work area.
            unsafe {
                let _ = ShowWindow(*h, SW_MAXIMIZE);
            }
        } else if let Some(frame) = frame_of(*h) {
            if frame != *target {
                // The app refused the size (a minimum width, a fixed aspect): said once in the log, for the next report.
                super::exit_log(&format!("arrange: a window settled at {frame:?}, its frame is {target:?}"));
            }
        }
    }
    list.len()
}

// ---------------------------------------------------------------------------------------------
// The group: windows arranged together come up together (Richard, 2026-12-18: after Alt+Tab to one of four or
// five Claude windows the others stayed behind whatever covered them).
// ---------------------------------------------------------------------------------------------

static GROUP: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

/// The windows of the last « Arrange » (empty: none, or he turned grouping off).
pub fn set_group(windows: Vec<isize>) {
    *GROUP.lock().unwrap_or_else(|e| e.into_inner()) = windows;
}

/// The members to bring up behind `now`: when `now` is one of the group and the window he came from is not (moving
/// between two members, the group is already up). Pure.
pub fn to_raise(group: &[isize], prev: isize, now: isize) -> Vec<isize> {
    if group.len() < 2 || !group.contains(&now) || group.contains(&prev) {
        return Vec::new();
    }
    group.iter().copied().filter(|h| *h != now).collect()
}

/// A window came to the front (sentinel's foreground hook: must return at once). When it is one of the arranged
/// group, the others are put right behind it, above everything else, without taking the keyboard.
pub fn on_foreground(prev: isize, now: isize) {
    let others = {
        let mut group = GROUP.lock().unwrap_or_else(|e| e.into_inner());
        if group.is_empty() {
            return;
        }
        group.retain(|h| unsafe { IsWindow(Some(HWND(*h as *mut core::ffi::c_void))).as_bool() });
        if group.contains(&now) {
            LAST_MEMBER.store(now, std::sync::atomic::Ordering::SeqCst);
        }
        to_raise(&group, prev, now)
    };
    if others.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new().name("herzbar-group-raise".into()).spawn(move || {
        // Alt+Tab is still closing its own window: let the switch finish, and stop if he has already moved on.
        std::thread::sleep(std::time::Duration::from_millis(80));
        let front = HWND(now as *mut core::ffi::c_void);
        if unsafe { GetForegroundWindow() } != front {
            return;
        }
        for h in others {
            let hwnd = HWND(h as *mut core::ffi::c_void);
            super::dwm_guard::trace("group raise SetWindowPos", h);
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                let _ = SetWindowPos(hwnd, Some(front), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    });
}

/// The member he used last: the one « summon » gives the keyboard to.
static LAST_MEMBER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The live members of the arranged group.
pub fn group() -> Vec<isize> {
    let mut group = GROUP.lock().unwrap_or_else(|e| e.into_inner());
    group.retain(|h| unsafe { IsWindow(Some(HWND(*h as *mut core::ffi::c_void))).as_bool() });
    group.clone()
}

/// Which member takes the keyboard when the group is summoned: the one he used last, else the first. Pure.
pub fn summon_front(group: &[isize], last: isize) -> Option<isize> {
    if group.contains(&last) { Some(last) } else { group.first().copied() }
}

/// Brings the whole arranged group to the front (the bar's menu, Ctrl+Alt+G, herzbar://windows/group): the member
/// he used last gets the keyboard and the others come up behind it. Returns how many windows came up.
pub fn summon() -> Result<usize, String> {
    let members = group();
    let front = summon_front(&members, LAST_MEMBER.load(std::sync::atomic::Ordering::SeqCst)).ok_or("no arranged windows yet: use Arrange windows first")?;
    let front_hwnd = HWND(front as *mut core::ffi::c_void);
    unsafe {
        if IsIconic(front_hwnd).as_bool() {
            let _ = ShowWindow(front_hwnd, SW_RESTORE);
        }
    }
    super::apps_enum::focus(front_hwnd);
    for h in members.iter().copied().filter(|h| *h != front) {
        let hwnd = HWND(h as *mut core::ffi::c_void);
        super::dwm_guard::trace("group summon SetWindowPos", h);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = SetWindowPos(hwnd, Some(front_hwnd), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    super::exit_log(&format!("arrange: group of {} summoned", members.len()));
    Ok(members.len())
}

/// The smallest visible size an app lets its window take, in pixels at the window's current scale, with that scale
/// (1.0 = 100 %). Asked of the window itself (WM_GETMINMAXINFO, as tiling managers do); None when it does not answer.
pub fn min_size(window: isize) -> Option<(i32, i32, f64)> {
    let hwnd = HWND(window as *mut core::ffi::c_void);
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return None;
    }
    let mut info = MINMAXINFO::default();
    unsafe {
        info.ptMinTrackSize.x = GetSystemMetrics(SM_CXMINTRACK);
        info.ptMinTrackSize.y = GetSystemMetrics(SM_CYMINTRACK);
        let mut result = 0usize;
        let answered = SendMessageTimeoutW(hwnd, WM_GETMINMAXINFO, WPARAM(0), LPARAM(&mut info as *mut MINMAXINFO as isize), SMTO_ABORTIFHUNG, 200, Some(&mut result));
        if answered.0 == 0 {
            return None;
        }
    }
    // The answer counts the invisible resize borders; the frames are visible sizes.
    let (bw, bh) = match (rect_of(hwnd), frame_of(hwnd)) {
        (Some(w), Some(f)) => (((w.2 - w.0) - (f.2 - f.0)).clamp(0, 80), ((w.3 - w.1) - (f.3 - f.1)).clamp(0, 80)),
        _ => (0, 0),
    };
    let scale = f64::from(super::os::dpi_for_window(hwnd).max(96)) / 96.0;
    Some(((info.ptMinTrackSize.x - bw).max(0), (info.ptMinTrackSize.y - bh).max(0), scale))
}

#[cfg(test)]
mod tests {
    use super::{cell, outer_for, summon_front, to_raise};

    #[test]
    fn the_invisible_borders_are_pushed_outside_the_column() {
        // A window at 100..900 whose visible frame is 107..893 (7 px resize borders left, right and bottom).
        let outer = outer_for((688, 0, 1376, 1392), (100, 50, 900, 650), (107, 50, 893, 643));
        assert_eq!(outer, (681, 0, 1383, 1399));
        // No borders (a borderless app): the column itself.
        assert_eq!(outer_for((0, 0, 688, 1392), (10, 10, 500, 500), (10, 10, 500, 500)), (0, 0, 688, 1392));
        // Rects that do not belong together: no correction.
        assert_eq!(outer_for((0, 0, 688, 1392), (0, 0, 500, 500), (300, 0, 800, 500)), (0, 0, 688, 1392));
    }

    #[test]
    fn grid_frames_share_their_edges_and_refuse_cells_outside_the_grid() {
        let wide = (0, 0, 3440, 1392);
        // Four columns on the ultrawide.
        assert_eq!(cell(wide, (4, 1), (0, 0), (1, 1)), Some((0, 0, 860, 1392)));
        assert_eq!(cell(wide, (4, 1), (3, 0), (1, 1)), Some((2580, 0, 3440, 1392)));
        // « Main + stack »: three fifths on the left, two stacked on the right.
        assert_eq!(cell(wide, (5, 2), (0, 0), (3, 2)), Some((0, 0, 2064, 1392)));
        assert_eq!(cell(wide, (5, 2), (3, 0), (2, 1)), Some((2064, 0, 3440, 696)));
        assert_eq!(cell(wide, (5, 2), (3, 1), (2, 1)), Some((2064, 696, 3440, 1392)));
        // A portrait screen left of the primary, uneven division: neighbours meet, the last ends at the edge.
        let tall = (-1440, -300, 0, 2212);
        let rows: Vec<_> = (0..3).map(|r| cell(tall, (1, 3), (0, r), (1, 1)).unwrap()).collect();
        assert_eq!(rows[0], (-1440, -300, 0, 537));
        assert_eq!(rows[0].3, rows[1].1);
        assert_eq!(rows[2].3, 2212);
        // Outside the grid, or no grid at all.
        assert_eq!(cell(wide, (4, 1), (3, 0), (2, 1)), None);
        assert_eq!(cell(wide, (0, 1), (0, 0), (1, 1)), None);
        assert_eq!(cell(wide, (4, 1), (-1, 0), (1, 1)), None);
        assert_eq!(cell(wide, (40, 1), (0, 0), (1, 1)), None);
    }

    #[test]
    fn the_group_comes_up_only_when_he_arrives_from_outside_it() {
        let group = [11, 12, 13, 14];
        // Alt+Tab from a browser (or from the switcher itself) to one member: the other three follow.
        assert_eq!(to_raise(&group, 99, 12), [11, 13, 14]);
        // Between two members: already up.
        assert_eq!(to_raise(&group, 11, 12), Vec::<isize>::new());
        // A window outside the group, no group, a group of one: nothing.
        assert_eq!(to_raise(&group, 11, 99), Vec::<isize>::new());
        assert_eq!(to_raise(&[], 1, 2), Vec::<isize>::new());
        assert_eq!(to_raise(&[12], 99, 12), Vec::<isize>::new());
    }

    #[test]
    fn summoning_gives_the_keyboard_to_the_member_used_last() {
        assert_eq!(summon_front(&[11, 12, 13], 12), Some(12));
        // Never used one yet, or the last one was closed: the first.
        assert_eq!(summon_front(&[11, 12, 13], 0), Some(11));
        assert_eq!(summon_front(&[11, 13], 12), Some(11));
        assert_eq!(summon_front(&[], 12), None);
    }
}
