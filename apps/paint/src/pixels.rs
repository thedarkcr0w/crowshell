//! What is done to a picture's pixels: filling, turning, mirroring. Premultiplied BGRA.

use crow_render::{Color, Pixels};
use crow_win32::PxRect;

pub type Px = [u8; 4];

/// Ink as a pixel.
pub fn ink(c: Color) -> Px {
    let b = |v: f32| (v * c.a * 255.0).round().clamp(0.0, 255.0) as u8;
    [b(c.b), b(c.g), b(c.r), (c.a * 255.0).round() as u8]
}

/// A pixel as the (straight) color it is.
pub fn color(p: Px) -> Color {
    if p[3] == 0 {
        return Color::TRANSPARENT;
    }
    let a = f32::from(p[3]) / 255.0;
    let c = |v: u8| (f32::from(v) / 255.0 / a).min(1.0);
    Color {
        r: c(p[2]),
        g: c(p[1]),
        b: c(p[0]),
        a,
    }
}

pub fn at(p: &Pixels, x: i32, y: i32) -> Option<Px> {
    if x < 0 || y < 0 || x >= p.width as i32 || y >= p.height as i32 {
        return None;
    }
    let i = (y as usize * p.width as usize + x as usize) * 4;
    p.data.get(i..i + 4)?.try_into().ok()
}

/// How different two colors may be and still count as one, when filling: enough for the soft
/// edges of lines.
const NEAR: u8 = 28;

fn near(a: Px, b: Px) -> bool {
    a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= NEAR)
}

/// Fills what is connected to a place and of its color. Returns what changed.
pub fn fill(p: &mut Pixels, x: i32, y: i32, with: Px) -> Option<PxRect> {
    let from = at(p, x, y)?;
    if from == with {
        return None;
    }
    let (w, h) = (p.width as usize, p.height as usize);
    let mut done = vec![false; w * h];
    let px = p.data.as_chunks_mut::<4>().0;
    let mut todo = vec![(x as usize, y as usize)];
    let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
    while let Some((x, y)) = todo.pop() {
        let row = y * w;
        if done[row + x] || !near(px[row + x], from) {
            continue;
        }
        // The whole run of it on this row.
        let mut a = x;
        while a > 0 && !done[row + a - 1] && near(px[row + a - 1], from) {
            a -= 1;
        }
        let mut z = x;
        while z + 1 < w && !done[row + z + 1] && near(px[row + z + 1], from) {
            z += 1;
        }
        for i in a..=z {
            done[row + i] = true;
        }
        (l, r) = (l.min(a), r.max(z + 1));
        (t, b) = (t.min(y), b.max(y + 1));
        // Where runs begin above and below it.
        for ny in [y.wrapping_sub(1), y + 1] {
            if ny >= h {
                continue;
            }
            let nrow = ny * w;
            let mut inside = false;
            for i in a..=z {
                let here = !done[nrow + i] && near(px[nrow + i], from);
                if here && !inside {
                    todo.push((i, ny));
                }
                inside = here;
            }
        }
    }
    // Only now: what is filled must not look like what is yet to be.
    for (p, d) in px.iter_mut().zip(&done) {
        if *d {
            *p = with;
        }
    }
    Some(PxRect {
        left: l as i32,
        top: t as i32,
        right: r as i32,
        bottom: b as i32,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    Right,
    Left,
    Half,
    Mirror,
    Flip,
}

pub fn turned(p: &Pixels, t: Turn) -> Pixels {
    let (w, h) = (p.width as usize, p.height as usize);
    let (nw, nh) = match t {
        Turn::Right | Turn::Left => (h, w),
        _ => (w, h),
    };
    let src = p.data.as_chunks::<4>().0;
    let mut data = vec![0u8; nw * nh * 4];
    for (i, out) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % nw, i / nw);
        let (sx, sy) = match t {
            Turn::Right => (y, h - 1 - x),
            Turn::Left => (w - 1 - y, x),
            Turn::Half => (w - 1 - x, h - 1 - y),
            Turn::Mirror => (w - 1 - x, y),
            Turn::Flip => (x, h - 1 - y),
        };
        *out = src[sy * w + sx];
    }
    Pixels {
        width: nw as u32,
        height: nh as u32,
        data,
    }
}

