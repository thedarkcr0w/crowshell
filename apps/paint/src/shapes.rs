//! The shapes: outlines in a box 1 by 1, stretched to the one that was dragged.

use std::f32::consts::{PI, TAU};

use crow_render::{Canvas, Color, Pen, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Line,
    /// These two are drawn in several steps ([`Path`]).
    Curve,
    Polygon,
    Rectangle,
    Rounded,
    Ellipse,
    Triangle,
    RightTriangle,
    Diamond,
    Pentagon,
    Hexagon,
    Right,
    Left,
    Up,
    Down,
    Star,
    Heart,
    Speech,
}

impl Shape {
    pub const ALL: [Self; 18] = [
        Self::Line,
        Self::Curve,
        Self::Rectangle,
        Self::Rounded,
        Self::Ellipse,
        Self::Polygon,
        Self::Triangle,
        Self::RightTriangle,
        Self::Diamond,
        Self::Pentagon,
        Self::Hexagon,
        Self::Star,
        Self::Heart,
        Self::Speech,
        Self::Right,
        Self::Left,
        Self::Up,
        Self::Down,
    ];

    /// Its outline in a box.
    pub fn outline(self, r: Rect) -> Vec<(f32, f32)> {
        let unit: Vec<(f32, f32)> = match self {
            Self::Line => vec![(0.0, 0.0), (1.0, 1.0)],
            Self::Curve => {
                let ends = [(0.0, 1.0), (1.0, 0.0)];
                stretched(bent(&[ends[0], ends[1], (0.2, -0.6), (0.8, 1.6)]))
            }
            Self::Polygon => vec![
                (0.0, 0.3),
                (0.45, 0.0),
                (0.6, 0.4),
                (1.0, 0.25),
                (0.8, 1.0),
                (0.15, 0.85),
            ],
            Self::Rectangle => vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            Self::Rounded => return rounded(r, (r.w.min(r.h) * 0.2).min(60.0)),
            Self::Ellipse => (0..96)
                .map(|i| {
                    let a = TAU * i as f32 / 96.0;
                    (0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin())
                })
                .collect(),
            Self::Triangle => vec![(0.5, 0.0), (1.0, 1.0), (0.0, 1.0)],
            Self::RightTriangle => vec![(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            Self::Diamond => vec![(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)],
            Self::Pentagon => stretched(star(5, 1.0)),
            Self::Hexagon => vec![
                (0.25, 0.0),
                (0.75, 0.0),
                (1.0, 0.5),
                (0.75, 1.0),
                (0.25, 1.0),
                (0.0, 0.5),
            ],
            Self::Star => stretched(star(5, 0.382)),
            Self::Heart => stretched(heart()),
            Self::Speech => return speech(r),
            Self::Right => arrow(),
            Self::Left => arrow().into_iter().map(|(x, y)| (1.0 - x, y)).collect(),
            Self::Down => arrow().into_iter().map(|(x, y)| (y, x)).collect(),
            Self::Up => arrow().into_iter().map(|(x, y)| (y, 1.0 - x)).collect(),
        };
        unit.into_iter()
            .map(|(x, y)| (r.x + x * r.w, r.y + y * r.h))
            .collect()
    }
}

fn arrow() -> Vec<(f32, f32)> {
    vec![
        (0.0, 0.25),
        (0.5, 0.25),
        (0.5, 0.0),
        (1.0, 0.5),
        (0.5, 1.0),
        (0.5, 0.75),
        (0.0, 0.75),
    ]
}

/// Points up; `inner` is how far in the dents are, 1 for none.
fn star(points: usize, inner: f32) -> Vec<(f32, f32)> {
    let n = if inner < 1.0 { 2 * points } else { points };
    (0..n)
        .map(|i| {
            let a = TAU * i as f32 / n as f32 - PI / 2.0;
            let r = if inner < 1.0 && i % 2 == 1 {
                inner
            } else {
                1.0
            };
            (r * a.cos(), r * a.sin())
        })
        .collect()
}

fn heart() -> Vec<(f32, f32)> {
    (0..80)
        .map(|i| {
            let t = TAU * i as f32 / 80.0;
            let y =
                13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            (16.0 * t.sin().powi(3), -y)
        })
        .collect()
}

/// Made to fill the box.
fn stretched(v: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let fold = |f: fn(&(f32, f32)) -> f32| {
        v.iter()
            .map(f)
            .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)))
    };
    let (x0, x1) = fold(|p| p.0);
    let (y0, y1) = fold(|p| p.1);
    v.iter()
        .map(|(x, y)| ((x - x0) / (x1 - x0), (y - y0) / (y1 - y0)))
        .collect()
}

