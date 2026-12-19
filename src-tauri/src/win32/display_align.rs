//! Lining two displays up where they physically meet (Richard, 2026-12-18, after the Mac app Dispa): the pointer
//! should cross from one screen to the other at the same height on both. He marks the same physical spot on each
//! side of the shared edge; the second display is slid along that edge until the two marks are one point.
//!
//! Everything here is plain geometry in physical pixels (what Windows positions displays in), with no system calls,
//! so it is tested without his hardware. Displays of different pixel density need nothing special: a mark is a
//! pixel on its own screen, and only the two marked pixels have to meet.

/// A display in the virtual desktop, physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn right(&self) -> i32 {
        self.x + self.w
    }
    fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

/// The side of the first display the second one sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    /// The pointer crosses sideways: the marks are heights (y). Otherwise they are x positions.
    pub fn sideways(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }
}

fn overlap(a0: i32, a1: i32, b0: i32, b1: i32) -> i32 {
    a1.min(b1) - a0.max(b0)
}

/// Where `b` touches `a`, when they share part of an edge (a corner alone is not an edge to cross).
pub fn side_of(a: Rect, b: Rect) -> Option<Side> {
    let rows = overlap(a.y, a.bottom(), b.y, b.bottom()) > 0;
    let cols = overlap(a.x, a.right(), b.x, b.right()) > 0;
    if rows && b.x == a.right() {
        Some(Side::Right)
    } else if rows && b.right() == a.x {
        Some(Side::Left)
    } else if cols && b.y == a.bottom() {
        Some(Side::Below)
    } else if cols && b.bottom() == a.y {
        Some(Side::Above)
    } else {
        None
    }
}

/// The least the two displays must keep in common along the edge, so the pointer can still cross.
pub const MIN_SHARED: i32 = 120;

/// Where `b` goes so that `mark_b` (a pixel along the shared edge, counted from b's own top or left) meets `mark_a`
/// (the same on a). `b` stays flush against `side` of `a`; the slide is limited so that the two keep at least
/// `MIN_SHARED` px of edge in common (or the whole shorter edge when that is less).
pub fn aligned(a: Rect, b: Rect, side: Side, mark_a: i32, mark_b: i32) -> Rect {
    let mut out = b;
    if side.sideways() {
        out.x = if side == Side::Right { a.right() } else { a.x - b.w };
        let keep = MIN_SHARED.min(a.h).min(b.h);
        out.y = (a.y + mark_a - mark_b).clamp(a.y - b.h + keep, a.bottom() - keep);
    } else {
        out.y = if side == Side::Below { a.bottom() } else { a.y - b.h };
        let keep = MIN_SHARED.min(a.w).min(b.w);
        out.x = (a.x + mark_a - mark_b).clamp(a.x - b.w + keep, a.right() - keep);
    }
    out
}

fn touches(a: Rect, b: Rect) -> bool {
    side_of(a, b).is_some()
}

fn overlaps(a: Rect, b: Rect) -> bool {
    overlap(a.x, a.right(), b.x, b.right()) > 0 && overlap(a.y, a.bottom(), b.y, b.bottom()) > 0
}

/// Why a layout must not be applied, or `None` when it is usable: no display on top of another, and every display
/// reachable from the first across shared edges (Windows would move an island itself, somewhere unexpected).
pub fn problem(layout: &[Rect]) -> Option<&'static str> {
    if layout.iter().any(|r| r.w <= 0 || r.h <= 0) {
        return Some("a display has no size");
    }
    for (i, a) in layout.iter().enumerate() {
        if layout[i + 1..].iter().any(|b| overlaps(*a, *b)) {
            return Some("two displays would overlap");
        }
    }
    let mut reached = vec![false; layout.len()];
    let mut queue = vec![0usize];
    while let Some(i) = queue.pop() {
        if i >= layout.len() || std::mem::replace(&mut reached[i], true) {
            continue;
        }
        queue.extend((0..layout.len()).filter(|&j| !reached[j] && touches(layout[i], layout[j])));
    }
    if reached.iter().any(|r| !r) {
        return Some("a display would be left apart from the others");
    }
    None
}

