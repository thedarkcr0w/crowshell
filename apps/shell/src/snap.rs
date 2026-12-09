//! Window snapping geometry for Win+Left/Right/Up/Down, which Explorer provides and nothing
//! does once CrowShell is the shell. The dock takes these keys only when Explorer is not
//! running (`winkey::set_snap`), so with Explorer Windows' own Snap (and Snap Assist) stays.
//!
//! Rectangles are virtual-screen pixels. A window's rectangle includes invisible resize
//! borders; snapping aims the visible frame (DWM's extended frame bounds) at the target and
//! keeps the borders outside it, as Windows does.

use crow_win32::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// The left or right half of a work area (the right half takes the odd pixel).
pub fn half(work: PxRect, side: Side) -> PxRect {
    let mid = work.left + work.width() / 2;
    match side {
        Side::Left => PxRect { right: mid, ..work },
        Side::Right => PxRect { left: mid, ..work },
    }
}

/// The window rectangle that puts the visible `frame` of a window now at `window` onto
/// `target`.
pub fn outer(target: PxRect, window: PxRect, frame: PxRect) -> PxRect {
    PxRect {
        left: target.left - (frame.left - window.left),
        top: target.top - (frame.top - window.top),
        right: target.right + (window.right - frame.right),
        bottom: target.bottom + (window.bottom - frame.bottom),
    }
}

/// Which half of `work` the visible `frame` fills, if it fills one (within a few pixels).
pub fn snapped(frame: PxRect, work: PxRect) -> Option<Side> {
    const SLACK: i32 = 3;
    let close = |a: PxRect, b: PxRect| {
        (a.left - b.left).abs() <= SLACK
            && (a.top - b.top).abs() <= SLACK
            && (a.right - b.right).abs() <= SLACK
            && (a.bottom - b.bottom).abs() <= SLACK
    };
    [Side::Left, Side::Right]
        .into_iter()
        .find(|s| close(frame, half(work, *s)))
}

/// The monitor next to `from` on `side` (the nearest one whose rows overlap it).
pub fn neighbour(monitors: &[PxRect], from: PxRect, side: Side) -> Option<PxRect> {
    monitors
        .iter()
        .copied()
        .filter(|m| m.top < from.bottom && m.bottom > from.top)
        .filter(|m| match side {
            Side::Left => m.right <= from.left,
            Side::Right => m.left >= from.right,
        })
        .min_by_key(|m| match side {
            Side::Left => from.left - m.right,
            Side::Right => m.left - from.right,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn halves_and_borders() {
        let work = r(0, 0, 2561, 1380);
        assert_eq!(half(work, Side::Left), r(0, 0, 1280, 1380));
        assert_eq!(half(work, Side::Right), r(1280, 0, 2561, 1380));
        // A window with 7 px invisible borders on the sides and bottom.
        let window = r(93, 100, 1007, 707);
        let frame = r(100, 100, 1000, 700);
        let out = outer(half(work, Side::Left), window, frame);
        assert_eq!(out, r(-7, 0, 1287, 1387));
        assert_eq!(snapped(r(0, 0, 1280, 1380), work), Some(Side::Left));
        assert_eq!(snapped(r(1281, 1, 2560, 1380), work), Some(Side::Right));
        assert_eq!(snapped(frame, work), None);
    }

    #[test]
    fn finds_the_monitor_beside() {
        let a = r(0, 0, 2560, 1440);
        let b = r(2560, 200, 4480, 1280);
        let c = r(-1920, 0, 0, 1080);
        let all = [a, b, c];
        assert_eq!(neighbour(&all, a, Side::Right), Some(b));
        assert_eq!(neighbour(&all, a, Side::Left), Some(c));
        assert_eq!(neighbour(&all, b, Side::Right), None);
    }
}
