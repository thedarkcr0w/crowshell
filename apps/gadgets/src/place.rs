//! Where gadgets are. A place is kept as the distance from the nearest edges of its display,
//! so it survives a change of resolution; a gadget of a display that is gone waits on the
//! main one. While it is moved, a gadget snaps to the edges and to other gadgets.

use crow_win32::{PxRect, monitor};

/// How close, in pixels, something must come to snap.
const REACH: i32 = 12;
/// The space kept to the edges and between gadgets.
pub const GAP: i32 = 12;

/// A display.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Screen {
    pub name: String,
    pub whole: PxRect,
    /// Without the dock.
    pub work: PxRect,
}

/// Every display, the main one first. In checks (`CROWSHELL_TEST_MONITOR=secondary`), only
/// the ones that are not the user's main one.
pub fn screens() -> Vec<Screen> {
    let test = std::env::var("CROWSHELL_TEST_MONITOR").is_ok_and(|v| v == "secondary");
    monitor::named()
        .into_iter()
        .filter(|m| !test || !m.primary)
        .map(|m| Screen {
            name: m.name,
            whole: m.rects.monitor,
            work: m.rects.work,
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Place {
    display: String,
    /// The distance is from the right edge, not the left.
    right: bool,
    dx: i32,
    /// From the bottom edge, not the top.
    bottom: bool,
    dy: i32,
}

pub fn rect_at((x, y): (i32, i32), (w, h): (i32, i32)) -> PxRect {
    PxRect {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// The display a point is on, or the nearest one.
pub fn screen_at(screens: &[Screen], x: i32, y: i32) -> Option<&Screen> {
    screens.iter().min_by_key(|s| {
        let r = s.whole;
        let dx = i64::from((r.left - x).max(x - r.right + 1).max(0));
        let dy = i64::from((r.top - y).max(y - r.bottom + 1).max(0));
        dx * dx + dy * dy
    })
}

impl Place {
    /// The place of a gadget that is at `body`.
    pub fn of(body: PxRect, screens: &[Screen]) -> Option<Self> {
        let center = ((body.left + body.right) / 2, (body.top + body.bottom) / 2);
        let s = screen_at(screens, center.0, center.1)?;
        let (l, r) = (body.left - s.work.left, s.work.right - body.right);
        let (t, b) = (body.top - s.work.top, s.work.bottom - body.bottom);
        Some(Self {
            display: s.name.clone(),
            right: r < l,
            dx: l.min(r),
            bottom: b < t,
            dy: t.min(b),
        })
    }

    /// Where the top left corner of a gadget of this size goes.
    pub fn resolve(&self, (w, h): (i32, i32), screens: &[Screen]) -> Option<(i32, i32)> {
        let s = screens
            .iter()
            .find(|s| s.name == self.display)
            .or_else(|| screens.first())?;
        let x = if self.right {
            s.work.right - self.dx - w
        } else {
            s.work.left + self.dx
        };
        let y = if self.bottom {
            s.work.bottom - self.dy - h
        } else {
            s.work.top + self.dy
        };
        let r = s.whole;
        Some((
            x.min(r.right - w).max(r.left),
            y.min(r.bottom - h).max(r.top),
        ))
    }

    pub fn to_text(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.display,
            if self.right { "right" } else { "left" },
            self.dx,
            if self.bottom { "bottom" } else { "top" },
            self.dy
        )
    }

    pub fn parse(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('|').collect();
        let [display, h, dx, v, dy] = p[..] else {
            return None;
        };
        Some(Self {
            display: display.into(),
            right: match h {
                "right" => true,
                "left" => false,
                _ => return None,
            },
            dx: dx.parse().ok()?,
            bottom: match v {
                "bottom" => true,
                "top" => false,
                _ => return None,
            },
            dy: dy.parse().ok()?,
        })
    }
}

/// The way to the nearest of some lines, if one is in reach.
fn pull(lines: Vec<(i32, i32)>) -> i32 {
    lines
        .into_iter()
        .map(|(is, wants)| wants - is)
        .filter(|d| d.abs() <= REACH)
        .min_by_key(|d| d.abs())
        .unwrap_or(0)
}

/// Where a gadget that is moved to `b` snaps to: the edges of its display, and other gadgets'
/// edges (beside them with a gap, or in line).
pub fn snap(b: PxRect, screens: &[Screen], others: &[PxRect]) -> (i32, i32) {
    let center = ((b.left + b.right) / 2, (b.top + b.bottom) / 2);
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    if let Some(s) = screen_at(screens, center.0, center.1) {
        let w = s.work;
        xs.extend([(b.left, w.left + GAP), (b.right, w.right - GAP)]);
        ys.extend([(b.top, w.top + GAP), (b.bottom, w.bottom - GAP)]);
    }
    for o in others {
        // Only gadgets that are near in the other direction.
        if b.top < o.bottom + 2 * GAP && b.bottom > o.top - 2 * GAP {
            xs.extend([(b.left, o.right + GAP), (b.right, o.left - GAP)]);
        }
        if b.left < o.right + 2 * GAP && b.right > o.left - 2 * GAP {
            ys.extend([(b.top, o.bottom + GAP), (b.bottom, o.top - GAP)]);
        }
        let near = b.left < o.right + 160
            && b.right > o.left - 160
            && b.top < o.bottom + 160
            && b.bottom > o.top - 160;
        if near {
            xs.extend([(b.left, o.left), (b.right, o.right)]);
            ys.extend([(b.top, o.top), (b.bottom, o.bottom)]);
        }
    }
    (b.left + pull(xs), b.top + pull(ys))
}

fn overlap(a: PxRect, b: PxRect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// A free place for a new gadget: down from the top right corner, then in the next column to
/// the left, as Windows 7's sidebar.
pub fn free(size: (i32, i32), s: &Screen, others: &[PxRect]) -> (i32, i32) {
    column(size, s, others, false)
}

/// [`free`], at the display's left edge or its right one.
pub fn column((w, h): (i32, i32), s: &Screen, others: &[PxRect], left: bool) -> (i32, i32) {
    if left {
        // The same, seen in a mirror.
        let mirror = |r: PxRect| PxRect {
            left: -r.right,
            right: -r.left,
            ..r
        };
        let there = Screen {
            name: String::new(),
            whole: mirror(s.whole),
            work: mirror(s.work),
        };
        let others: Vec<PxRect> = others.iter().map(|o| mirror(*o)).collect();
        let (x, y) = column((w, h), &there, &others, false);
        return (-x - w, y);
    }
    let mut right = s.work.right - 2 * GAP;
    while right - w >= s.work.left {
        let mut y = s.work.top + 2 * GAP;
        let mut widest = w;
        while y + h <= s.work.bottom {
            let here = rect_at((right - w, y), (w, h));
            match others.iter().find(|o| overlap(here, **o)) {
                None => return (here.left, here.top),
                Some(o) => {
                    y = o.bottom + GAP;
                    widest = widest.max(right - o.left);
                }
            }
        }
        right -= widest + GAP;
    }
    (s.work.right - 2 * GAP - w, s.work.top + 2 * GAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, left: i32, w: i32, h: i32) -> Screen {
        Screen {
            name: name.into(),
            whole: rect_at((left, 0), (w, h)),
            work: rect_at((left, 0), (w, h - 60)),
        }
    }

    #[test]
    fn keeps_to_its_edges_when_the_resolution_changes() {
        let before = [screen("a", 0, 2560, 1440), screen("b", 2560, 2560, 1440)];
        let body = rect_at((4900, 1200), (200, 150));
        let p = Place::of(body, &before).unwrap();
        assert_eq!(p.resolve((200, 150), &before), Some((4900, 1200)));
        let after = [screen("a", 0, 2560, 1440), screen("b", 2560, 1920, 1080)];
        assert_eq!(
            p.resolve((200, 150), &after),
            Some((2560 + 1920 - 20 - 200, 1080 - 60 - 30 - 150))
        );
        // Its display is gone: on the main one, inside of it.
        let gone = [screen("a", 0, 800, 600)];
        assert_eq!(p.resolve((200, 150), &gone), Some((580, 360)));
        assert_eq!(Place::parse(&p.to_text()), Some(p));
    }

    #[test]
    fn snaps_to_edges_and_neighbours() {
        let s = [screen("a", 0, 1000, 800)];
        assert_eq!(snap(rect_at((6, 300), (100, 100)), &s, &[]), (GAP, 300));
        assert_eq!(snap(rect_at((400, 300), (100, 100)), &s, &[]), (400, 300));
        let o = rect_at((500, 100), (120, 100));
        // Below another one, in line with its left edge.
        assert_eq!(
            snap(rect_at((508, 206), (100, 100)), &s, &[o]),
            (500, 200 + GAP)
        );
    }

    #[test]
    fn new_ones_go_down_the_right_side() {
        let s = screen("a", 0, 1000, 360);
        let mut all = Vec::new();
        for _ in 0..3 {
            let at = free((100, 120), &s, &all);
            all.push(rect_at(at, (100, 120)));
        }
        assert_eq!((all[0].left, all[0].top), (876, 24));
        assert_eq!((all[1].left, all[1].top), (876, 24 + 120 + GAP));
        assert_eq!((all[2].left, all[2].top), (764, 24));
        assert_eq!(column((100, 120), &s, &all, true), (24, 24));
        let there = [rect_at((24, 24), (100, 120))];
        assert_eq!(column((100, 120), &s, &there, true), (24, 24 + 120 + GAP));
    }
}