fn rounded(r: Rect, radius: f32) -> Vec<(f32, f32)> {
    let k = radius.min(r.w / 2.0).min(r.h / 2.0);
    let corners = [
        (r.right() - k, r.y + k, -PI / 2.0),
        (r.right() - k, r.bottom() - k, 0.0),
        (r.x + k, r.bottom() - k, PI / 2.0),
        (r.x + k, r.y + k, PI),
    ];
    corners
        .into_iter()
        .flat_map(|(x, y, from)| {
            (0..=10).map(move |i| {
                let a = from + PI / 2.0 * i as f32 / 10.0;
                (x + k * a.cos(), y + k * a.sin())
            })
        })
        .collect()
}

fn speech(r: Rect) -> Vec<(f32, f32)> {
    let body = Rect::new(r.x, r.y, r.w, r.h * 0.78);
    let mut v = rounded(body, r.w.min(r.h) * 0.16);
    // The tail goes out of the bottom, which lies between the second corner and the third.
    let tail = [
        (r.x + r.w * 0.45, body.bottom()),
        (r.x + r.w * 0.18, r.bottom()),
        (r.x + r.w * 0.24, body.bottom()),
    ];
    v.splice(22..22, tail);
    v
}

/// What a shape is drawn with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub outline: Option<Color>,
    pub fill: Option<Color>,
    pub width: f32,
}

type Point = (f32, f32);

/// A curve or a polygon: what is drawn in several steps. A curve is a line that is bent
/// twice; a polygon has one more corner with each click, until it is closed.
#[derive(Clone, PartialEq, Debug)]
pub struct Path {
    pub polygon: bool,
    /// A curve's ends and then where it is pulled to, a polygon's corners: from 0 to 1 in the
    /// box it has, so it moves and grows with that.
    points: Vec<Point>,
    /// There is more to come.
    pub open: bool,
}

impl Path {
    /// The line it begins as, from one corner of its box to the other.
    pub fn new(polygon: bool) -> Self {
        Self {
            polygon,
            points: vec![(0.0, 0.0), (1.0, 1.0)],
            open: true,
        }
    }

    /// Its points, in a box.
    pub fn points(&self, a: Point, b: Point) -> Vec<Point> {
        let at = |p: &Point| (a.0 + p.0 * (b.0 - a.0), a.1 + p.1 * (b.1 - a.1));
        self.points.iter().map(at).collect()
    }

    /// It has these points now; the box it needs.
    pub fn set(&mut self, points: &[Point]) -> (Point, Point) {
        let seen = match self.polygon {
            true => points.to_vec(),
            false => bent(points),
        };
        let (mut a, mut b) = (seen[0], seen[0]);
        for p in &seen {
            a = (a.0.min(p.0), a.1.min(p.1));
            b = (b.0.max(p.0), b.1.max(p.1));
        }
        let part = |v: f32, a: f32, b: f32| if b > a { (v - a) / (b - a) } else { 0.0 };
        let unit = |p: &Point| (part(p.0, a.0, b.0), part(p.1, a.1, b.1));
        self.points = points.iter().map(unit).collect();
        (a, b)
    }

