//! Where windows go that are put beside each other: the layouts to choose from, quarters of
//! halves, what a window does whose neighbour is resized, and which ones were put up
//! together. Only arithmetic; [`crate::snapping`] moves the windows.

use crow_config::zones::{Place, WHOLE};
use crow_win32::PxRect;

use crate::drag_snap::Zone;

/// Part of a display's work area: how far from the left and the top, and how wide and high,
/// 0 to 1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Part {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub type Layout = Vec<Part>;

const fn part(x: f32, y: f32, w: f32, h: f32) -> Part {
    Part { x, y, w, h }
}

impl Part {
    /// Its pixels. Parts that share an edge share it here too.
    pub fn of(self, work: PxRect) -> PxRect {
        let x = |v: f32| work.left + (v * work.width() as f32).round() as i32;
        let y = |v: f32| work.top + (v * work.height() as f32).round() as i32;
        PxRect {
            left: x(self.x),
            top: y(self.y),
            right: x(self.x + self.w),
            bottom: y(self.y + self.h),
        }
    }
}

impl From<Place> for Part {
    fn from(p: Place) -> Self {
        let f = |v: u16| f32::from(v) / f32::from(WHOLE);
        part(f(p.x), f(p.y), f(p.w), f(p.h))
    }
}

/// The layouts for a work area so large, in DIPs, and the user's own one last.
pub fn layouts(size: (f32, f32), own: &[Place]) -> Vec<Layout> {
    const THIRD: f32 = 1.0 / 3.0;
    let quarters = vec![
        part(0.0, 0.0, 0.5, 0.5),
        part(0.5, 0.0, 0.5, 0.5),
        part(0.0, 0.5, 0.5, 0.5),
        part(0.5, 0.5, 0.5, 0.5),
    ];
    let columns = |at: &[f32]| -> Layout {
        at.windows(2)
            .map(|w| part(w[0], 0.0, w[1] - w[0], 1.0))
            .collect()
    };
    let rows = |at: &[f32]| -> Layout {
        at.windows(2)
            .map(|w| part(0.0, w[0], 1.0, w[1] - w[0]))
            .collect()
    };
    let mut all = if size.0 < size.1 {
        vec![
            rows(&[0.0, 0.5, 1.0]),
            rows(&[0.0, 0.6, 1.0]),
            rows(&[0.0, THIRD, 2.0 * THIRD, 1.0]),
            quarters,
        ]
    } else {
        let mut v = vec![columns(&[0.0, 0.5, 1.0]), columns(&[0.0, 0.6, 1.0])];
        if size.0 >= 1600.0 {
            v.push(columns(&[0.0, THIRD, 2.0 * THIRD, 1.0]));
        }
        v.push(vec![
            part(0.0, 0.0, 0.5, 1.0),
            part(0.5, 0.0, 0.5, 0.5),
            part(0.5, 0.5, 0.5, 0.5),
        ]);
        v.push(quarters);
        if size.0 >= 1600.0 {
            v.push(columns(&[0.0, 0.25, 0.75, 1.0]));
        }
        if size.0 >= 2500.0 {
            v.push(columns(&[0.0, 0.25, 0.5, 0.75, 1.0]));
        }
        v
    };
    if !own.is_empty() {
        all.push(own.iter().map(|p| Part::from(*p)).collect());
    }
    all
}

/// Two rectangles are the same, but for a few pixels.
pub fn close(a: PxRect, b: PxRect) -> bool {
    const SLACK: i32 = 4;
    (a.left - b.left).abs() <= SLACK
        && (a.top - b.top).abs() <= SLACK
        && (a.right - b.right).abs() <= SLACK
        && (a.bottom - b.bottom).abs() <= SLACK
}

