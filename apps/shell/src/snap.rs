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

/// The visible frame a maximized window now at `window` will have, as far as its borders go,
/// when it isn't maximized: none on top, the others a pixel less than now.
pub fn unmaximized(window: PxRect, frame: PxRect) -> PxRect {
    let less = |border: i32| (border - 1).max(0);
    PxRect {
        left: window.left + less(frame.left - window.left),
        top: window.top,
        right: window.right - less(window.right - frame.right),
        bottom: window.bottom - less(window.bottom - frame.bottom),
    }
}

/// Where a window goes that was put somewhere and is dragged away: as large again as it was
/// `before`. `now` is where it was dragged to, `x` where the pointer is, which stays as far
/// along the title bar as it was.
pub fn let_go(now: PxRect, before: PxRect, x: i32) -> PxRect {
    let along = f64::from((x - now.left).clamp(0, now.width())) / f64::from(now.width().max(1));
    let left = x - (along * f64::from(before.width())).round() as i32;
    PxRect {
        left,
        top: now.top,
        right: left + before.width(),
        bottom: now.top + before.height(),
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

/// `frame` (a window's visible rectangle) carried from one display's work area to another's:
/// the same size where it fits, as far along and down the free space as it was.
pub fn carried(frame: PxRect, from: PxRect, to: PxRect) -> PxRect {
    let axis = |at: i32, size: i32, (f0, f): (i32, i32), (t0, t): (i32, i32)| {
        let new = size.min(t);
        let (free, room) = (f - size, t - new);
        let part = if free > 0 {
            f64::from((at - f0).clamp(0, free)) / f64::from(free)
        } else {
            0.0
        };
        let start = t0 + (f64::from(room) * part).round() as i32;
        (start, start + new)
    };
    let (left, right) = axis(
        frame.left,
        frame.width(),
        (from.left, from.width()),
        (to.left, to.width()),
    );
    let (top, bottom) = axis(
        frame.top,
        frame.height(),
        (from.top, from.height()),
        (to.top, to.height()),
    );
    PxRect {
        left,
        top,
        right,
        bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of a window on Windows 11, maximized and not.
    #[test]
    fn a_maximized_window_is_put_where_its_title_bar_is_seen() {
        let r = |left, top, right, bottom| PxRect {
            left,
            top,
            right,
            bottom,
        };
        let (window, frame) = (r(-8, -8, 2568, 1384), r(0, 0, 2560, 1376));
        let half = r(0, 0, 1280, 1376);
        let at = outer(half, window, unmaximized(window, frame));
        assert_eq!(at, r(-7, 0, 1287, 1383));
        // Without borders of Windows'.
        let at = outer(half, frame, unmaximized(frame, frame));
        assert_eq!(at, half);
    }

    #[test]
    fn a_window_let_go_stays_under_the_pointer() {
        let r = |left, right| PxRect {
            left,
            top: 50,
            right,
            bottom: 900,
        };
        let before = PxRect {
            left: 10,
            top: 10,
            right: 410,
            bottom: 310,
        };
        // In the middle of the title bar it stays in the middle.
        let at = let_go(r(100, 1300), before, 700);
        assert_eq!((at.left, at.right, at.top, at.bottom), (500, 900, 50, 350));
        assert_eq!(let_go(r(100, 1300), before, 1300).right, 1300);
        assert_eq!(let_go(r(100, 1300), before, 0).left, 0);
    }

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
    fn carries_windows_between_displays() {
        let (a, b) = (r(0, 0, 2560, 1400), r(2560, 200, 4480, 1240));
        // In the corner: in the corner there.
        let w = r(1960, 1000, 2560, 1400);
        assert_eq!(carried(w, a, b), r(3880, 840, 4480, 1240));
        // In the middle, and there and back again.
        let w = r(980, 500, 1580, 900);
        let there = carried(w, a, b);
        assert_eq!(there, r(3220, 520, 3820, 920));
        assert_eq!(carried(there, b, a), w);
        // Larger than the other display: as large as it.
        assert_eq!(carried(a, a, b), b);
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