/// The whole layout after sliding display `b` into line with display `a`, the main display (index `primary`) kept
/// at 0,0 as Windows requires. `Err` when the pair does not share an edge or the result is not usable.
pub fn plan(layout: &[Rect], a: usize, b: usize, primary: usize, mark_a: i32, mark_b: i32) -> Result<Vec<Rect>, &'static str> {
    if a == b || a >= layout.len() || b >= layout.len() || primary >= layout.len() {
        return Err("unknown display");
    }
    let side = side_of(layout[a], layout[b]).ok_or("these two displays do not share an edge")?;
    let mut next = layout.to_vec();
    next[b] = aligned(layout[a], layout[b], side, mark_a, mark_b);
    let (ox, oy) = (next[primary].x, next[primary].y);
    for r in &mut next {
        r.x -= ox;
        r.y -= oy;
    }
    match problem(&next) {
        Some(why) => Err(why),
        None => Ok(next),
    }
}

/// The two guide lines shown while lining up: one on each display, each starting at the shared edge at its own mark
/// and running a sixth of its display's width (or height) into it, `thick` px thick. He nudges one until both look
/// like a single straight line across the bezels.
pub fn guides(a: Rect, b: Rect, side: Side, mark_a: i32, mark_b: i32, thick: i32) -> [Rect; 2] {
    let line = |r: Rect, mark: i32, toward: Side| -> Rect {
        if toward.sideways() {
            let len = (r.w / 6).max(160).min(r.w);
            let x = if toward == Side::Right { r.right() - len } else { r.x };
            Rect { x, y: (r.y + mark - thick / 2).clamp(r.y, r.bottom() - thick), w: len, h: thick }
        } else {
            let len = (r.h / 6).max(160).min(r.h);
            let y = if toward == Side::Below { r.bottom() - len } else { r.y };
            Rect { x: (r.x + mark - thick / 2).clamp(r.x, r.right() - thick), y, w: thick, h: len }
        }
    };
    let back = match side {
        Side::Right => Side::Left,
        Side::Left => Side::Right,
        Side::Below => Side::Above,
        Side::Above => Side::Below,
    };
    [line(a, mark_a, side), line(b, mark_b, back)]
}

