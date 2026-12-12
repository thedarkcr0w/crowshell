//! Free-form selection: an outline drawn with the mouse, and which pixels it holds.
//!
//! A pixel is inside when its centre is, by the nonzero rule: an outline that goes round a
//! place twice holds it as once, and one that crosses itself holds each of its loops. What is
//! drawn past the picture's edges goes along them.

use crow_render::Pixels;
use crow_win32::PxRect;

use crate::pixels::{Px, Turn};

/// How the inside of an outline that crosses itself is told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rule {
    /// Wherever the outline goes round: what Paint selects.
    NonZero,
    /// Where it goes round an odd number of times.
    #[cfg_attr(not(test), allow(dead_code))]
    EvenOdd,
}

/// What a free-form selection holds.
#[derive(Clone, Debug)]
pub struct Lasso {
    /// The smallest part of the picture that holds all of it.
    pub at: PxRect,
    /// One for each pixel of `at`, row by row: whether it is inside.
    pub inside: Vec<bool>,
    /// The outline, in pixels of the picture.
    pub points: Vec<(f32, f32)>,
}

impl Lasso {
    /// The pixels of a picture of `size` that an outline holds; none when it holds none.
    pub fn new(points: &[(f32, f32)], size: (u32, u32)) -> Option<Self> {
        Self::with(points, size, Rule::NonZero)
    }

    pub fn with(points: &[(f32, f32)], size: (u32, u32), rule: Rule) -> Option<Self> {
        if points.len() < 3 {
            return None;
        }
        let (w, h) = (size.0 as f32, size.1 as f32);
        let points: Vec<_> = points
            .iter()
            .filter(|p| p.0.is_finite() && p.1.is_finite())
            .map(|&(x, y)| (x.clamp(0.0, w), y.clamp(0.0, h)))
            .collect();
        let most = |f: fn(f32, f32) -> f32, i: fn(&(f32, f32)) -> f32, from: f32| {
            points.iter().map(i).fold(from, f)
        };
        let all = PxRect {
            left: most(f32::min, |p| p.0, w).floor() as i32,
            top: most(f32::min, |p| p.1, h).floor() as i32,
            right: most(f32::max, |p| p.0, 0.0).ceil() as i32,
            bottom: most(f32::max, |p| p.1, 0.0).ceil() as i32,
        };
        if all.width() <= 0 || all.height() <= 0 {
            return None;
        }
        let inside = fill(&points, all, rule);
        // Only as large as what is inside.
        let aw = all.width() as usize;
        let (mut l, mut t, mut r, mut b) = (aw, usize::MAX, 0, 0);
        for (y, row) in inside.chunks(aw).enumerate() {
            let Some(first) = row.iter().position(|i| *i) else {
                continue;
            };
            let last = row.iter().rposition(|i| *i).unwrap_or(first);
            (l, r) = (l.min(first), r.max(last + 1));
            (t, b) = (t.min(y), y + 1);
        }
        if r <= l || b <= t {
            return None;
        }
        let at = PxRect {
            left: all.left + l as i32,
            top: all.top + t as i32,
            right: all.left + r as i32,
            bottom: all.top + b as i32,
        };
        let inside = if at == all {
            inside
        } else {
            let rows = inside[t * aw..b * aw].chunks(aw);
            rows.flat_map(|row| &row[l..r]).copied().collect()
        };
        Some(Self { at, inside, points })
    }

    /// An outline given in parts of a rectangle (`unit`), put on a picture of `size`.
    pub fn placed(unit: &[(f32, f32)], at: crow_render::Rect, size: (u32, u32)) -> Option<Self> {
        let points: Vec<_> = unit
            .iter()
            .map(|(u, v)| (at.x + u * at.w, at.y + v * at.h))
            .collect();
        Self::new(&points, size)
    }

    /// Whether a pixel of the picture is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let a = self.at;
        if !(a.left..a.right).contains(&x) || !(a.top..a.bottom).contains(&y) {
            return false;
        }
        let i = (y - a.top) as usize * a.width() as usize + (x - a.left) as usize;
        self.inside.get(i).copied().unwrap_or(false)
    }

    /// The outline in parts of `at`'s width and height: what floats keeps, whatever its size.
    pub fn unit(&self) -> Vec<(f32, f32)> {
        let a = self.at;
        let (w, h) = (a.width().max(1) as f32, a.height().max(1) as f32);
        let (l, t) = (a.left as f32, a.top as f32);
        self.points
            .iter()
            .map(|(x, y)| ((x - l) / w, (y - t) / h))
            .collect()
    }

    /// Pixels of `at` (as read from the picture) that are not inside become `px`.
    pub fn outside_to(&self, p: &mut Pixels, px: Px) {
        for (q, i) in p.data.as_chunks_mut::<4>().0.iter_mut().zip(&self.inside) {
            if !i {
                *q = px;
            }
        }
    }

    /// Pixels of a whole picture that are inside become `px`.
    pub fn inside_to(&self, p: &mut Pixels, px: Px) {
        let (w, aw) = (p.width as usize, self.at.width() as usize);
        for (y, row) in self.inside.chunks(aw).enumerate() {
            let at = (self.at.top as usize + y) * w + self.at.left as usize;
            let Some(line) = p.data.get_mut(at * 4..(at + aw) * 4) else {
                continue;
            };
            for (q, i) in line.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                if *i {
                    *q = px;
                }
            }
        }
    }
}