    /// Draws it, of points where they are to be seen.
    pub fn draw(&self, c: &mut Canvas<'_>, points: &[Point], look: Look, k: f32) {
        let pen = Pen {
            width: look.width * k,
            round: true,
            closed: self.polygon && !self.open,
            dash: None,
        };
        let closed = pen.closed;
        if let Some(f) = look.fill.filter(|_| closed) {
            c.fill_polygon(points, f);
        }
        let line = match self.polygon {
            true => points.to_vec(),
            false => bent(points),
        };
        // Until it is closed there is nothing to fill.
        let seen = match closed {
            true => look.outline,
            false => look.outline.or(look.fill),
        };
        if let Some(o) = seen {
            c.stroke(&line, o, pen);
        }
    }
}

/// A line between the first two points that the others pull at.
/// (A cubic Bézier curve; with one point, that is where both of its are.)
fn bent(p: &[Point]) -> Vec<Point> {
    let [a, b, pulls @ ..] = p else {
        return p.to_vec();
    };
    let (Some(c), Some(d)) = (pulls.first(), pulls.last()) else {
        return vec![*a, *b];
    };
    let at = |t: f32| {
        let u = 1.0 - t;
        let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        (
            k[0] * a.0 + k[1] * c.0 + k[2] * d.0 + k[3] * b.0,
            k[0] * a.1 + k[1] * c.1 + k[2] * d.1 + k[3] * b.1,
        )
    };
    (0..=64).map(|i| at(i as f32 / 64.0)).collect()
}

/// Draws a shape between two corners, `k` times as large.
pub fn draw(c: &mut Canvas<'_>, s: Shape, a: (f32, f32), b: (f32, f32), look: Look, k: f32) {
    let pen = |closed| Pen {
        width: look.width * k,
        // A heart's points would end in spikes.
        round: matches!(s, Shape::Line | Shape::Curve | Shape::Heart),
        closed,
        dash: None,
    };
    if s == Shape::Line {
        if let Some(o) = look.outline.or(look.fill) {
            c.stroke(&[a, b], o, pen(false));
        }
        return;
    }
    let mut r = Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    );
    if s == Shape::Curve {
        if let Some(o) = look.outline.or(look.fill) {
            c.stroke(&s.outline(r), o, pen(false));
        }
        return;
    }
    if let Some(f) = look.fill {
        c.fill_polygon(&s.outline(r), f);
    }
    if let Some(o) = look.outline {
        // The line stays within the box.
        let inset = (look.width * k / 2.0).min(r.w / 2.0).min(r.h / 2.0);
        r = r.inset(inset, inset);
        c.stroke(&s.outline(r), o, pen(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_its_points_in_its_box() {
        let mut p = Path::new(true);
        let (a, b) = p.set(&[(10.0, 10.0), (50.0, 30.0), (30.0, 90.0)]);
        assert_eq!((a, b), ((10.0, 10.0), (50.0, 90.0)));
        assert_eq!(p.points(a, b)[2], (30.0, 90.0));
        // Twice as large.
        assert_eq!(p.points((0.0, 0.0), (80.0, 160.0))[1], (80.0, 40.0));
        // One that is flat.
        let (a, b) = p.set(&[(1.0, 5.0), (9.0, 5.0)]);
        assert_eq!(p.points(a, b), [(1.0, 5.0), (9.0, 5.0)]);
        // A curve stays within its box, though what pulls at it is outside.
        let mut c = Path::new(false);
        let (a, b) = c.set(&[(0.0, 0.0), (100.0, 0.0), (50.0, 100.0)]);
        assert!(a == (0.0, 0.0) && b.0 == 100.0 && (74.0..76.0).contains(&b.1));
    }

    /// All of them fill their box and stay in it.
    #[test]
    fn fill_their_box() {
        let r = Rect::new(10.0, 20.0, 300.0, 100.0);
        for s in Shape::ALL {
            let v = s.outline(r);
            let (mut l, mut t, mut rt, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in v {
                (l, rt) = (l.min(x), rt.max(x));
                (t, b) = (t.min(y), b.max(y));
            }
            for (got, want) in [(l, 10.0), (t, 20.0), (rt, 310.0), (b, 120.0)] {
                assert!((got - want).abs() < 0.2, "{s:?}: {got} {want}");
            }
        }
    }
}
