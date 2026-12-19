//! Placing windows on frames for « Arrange windows » (Richard, 2026-12-18: four or five Claude windows on the
//! ultrawide plus one on the portrait screen; Windows' own snap layouts stop at three columns). Nothing of Windows'
//! snapping is touched: the windows are simply moved and sized, and stay ordinary windows he can drag away.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, HWND_TOP, IsIconic, IsWindow, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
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

#[cfg(test)]
mod tests {
    use super::{cell, outer_for, to_raise};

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
}