/// Which pixels of `at` the outline holds, by the centres of the pixels.
pub fn fill(points: &[(f32, f32)], at: PxRect, rule: Rule) -> Vec<bool> {
    let (aw, ah) = (at.width().max(0) as usize, at.height().max(0) as usize);
    let mut inside = vec![false; aw * ah];
    // Where each edge crosses the middle of each row, and which way it goes.
    let mut rows: Vec<Vec<(f32, i32)>> = vec![Vec::new(); ah];
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        if a.1 == b.1 {
            continue;
        }
        let way = if b.1 > a.1 { 1 } else { -1 };
        let (lo, hi) = (a.1.min(b.1), a.1.max(b.1));
        // Rows whose middle is in [lo, hi): a corner is counted once.
        let first = ((lo - 0.5).ceil() as i32 - at.top).max(0);
        let last = ((hi - 0.5).ceil() as i32 - at.top).min(ah as i32);
        let k = (b.0 - a.0) / (b.1 - a.1);
        for r in first..last {
            let y = (at.top + r) as f32 + 0.5;
            rows[r as usize].push((a.0 + (y - a.1) * k, way));
        }
    }
    for (r, crossings) in rows.iter_mut().enumerate() {
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut round = 0;
        for pair in crossings.windows(2) {
            round += pair[0].1;
            let held = match rule {
                Rule::NonZero => round != 0,
                Rule::EvenOdd => round % 2 != 0,
            };
            if !held {
                continue;
            }
            // Pixels whose middle is in [from, to).
            let px = |x: f32| ((x - 0.5).ceil() as i32 - at.left).clamp(0, aw as i32) as usize;
            let (from, to) = (px(pair[0].0), px(pair[1].0));
            if to > from {
                inside[r * aw + from..r * aw + to].fill(true);
            }
        }
    }
    inside
}

/// An outline in parts of its rectangle, turned or mirrored as the pixels are
/// ([`crate::pixels::turned`]).
pub fn turned(unit: &[(f32, f32)], t: Turn) -> Vec<(f32, f32)> {
    unit.iter()
        .map(|&(u, v)| match t {
            Turn::Right => (1.0 - v, u),
            Turn::Left => (v, 1.0 - u),
            Turn::Half => (1.0 - u, 1.0 - v),
            Turn::Mirror => (1.0 - u, v),
            Turn::Flip => (u, 1.0 - v),
        })
        .collect()
}

