//! The shapes: outlines in a box 1 by 1, stretched to the one that was dragged.

use std::f32::consts::{PI, TAU};

use crow_render::{Canvas, Color, Pen, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Line,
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
    pub const ALL: [Self; 16] = [
        Self::Line,
        Self::Rectangle,
        Self::Rounded,
        Self::Ellipse,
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

/// Draws a shape between two corners, `k` times as large.
pub fn draw(c: &mut Canvas<'_>, s: Shape, a: (f32, f32), b: (f32, f32), look: Look, k: f32) {
    let pen = |closed| Pen {
        width: look.width * k,
        // A heart's points would end in spikes.
        round: matches!(s, Shape::Line | Shape::Heart),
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