pub fn overlap(a: PxRect, b: PxRect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// The halves and quarters that leave nothing of the display free with `zone`.
pub fn rest(zone: Zone, work: PxRect) -> Vec<PxRect> {
    use Zone::*;
    let zones: &[Zone] = match zone {
        Left => &[Right],
        Right => &[Left],
        TopLeft => &[TopRight, BottomLeft, BottomRight],
        TopRight => &[TopLeft, BottomLeft, BottomRight],
        BottomLeft => &[TopLeft, TopRight, BottomRight],
        BottomRight => &[TopLeft, TopRight, BottomLeft],
        Full | Exact(_) => &[],
    };
    zones.iter().map(|z| z.rect(work)).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// Where Win and an arrow take a window from a half or a quarter, with quarters; `None`:
/// where they do without.
pub fn quarter(from: Zone, arrow: Arrow) -> Option<Zone> {
    use Zone::*;
    Some(match (from, arrow) {
        (Left, Arrow::Up) => TopLeft,
        (Left, Arrow::Down) => BottomLeft,
        (Right, Arrow::Up) => TopRight,
        (Right, Arrow::Down) => BottomRight,
        (TopLeft, Arrow::Down) | (BottomLeft, Arrow::Up) => Left,
        (TopRight, Arrow::Down) | (BottomRight, Arrow::Up) => Right,
        (TopLeft, Arrow::Right) => TopRight,
        (TopRight, Arrow::Left) => TopLeft,
        (BottomLeft, Arrow::Right) => BottomRight,
        (BottomRight, Arrow::Left) => BottomLeft,
        _ => return None,
    })
}

/// The half or quarter a window's visible `frame` fills.
pub fn zone_of(frame: PxRect, work: PxRect) -> Option<Zone> {
    use Zone::*;
    [Left, Right, TopLeft, TopRight, BottomLeft, BottomRight]
        .into_iter()
        .find(|z| close(z.rect(work), frame))
}

/// What becomes of the windows beside one that was resized from `old` to `new`: an edge of
/// it that moved takes the edges of the others along that were in line with it. A window
/// that would get smaller than `least` stays.
pub fn give_way<W: Copy>(
    old: PxRect,
    new: PxRect,
    others: &[(W, PxRect)],
    least: (i32, i32),
) -> Vec<(W, PxRect)> {
    const SLACK: i32 = 8;
    let follow = |edge: &mut i32, lines: [(i32, i32); 2]| {
        let was = *edge;
        for (from, to) in lines {
            if from != to && (was - from).abs() <= SLACK {
                *edge = to;
            }
        }
    };
    let (x, y) = (
        [(old.left, new.left), (old.right, new.right)],
        [(old.top, new.top), (old.bottom, new.bottom)],
    );
    let moved = others.iter().map(|&(w, was)| {
        let mut r = was;
        follow(&mut r.left, x);
        follow(&mut r.right, x);
        follow(&mut r.top, y);
        follow(&mut r.bottom, y);
        (w, was, r)
    });
    moved
        .filter(|(_, was, r)| r != was && r.width() >= least.0 && r.height() >= least.1)
        .map(|(w, _, r)| (w, r))
        .collect()
}

/// Windows that were put somewhere, and which ones beside each other.
#[derive(Debug)]
pub struct Groups<W> {
    /// The display's work area, and who is where on it. The newest last.
    all: Vec<(PxRect, Vec<(W, PxRect)>)>,
}

impl<W> Default for Groups<W> {
    fn default() -> Self {
        Self { all: Vec::new() }
    }
}

impl<W: Copy + PartialEq> Groups<W> {
    /// A window was put at `at`. `there` says whether another one still is where it was put.
    pub fn put(&mut self, w: W, at: PxRect, work: PxRect, there: impl Fn(W, PxRect) -> bool) {
        self.forget(w);
        let fits = |g: &(PxRect, Vec<(W, PxRect)>)| {
            g.0 == work && g.1.iter().all(|(o, r)| there(*o, *r) && !overlap(*r, at))
        };
        match self.all.iter().rposition(fits) {
            Some(i) => {
                let mut g = self.all.remove(i);
                g.1.push((w, at));
                self.all.push(g);
            }
            None => self.all.push((work, vec![(w, at)])),
        }
    }

    pub fn forget(&mut self, w: W) {
        for (_, g) in &mut self.all {
            g.retain(|(o, _)| *o != w);
        }
        self.all.retain(|(_, g)| !g.is_empty());
    }

    /// Where a window was put.
    pub fn place(&self, w: W) -> Option<PxRect> {
        let mut all = self.all.iter().flat_map(|(_, g)| g);
        all.find(|(o, _)| *o == w).map(|(_, r)| *r)
    }

    /// A window that was put somewhere is at `at` now.
    pub fn moved(&mut self, w: W, at: PxRect) {
        for (_, g) in &mut self.all {
            for m in g.iter_mut().filter(|(o, _)| *o == w) {
                m.1 = at;
            }
        }
    }

    /// The windows beside `w`.
    pub fn beside(&self, w: W) -> Vec<(W, PxRect)> {
        let group = self
            .all
            .iter()
            .find(|(_, g)| g.iter().any(|(o, _)| *o == w));
        let all = group.into_iter().flat_map(|(_, g)| g.iter().copied());
        all.filter(|(o, _)| *o != w).collect()
    }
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

    const WORK: PxRect = PxRect {
        left: 2560,
        top: 0,
        right: 5120,
        bottom: 1376,
    };

    #[test]
    fn layouts_fill_the_display() {
        for size in [(1280.0, 700.0), (2560.0, 1400.0), (3840.0, 1500.0)] {
            for (n, l) in layouts(size, &[]).iter().enumerate() {
                let px: Vec<PxRect> = l.iter().map(|p| p.of(WORK)).collect();
                let area: i32 = px.iter().map(|r| r.width() * r.height()).sum();
                assert_eq!(area, WORK.width() * WORK.height(), "{size:?} {n}");
                for (i, a) in px.iter().enumerate() {
                    assert!(px[i + 1..].iter().all(|b| !overlap(*a, *b)));
                }
            }
        }
        assert!(layouts((1280.0, 700.0), &[]).len() < layouts((2560.0, 1400.0), &[]).len());
        // An upright display gets rows first.
        let tall = layouts((1080.0, 1900.0), &[]);
        assert_eq!(tall[0][1], part(0.0, 0.5, 1.0, 0.5));
        let own = [Place::new(2500, 0, 5000, 10000).unwrap()];
        let all = layouts((1280.0, 700.0), &own);
        assert_eq!(all.last().unwrap()[0].of(WORK), r(3200, 0, 4480, 1376));
    }

    #[test]
    fn halves_and_quarters() {
        use Zone::*;
        assert_eq!(quarter(Left, Arrow::Up), Some(TopLeft));
        assert_eq!(quarter(TopLeft, Arrow::Right), Some(TopRight));
        assert_eq!(quarter(TopRight, Arrow::Down), Some(Right));
        assert_eq!(quarter(TopLeft, Arrow::Up), None);
        assert_eq!(quarter(Left, Arrow::Right), None);
        assert_eq!(
            zone_of(r(2560, 1, 3841, 688), WORK),
            Some(TopLeft),
            "a pixel off"
        );
        assert_eq!(zone_of(r(2570, 100, 3841, 688), WORK), None);
        let free = rest(BottomRight, WORK);
        assert_eq!(free.len(), 3);
        assert_eq!(rest(Left, WORK), [Right.rect(WORK)]);
        assert!(rest(Full, WORK).is_empty());
    }

    #[test]
    fn neighbours_give_way() {
        let (left, right) = (r(0, 0, 500, 1000), r(500, 0, 1000, 1000));
        let wider = r(0, 0, 600, 1000);
        let least = (200, 100);
        assert_eq!(
            give_way(left, wider, &[(2, right)], least),
            [(2, r(600, 0, 1000, 1000))]
        );
        assert_eq!(
            give_way(right, r(400, 0, 1000, 1000), &[(1, left)], least),
            [(1, r(0, 0, 400, 1000))]
        );
        // Not smaller than it may be.
        assert!(give_way(left, r(0, 0, 900, 1000), &[(2, right)], least).is_empty());
        // A window far from the edge has nothing to do with it.
        assert!(give_way(left, wider, &[(3, r(700, 0, 1000, 1000))], least).is_empty());
        // Quarters: the line between left and right moves for all of them.
        let (tl, tr) = (r(0, 0, 500, 500), r(500, 0, 1000, 500));
        let (bl, br) = (r(0, 500, 500, 1000), r(500, 500, 1000, 1000));
        let got = give_way(tl, r(0, 0, 600, 500), &[(1, tr), (2, bl), (3, br)], least);
        assert_eq!(got[0], (1, r(600, 0, 1000, 500)));
        assert_eq!(got[1], (2, r(0, 500, 600, 1000)));
        assert_eq!(got[2], (3, r(600, 500, 1000, 1000)));
        let got = give_way(tl, r(0, 0, 500, 600), &[(1, tr), (2, bl)], least);
        assert_eq!(
            got,
            [(1, r(500, 0, 1000, 600)), (2, r(0, 600, 500, 1000))]
        );
    }

    #[test]
    fn windows_put_beside_each_other_are_a_group() {
        let (left, right) = (Zone::Left.rect(WORK), Zone::Right.rect(WORK));
        let mut g = Groups::default();
        let all = |_, _| true;
        g.put(1, left, WORK, all);
        g.put(2, right, WORK, all);
        assert_eq!(g.beside(1), [(2, right)]);
        // Over one of them: a group of its own.
        g.put(3, left, WORK, all);
        assert!(g.beside(3).is_empty());
        // The right one goes to the newer one.
        g.put(2, right, WORK, all);
        assert_eq!(g.beside(3), [(2, right)]);
        assert!(g.beside(1).is_empty());
        // One that went elsewhere is no neighbour.
        g.put(4, right, WORK, |w, _| w != 3);
        assert_eq!(g.beside(4), [(1, left)]);
        g.forget(4);
        assert!(g.beside(1).is_empty() && g.place(4).is_none());
        g.moved(1, right);
        assert_eq!(g.place(1), Some(right));
        // On another display.
        g.put(5, Zone::Left.rect(WORK), r(0, 0, 2560, 1376), all);
        assert!(g.beside(5).is_empty());
    }
}