/// An outline in parts of a rectangle of `w` by `h` pixels, slanted as the pixels are
/// ([`crate::pixels::slanted`], then [`crate::pixels::slanted_down`]).
pub fn slanted(unit: &[(f32, f32)], (w, h): (u32, u32), across: f32, down: f32) -> Vec<(f32, f32)> {
    let wide = crate::pixels::slanted_width(w, h, across);
    let high = crate::pixels::slanted_width(h, wide, down);
    let (ta, td) = (across.to_radians().tan(), down.to_radians().tan());
    let (w, h, wide, high) = (w as f32, h as f32, wide as f32, high as f32);
    let off = |along: f32, size: f32, t: f32| {
        if t >= 0.0 {
            (size - along) * t
        } else {
            along * -t
        }
    };
    unit.iter()
        .map(|&(u, v)| {
            let (x, y) = (u * w, v * h);
            let x = x + off(y, h, ta);
            let y = y + off(x, wide, td);
            (x / wide.max(1.0), y / high.max(1.0))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(l: &Lasso) -> Vec<String> {
        let w = l.at.width() as usize;
        let row = |r: &[bool]| r.iter().map(|i| if *i { '#' } else { '.' }).collect();
        l.inside.chunks(w).map(row).collect()
    }

    #[test]
    fn a_square_holds_the_pixels_whose_middle_it_holds() {
        let l = Lasso::new(&[(1.0, 1.0), (4.0, 1.0), (4.0, 3.0), (1.0, 3.0)], (10, 10)).unwrap();
        assert_eq!((l.at.left, l.at.top, l.at.right, l.at.bottom), (1, 1, 4, 3));
        assert!(l.inside.iter().all(|i| *i));
        assert!(l.contains(1, 1) && l.contains(3, 2));
        assert!(!l.contains(4, 2) && !l.contains(0, 0) && !l.contains(-5, 2));
        // A triangle: the corner away from the diagonal is out.
        let l = Lasso::new(&[(0.0, 0.0), (4.0, 0.0), (0.0, 4.0)], (10, 10)).unwrap();
        assert_eq!(rows(&l), ["###", "##.", "#.."]);
    }

    #[test]
    fn crossing_itself_and_going_round_twice() {
        // A five-pointed star drawn in one line: its middle is gone round twice.
        let star: Vec<_> = (0..5)
            .map(|i| {
                let a = (i as f32 * 144.0 - 90.0).to_radians();
                (50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin())
            })
            .collect();
        let nonzero = Lasso::with(&star, (100, 100), Rule::NonZero).unwrap();
        let even_odd = Lasso::with(&star, (100, 100), Rule::EvenOdd).unwrap();
        assert!(nonzero.contains(50, 50));
        assert!(!even_odd.contains(50, 50));
        // A point of the star is held by both.
        assert!(nonzero.contains(50, 15) && even_odd.contains(50, 15));
        // A square gone round twice is held as once.
        let sq = [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)];
        let twice: Vec<_> = sq.iter().chain(&sq).copied().collect();
        let l = Lasso::new(&twice, (100, 100)).unwrap();
        assert!(l.inside.iter().all(|i| *i) && l.inside.len() == 400);
        assert!(Lasso::with(&twice, (100, 100), Rule::EvenOdd).is_none());
        // A figure of eight: both of its loops.
        let eight = [(0.0, 0.0), (20.0, 20.0), (20.0, 0.0), (0.0, 20.0)];
        let l = Lasso::new(&eight, (100, 100)).unwrap();
        assert!(l.contains(2, 10) && l.contains(17, 10));
        assert!(!l.contains(10, 2) && !l.contains(10, 17));
    }

    #[test]
    fn at_the_edges_of_the_picture() {
        // Drawn far past every edge: all of the picture, and nothing more.
        let big = [(-50.0, -50.0), (90.0, -50.0), (90.0, 70.0), (-50.0, 70.0)];
        let l = Lasso::new(&big, (20, 10)).unwrap();
        assert_eq!(
            (l.at.left, l.at.top, l.at.right, l.at.bottom),
            (0, 0, 20, 10)
        );
        assert!(l.inside.iter().all(|i| *i) && l.inside.len() == 200);
        // Past one corner only.
        let l = Lasso::new(
            &[(15.0, 5.0), (40.0, 5.0), (40.0, 40.0), (15.0, 40.0)],
            (20, 10),
        );
        let l = l.unwrap();
        assert_eq!(
            (l.at.left, l.at.top, l.at.right, l.at.bottom),
            (15, 5, 20, 10)
        );
        // Wholly outside, a line, too few points, and nonsense hold nothing.
        let none = [
            vec![(30.0, 30.0), (40.0, 30.0), (40.0, 40.0)],
            vec![(1.0, 1.0), (5.0, 5.0), (9.0, 9.0)],
            vec![(1.0, 1.0), (5.0, 5.0)],
            vec![(f32::NAN, 1.0), (f32::INFINITY, 5.0), (1.0, f32::NAN)],
        ];
        for p in none {
            assert!(Lasso::new(&p, (20, 10)).is_none(), "{p:?}");
        }
        assert!(Lasso::new(&[(0.0, 0.0), (5.0, 0.0), (0.0, 5.0)], (0, 0)).is_none());
    }

    #[test]
    fn pixels_inside_and_outside() {
        let l = Lasso::new(&[(1.0, 0.0), (3.0, 0.0), (3.0, 2.0), (1.0, 2.0)], (4, 2)).unwrap();
        let mut whole = Pixels {
            width: 4,
            height: 2,
            data: vec![0; 32],
        };
        l.inside_to(&mut whole, [9; 4]);
        let at = |p: &Pixels, x, y| crate::pixels::at(p, x, y).unwrap()[0];
        assert_eq!(
            (at(&whole, 0, 0), at(&whole, 1, 0), at(&whole, 3, 1)),
            (0, 9, 0)
        );
        let mut part = Pixels {
            width: 2,
            height: 2,
            data: vec![1; 16],
        };
        let tri = Lasso::new(&[(0.0, 0.0), (2.0, 0.0), (0.0, 2.2)], (4, 4)).unwrap();
        assert_eq!((tri.at.right, tri.at.bottom), (2, 2));
        tri.outside_to(&mut part, [7; 4]);
        assert_eq!(
            (at(&part, 0, 0), at(&part, 1, 0), at(&part, 1, 1)),
            (1, 1, 7)
        );
    }

    #[test]
    fn the_outline_turns_and_slants_with_the_pixels() {
        let p = [(0.0, 0.0), (1.0, 0.5)];
        assert_eq!(turned(&p, Turn::Right), [(1.0, 0.0), (0.5, 1.0)]);
        assert_eq!(turned(&p, Turn::Left), [(0.0, 1.0), (0.5, 0.0)]);
        assert_eq!(turned(&p, Turn::Mirror), [(1.0, 0.0), (0.0, 0.5)]);
        // 45 degrees across: the top goes right by the height.
        let s = slanted(&[(0.0, 0.0), (0.0, 1.0)], (10, 10), 45.0, 0.0);
        let wide = crate::pixels::slanted_width(10, 10, 45.0) as f32;
        assert!((s[0].0 * wide - 10.0).abs() < 0.01 && s[1].0.abs() < 0.01);
        assert_eq!(slanted(&p, (10, 10), 0.0, 0.0), p);
    }
}
