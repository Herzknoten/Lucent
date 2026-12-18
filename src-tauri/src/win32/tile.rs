//! « Side by side »: an app's windows as equal columns across one screen (Richard, 2026-12-18: four or five Claude
//! windows on the ultrawide; Windows' own snap layouts stop at three columns). Nothing of Windows' snapping is
//! touched: the windows are simply moved and sized, and stay ordinary windows he can drag away.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HWND_TOP, IsIconic, IsWindow, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SetWindowPos, ShowWindow,
};

/// `n` columns filling `work` (left, top, right, bottom) exactly: the spare pixels of an uneven division go to the
/// first columns, one each, so there is no gap at the right edge. Pure.
pub fn columns(work: (i32, i32, i32, i32), n: usize) -> Vec<(i32, i32, i32, i32)> {
    let (left, top, right, bottom) = work;
    let n = n.max(1) as i32;
    let width = (right - left).max(0);
    let (base, spare) = (width / n, width % n);
    let mut x = left;
    (0..n)
        .map(|i| {
            let w = base + i32::from(i < spare);
            let col = (x, top, x + w, bottom);
            x += w;
            col
        })
        .collect()
}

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

/// Lays `windows` out as columns on the screen `on` sits on (its work area: above the bar), in their current
/// left-to-right order. Minimized and maximized ones are restored first. Returns how many were placed.
pub fn side_by_side(windows: &[isize], on: HWND) -> Result<usize, String> {
    let mut list: Vec<HWND> = windows.iter().map(|w| HWND(*w as *mut core::ffi::c_void)).filter(|h| unsafe { IsWindow(Some(*h)).as_bool() }).collect();
    if list.len() < 2 {
        return Err("needs at least two open windows".into());
    }
    let work = unsafe {
        let monitor = MonitorFromWindow(on, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return Err("could not read the screen".into());
        }
        (info.rcWork.left, info.rcWork.top, info.rcWork.right, info.rcWork.bottom)
    };
    list.sort_by_key(|h| rect_of(*h).map_or(i32::MAX, |r| r.0));
    let cols = columns(work, list.len());
    let placed = place(&list.iter().map(|h| h.0 as isize).zip(cols).collect::<Vec<_>>());
    super::exit_log(&format!("side by side: {placed} windows on work area {work:?}"));
    Ok(placed)
}

/// Moves each window so its visible frame fills its rectangle. Minimized and maximized ones are restored first, and
/// the placed windows come to the front without taking the keyboard. Returns how many were placed.
pub fn place(targets: &[(isize, (i32, i32, i32, i32))]) -> usize {
    let list: Vec<(HWND, (i32, i32, i32, i32))> =
        targets.iter().map(|(w, r)| (HWND(*w as *mut core::ffi::c_void), *r)).filter(|(h, _)| unsafe { IsWindow(Some(*h)).as_bool() }).collect();
    let mut restored = false;
    for (h, _) in &list {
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
    // Twice: a window that changes screens is rescaled by Windows on the first move, and its borders change with it.
    for pass in 0..2 {
        for (h, target) in &list {
            let outer = match (rect_of(*h), frame_of(*h)) {
                (Some(w), Some(f)) => outer_for(*target, w, f),
                _ => *target,
            };
            super::dwm_guard::trace("arrange SetWindowPos", h.0 as isize);
            unsafe {
                let _ = SetWindowPos(*h, Some(HWND_TOP), outer.0, outer.1, outer.2 - outer.0, outer.3 - outer.1, SWP_NOACTIVATE);
            }
        }
        if pass == 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
    }
    list.len()
}

#[cfg(test)]
mod tests {
    use super::{cell, columns, outer_for};

    #[test]
    fn columns_fill_the_screen_with_no_gap_or_overlap() {
        // The ultrawide's work area, five windows: 688 px each.
        let five = columns((0, 0, 3440, 1392), 5);
        assert_eq!(five.len(), 5);
        assert_eq!(five[0], (0, 0, 688, 1392));
        assert_eq!(five[4], (2752, 0, 3440, 1392));
        // Four: 860 each.
        assert_eq!(columns((0, 0, 3440, 1392), 4)[3], (2580, 0, 3440, 1392));
        // An uneven width on a second screen: the spare pixels go to the first columns, the last ends at the edge.
        let three = columns((3440, -1114, 5600, 2700), 7);
        assert_eq!(three[0], (3440, -1114, 3749, 2700));
        assert_eq!(three[6].2, 5600);
        for pair in three.windows(2) {
            assert_eq!(pair[0].2, pair[1].0);
        }
        assert_eq!(three.iter().map(|c| c.2 - c.0).collect::<Vec<_>>(), [309, 309, 309, 309, 308, 308, 308]);
    }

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
}