/// Marks to start from: the middle of the stretch of edge the two displays share now (both lines at one height, so
/// applying them unchanged moves nothing).
pub fn start_marks(a: Rect, b: Rect, side: Side) -> (i32, i32) {
    let mid = if side.sideways() { (a.y.max(b.y) + a.bottom().min(b.bottom())) / 2 } else { (a.x.max(b.x) + a.right().min(b.right())) / 2 };
    if side.sideways() { (mid - a.y, mid - b.y) } else { (mid - a.x, mid - b.x) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Rect = Rect { x: 0, y: 0, w: 2560, h: 1600 };
    const WIDE: Rect = Rect { x: 2560, y: 0, w: 3440, h: 1440 };

    #[test]
    fn the_side_is_read_from_the_shared_edge() {
        assert_eq!(side_of(LAPTOP, WIDE), Some(Side::Right));
        assert_eq!(side_of(WIDE, LAPTOP), Some(Side::Left));
        let below = Rect { x: 400, y: 1600, w: 1920, h: 1080 };
        assert_eq!(side_of(LAPTOP, below), Some(Side::Below));
        assert_eq!(side_of(below, LAPTOP), Some(Side::Above));
        // A corner, a gap: no edge to cross.
        assert_eq!(side_of(LAPTOP, Rect { x: 2560, y: 1600, w: 100, h: 100 }), None);
        assert_eq!(side_of(LAPTOP, Rect { x: 2600, y: 0, w: 100, h: 100 }), None);
    }

    #[test]
    fn the_two_marks_meet_after_the_slide() {
        // The same physical height is pixel 900 on the laptop and pixel 300 on the monitor.
        let moved = aligned(LAPTOP, WIDE, Side::Right, 900, 300);
        assert_eq!(moved, Rect { x: 2560, y: 600, w: 3440, h: 1440 });
        assert_eq!(LAPTOP.y + 900, moved.y + 300);
        // Below: the marks are x positions.
        let below = Rect { x: 0, y: 1600, w: 1920, h: 1080 };
        let moved = aligned(LAPTOP, below, Side::Below, 1280, 960);
        assert_eq!((moved.x, moved.y), (320, 1600));
        // On the left the display stays flush with its own width.
        let moved = aligned(WIDE, LAPTOP, Side::Left, 300, 900);
        assert_eq!((moved.x, moved.y), (2560 - 2560, -600));
    }

    #[test]
    fn a_slide_never_takes_the_displays_apart() {
        // Marks that would push the monitor entirely below the laptop: stopped with 120 px still shared.
        let moved = aligned(LAPTOP, WIDE, Side::Right, 1599, -5000);
        assert_eq!(moved.y, 1600 - MIN_SHARED);
        assert_eq!(side_of(LAPTOP, moved), Some(Side::Right));
        let moved = aligned(LAPTOP, WIDE, Side::Right, 0, 9000);
        assert_eq!(moved.y, -1440 + MIN_SHARED);
        assert_eq!(side_of(LAPTOP, moved), Some(Side::Right));
    }

    #[test]
    fn a_plan_keeps_the_main_display_at_the_origin() {
        // The monitor is the main display; the laptop is slid, so everything is re-based on the monitor.
        let layout = [Rect { x: -2560, y: 0, w: 2560, h: 1600 }, Rect { x: 0, y: 0, w: 3440, h: 1440 }];
        let next = plan(&layout, 1, 0, 1, 300, 900).unwrap();
        assert_eq!(next[1], Rect { x: 0, y: 0, w: 3440, h: 1440 });
        assert_eq!(next[0], Rect { x: -2560, y: -600, w: 2560, h: 1600 });
        // Sliding the main display itself moves the other one instead, seen from Windows.
        let next = plan(&layout, 0, 1, 1, 900, 300).unwrap();
        assert_eq!(next[1], Rect { x: 0, y: 0, w: 3440, h: 1440 });
        assert_eq!(next[0], Rect { x: -2560, y: -600, w: 2560, h: 1600 });
    }

    #[test]
    fn a_plan_that_breaks_a_third_display_is_refused() {
        // A portrait display on the right of the wide one.
        let portrait = Rect { x: 6000, y: 0, w: 2160, h: 3840 };
        let layout = [LAPTOP, WIDE, portrait];
        assert_eq!(problem(&layout), None);
        // Sliding the portrait display along the wide one moves only it.
        let next = plan(&layout, 1, 2, 0, 700, 2000).unwrap();
        assert_eq!(next[2], Rect { x: 6000, y: -1300, w: 2160, h: 3840 });
        // A small display hangs under the wide one. Sliding the wide one far up the laptop's edge would leave the
        // small one touching nothing: refused, nothing is applied.
        let hanging = [LAPTOP, WIDE, Rect { x: 5000, y: 1440, w: 1000, h: 1000 }];
        assert_eq!(problem(&hanging), None);
        assert_eq!(plan(&hanging, 0, 1, 0, 0, 5000).err(), Some("a display would be left apart from the others"));
        assert_eq!(problem(&[LAPTOP, Rect { x: 100, y: 100, w: 500, h: 500 }]), Some("two displays would overlap"));
        assert_eq!(problem(&[LAPTOP, Rect { x: 9000, y: 0, w: 500, h: 500 }]), Some("a display would be left apart from the others"));
        assert_eq!(plan(&layout, 0, 2, 0, 0, 0).err(), Some("these two displays do not share an edge"));
    }

    #[test]
    fn the_guides_start_at_the_shared_edge_on_both_displays() {
        let (ma, mb) = start_marks(LAPTOP, WIDE, Side::Right);
        assert_eq!((ma, mb), (720, 720));
        // Unchanged start marks move nothing.
        assert_eq!(aligned(LAPTOP, WIDE, Side::Right, ma, mb), WIDE);
        let [ga, gb] = guides(LAPTOP, WIDE, Side::Right, 900, 300, 6);
        // On the laptop the line ends at its right edge; on the monitor it starts at its left edge.
        assert_eq!(ga, Rect { x: 2560 - 426, y: 897, w: 426, h: 6 });
        assert_eq!(gb, Rect { x: 2560, y: 297, w: 573, h: 6 });
        // Below: vertical lines meeting at the laptop's bottom edge.
        let below = Rect { x: 320, y: 1600, w: 1920, h: 1080 };
        let [ga, gb] = guides(LAPTOP, below, Side::Below, 1280, 960, 6);
        assert_eq!(ga, Rect { x: 1277, y: 1600 - 266, w: 6, h: 266 });
        assert_eq!(gb, Rect { x: 1277, y: 1600, w: 6, h: 180 });
        // A mark at the very end keeps the whole line on its display.
        let [ga, _] = guides(LAPTOP, WIDE, Side::Right, 1600, 0, 6);
        assert_eq!(ga.y + ga.h, 1600);
    }
}