/// The picture on a larger or smaller sheet of a color, at its top left.
pub fn sheet(p: &Pixels, width: u32, height: u32, color: Px) -> Pixels {
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    let keep = p.width.min(width) as usize * 4;
    for y in 0..height as usize {
        let start = data.len();
        if y < p.height as usize {
            let row = y * p.width as usize * 4;
            data.extend_from_slice(&p.data[row..row + keep]);
        }
        while data.len() < start + width as usize * 4 {
            data.extend_from_slice(&color);
        }
    }
    Pixels {
        width,
        height,
        data,
    }
}

/// Hue 0..360, saturation and value 0..1.
pub fn to_hsv(c: Color) -> (f32, f32, f32) {
    let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == c.r {
        60.0 * ((c.g - c.b) / d).rem_euclid(6.0)
    } else if max == c.g {
        60.0 * ((c.b - c.r) / d + 2.0)
    } else {
        60.0 * ((c.r - c.g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn from_hsv(h: f32, s: f32, v: f32) -> Color {
    let f = |n: f32| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    Color {
        r: f(5.0),
        g: f(3.0),
        b: f(1.0),
        a: 1.0,
    }
}

pub fn hex(c: Color) -> String {
    let p = ink(Color { a: 1.0, ..c });
    format!("#{:02X}{:02X}{:02X}", p[2], p[1], p[0])
}

pub fn from_hex(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    let s = match s.len() {
        3 => s.chars().flat_map(|c| [c, c]).collect(),
        6 => s.to_string(),
        _ => return None,
    };
    let v = u32::from_str_radix(&s, 16).ok()?;
    Some(Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Px = [255; 4];
    const K: Px = [0, 0, 0, 255];
    const R: Px = [0, 0, 255, 255];

    fn picture(rows: &[&str]) -> Pixels {
        Pixels {
            width: rows[0].len() as u32,
            height: rows.len() as u32,
            data: rows
                .iter()
                .flat_map(|r| r.chars())
                .flat_map(|c| match c {
                    '#' => K,
                    'r' => R,
                    _ => W,
                })
                .collect(),
        }
    }

    fn text(p: &Pixels) -> Vec<String> {
        p.data
            .as_chunks::<4>()
            .0
            .chunks(p.width as usize)
            .map(|r| {
                r.iter()
                    .map(|p| match *p {
                        K => '#',
                        R => 'r',
                        _ => '.',
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn fills_up_to_lines() {
        let mut p = picture(&["......", ".####.", ".#..#.", ".#..#.", ".##.#.", "......"]);
        let r = fill(&mut p, 2, 2, R).unwrap();
        // It runs out through the gap.
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 6, 6));
        let mut p = picture(&["......", ".####.", ".#..#.", ".####.", "......"]);
        let r = fill(&mut p, 3, 2, R).unwrap();
        assert_eq!(text(&p)[2], ".#rr#.");
        assert_eq!((r.left, r.top, r.right, r.bottom), (2, 2, 4, 3));
        assert!(fill(&mut p, 3, 2, R).is_none());
        assert!(fill(&mut p, 9, 2, R).is_none());
    }

    #[test]
    fn turns() {
        let p = picture(&["#..", "r.."]);
        assert_eq!(text(&turned(&p, Turn::Right)), ["r#", "..", ".."]);
        assert_eq!(text(&turned(&p, Turn::Left)), ["..", "..", "#r"]);
        assert_eq!(text(&turned(&p, Turn::Half)), ["..r", "..#"]);
        assert_eq!(text(&turned(&p, Turn::Mirror)), ["..#", "..r"]);
        assert_eq!(text(&turned(&p, Turn::Flip)), ["r..", "#.."]);
        assert_eq!(text(&sheet(&p, 4, 1, K)), ["#..#"]);
        assert_eq!(text(&sheet(&p, 1, 3, W)), ["#", "r", "."]);
    }

    #[test]
    fn colors() {
        for c in ["#000000", "#FFFFFF", "#12AB9F", "#FF8000", "#8000FF"] {
            let k = from_hex(c).unwrap();
            let (h, s, v) = to_hsv(k);
            assert_eq!(hex(from_hsv(h, s, v)), c);
        }
        assert_eq!(hex(from_hex("f80").unwrap()), "#FF8800");
        assert!(from_hex("zzz").is_none());
        assert_eq!(
            color(ink(Color::rgba(10, 20, 30, 1.0))),
            Color::rgba(10, 20, 30, 1.0)
        );
    }
}
