//! What is drawn on a picture: lines, arrows, shapes, words, and parts made unreadable.
//! Places are the picture's pixels.

use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, Pen, Pixels, Rect, Renderer, WEIGHT_SEMIBOLD};
use crow_theme::FONT;

pub type Point = (f32, f32);

#[derive(Clone)]
pub enum Mark {
    Line {
        points: Vec<Point>,
        color: Color,
        width: f32,
        /// A highlighter: wide, and what is below shows through.
        marker: bool,
    },
    Arrow {
        from: Point,
        to: Point,
        color: Color,
        width: f32,
    },
    Shape {
        r: Rect,
        color: Color,
        width: f32,
        round: bool,
    },
    Words {
        at: Point,
        text: String,
        color: Color,
        size: f32,
    },
    /// A part of the picture in large squares.
    Hidden { r: Rect, image: Rc<Image> },
}

/// How a picture's place is turned into one on the canvas.
#[derive(Clone, Copy)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub k: f32,
}

impl View {
    pub fn out(&self, p: Point) -> Point {
        (self.x + p.0 * self.k, self.y + p.1 * self.k)
    }

    pub fn back(&self, p: Point) -> Point {
        ((p.0 - self.x) / self.k, (p.1 - self.y) / self.k)
    }

    pub fn rect(&self, r: Rect) -> Rect {
        let (x, y) = self.out((r.x, r.y));
        Rect::new(x, y, r.w * self.k, r.h * self.k)
    }
}

/// The rectangle between two corners.
pub fn between(a: Point, b: Point) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

/// An arrow's shaft end and the three corners of its head.
fn arrow(from: Point, to: Point, width: f32) -> (Point, [Point; 3]) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let long = dx.hypot(dy).max(0.01);
    let (ux, uy) = (dx / long, dy / long);
    let head = (width * 4.5 + 4.0).min(long);
    let half = head * 0.46;
    let base = (to.0 - ux * head, to.1 - uy * head);
    // The shaft ends a little inside the head.
    let end = (to.0 - ux * head * 0.8, to.1 - uy * head * 0.8);
    let left = (base.0 - uy * half, base.1 + ux * half);
    let right = (base.0 + uy * half, base.1 - ux * half);
    (end, [to, left, right])
}

impl Mark {
    /// Whether there is anything to it.
    pub fn counts(&self) -> bool {
        match self {
            Mark::Line { points, .. } => points.len() > 1,
            Mark::Arrow { from, to, .. } => (to.0 - from.0).hypot(to.1 - from.1) > 4.0,
            Mark::Shape { r, .. } => r.w > 3.0 || r.h > 3.0,
            Mark::Words { text, .. } => !text.trim().is_empty(),
            Mark::Hidden { r, .. } => r.w > 3.0 && r.h > 3.0,
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, v: View) {
        match self {
            Mark::Line {
                points,
                color,
                width,
                marker,
            } => {
                let p: Vec<Point> = points.iter().map(|p| v.out(*p)).collect();
                let pen = Pen {
                    width: width * v.k,
                    round: !marker,
                    ..Pen::default()
                };
                let color = if *marker {
                    color.with_alpha(0.4)
                } else {
                    *color
                };
                c.stroke(&p, color, pen);
            }
            Mark::Arrow {
                from,
                to,
                color,
                width,
            } => {
                let (end, head) = arrow(*from, *to, *width);
                let pen = Pen {
                    width: width * v.k,
                    round: true,
                    ..Pen::default()
                };
                c.stroke(&[v.out(*from), v.out(end)], *color, pen);
                c.fill_polygon(&head.map(|p| v.out(p)), *color);
            }
            Mark::Shape {
                r,
                color,
                width,
                round,
            } => {
                let r = v.rect(*r);
                let w = width * v.k;
                if *round {
                    let (rx, ry) = (r.w / 2.0, r.h / 2.0);
                    c.stroke_ellipse(r.x + rx, r.y + ry, rx, ry, *color, w);
                } else {
                    c.stroke_round_rect(r, w, *color, w);
                }
            }
            Mark::Words {
                at,
                text,
                color,
                size,
            } => {
                let Ok(style) = words(r, size * v.k) else {
                    return;
                };
                let (x, y) = v.out(*at);
                let line = size * v.k * 1.35;
                for (i, l) in text.split('\n').enumerate() {
                    let l: Vec<u16> = l.encode_utf16().collect();
                    let at = Rect::new(x, y + i as f32 * line, 20_000.0, line);
                    c.text(&l, &style, at, *color);
                }
            }
            Mark::Hidden { r, image } => c.photo(image, v.rect(*r), 1.0, true),
        }
    }
}

/// The style of words that are typed on a picture.
pub fn words(r: &Renderer, size: f32) -> crow_render::Result<crow_render::TextStyle> {
    r.text_style(FONT, size.max(1.0), WEIGHT_SEMIBOLD, Align::Leading)?
        .untrimmed()
}

/// A part of a picture in squares so large that nothing can be read: every square has the
/// average color of what it covers. One pixel for each.
pub fn squares(p: &Pixels, r: Rect) -> Pixels {
    let x0 = (r.x.max(0.0) as u32).min(p.width.saturating_sub(1));
    let y0 = (r.y.max(0.0) as u32).min(p.height.saturating_sub(1));
    let x1 = (r.right().ceil() as u32).clamp(x0 + 1, p.width.max(x0 + 1));
    let y1 = (r.bottom().ceil() as u32).clamp(y0 + 1, p.height.max(y0 + 1));
    let (w, h) = (x1 - x0, y1 - y0);
    // About the height of a line of text, or a fifth of what is small.
    let side = (w.min(h) / 5).clamp(10, 24);
    let (nx, ny) = (w.div_ceil(side), h.div_ceil(side));
    let mut data = Vec::with_capacity((nx * ny * 4) as usize);
    for j in 0..ny {
        for i in 0..nx {
            let mut sum = [0u64; 4];
            let mut n = 0u64;
            for y in y0 + j * h / ny..y0 + (j + 1) * h / ny {
                for x in x0 + i * w / nx..x0 + (i + 1) * w / nx {
                    let at = ((y * p.width + x) * 4) as usize;
                    for (s, v) in sum.iter_mut().zip(&p.data[at..at + 4]) {
                        *s += u64::from(*v);
                    }
                    n += 1;
                }
            }
            data.extend(sum.map(|s| (s / n.max(1)) as u8));
        }
    }
    Pixels {
        width: nx,
        height: ny,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let v = View {
            x: 10.0,
            y: 20.0,
            k: 0.5,
        };
        assert_eq!(v.out((4.0, 8.0)), (12.0, 24.0));
        assert_eq!(v.back((12.0, 24.0)), (4.0, 8.0));
        assert_eq!(
            between((5.0, 1.0), (2.0, 3.0)),
            Rect::new(2.0, 1.0, 3.0, 2.0)
        );
        let (end, head) = arrow((0.0, 0.0), (100.0, 0.0), 4.0);
        assert!(end.0 < 100.0 && end.1 == 0.0);
        assert_eq!(head[0], (100.0, 0.0));
        assert_eq!(head[1].1, -head[2].1);
    }

    #[test]
    fn nothing_can_be_read() {
        // Black and white stripes become gray.
        let (w, h) = (100u32, 40u32);
        let data = (0..w * h)
            .flat_map(|i| {
                let v = if i % 2 == 0 { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect();
        let p = Pixels {
            width: w,
            height: h,
            data,
        };
        let s = squares(&p, Rect::new(0.0, 0.0, 100.0, 40.0));
        assert_eq!((s.width, s.height), (10, 4));
        assert!(s.data.chunks(4).all(|c| (120..136).contains(&c[0])));
        // Beyond the edges there is nothing.
        let s = squares(&p, Rect::new(95.0, 35.0, 50.0, 50.0));
        assert_eq!((s.width, s.height), (1, 1));
        assert!(!s.data.is_empty());
    }
}
