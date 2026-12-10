//! CrowShell's own mouse pointers: drawn as shapes, in any color, and written as `.cur` and
//! `.ani` files when they are chosen.
//! <https://learn.microsoft.com/en-us/windows/win32/menurc/about-cursors>

use std::path::{Path, PathBuf};

use crow_render::{Canvas, Color, Pixels, Renderer};
use crow_win32::pointers::{Files, ROLES};

type Point = (f32, f32);
type Shape = Vec<Point>;

/// The colors of a set.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Paint {
    pub fill: Color,
    pub edge: Color,
    pub ring: Color,
}

/// A set's name, and its colors; the last one is drawn in the accent color.
pub fn sets(accent: Color) -> [(&'static str, Paint); 3] {
    let ink = Color::rgba(22, 24, 30, 1.0);
    let white = Color::rgba(255, 255, 255, 1.0);
    [
        (
            "CrowShell Light",
            Paint {
                fill: white,
                edge: ink,
                ring: accent,
            },
        ),
        (
            "CrowShell Dark",
            Paint {
                fill: ink,
                edge: white,
                ring: accent,
            },
        ),
        (
            "CrowShell Color",
            Paint {
                fill: accent,
                edge: white,
                ring: white,
            },
        ),
    ]
}

/// Makes one of [`sets`] and uses it. `size` is one of [`SIZES`].
pub fn choose(r: &Renderer, name: &str, size: usize, accent: Color) -> crow_win32::Result<()> {
    let sets = sets(accent);
    let set = sets.iter().find(|s| s.0 == name);
    let (name, paint) = set.ok_or_else(crow_win32::Error::empty)?;
    let dir = folder(name, size, paint).ok_or_else(crow_win32::Error::empty)?;
    let files = write(r, &dir, SIZES[size].1, paint)?;
    crow_win32::pointers::choose(name, &files, true)
}

/// Which of [`SIZES`] the pointers used now were made in, if they are CrowShell's.
pub fn size_of(files: &Files) -> Option<usize> {
    let dir = Path::new(&files[0])
        .parent()?
        .file_name()?
        .to_string_lossy()
        .into_owned();
    let n: usize = dir.split('-').nth(1)?.parse().ok()?;
    (n < SIZES.len()).then_some(n)
}

/// How much of its square a pointer fills: normal, large, extra large.
pub const SIZES: [(&str, f32); 3] = [("Normal", 0.64), ("Large", 0.82), ("Extra large", 1.0)];

/// The sizes of the pictures in a file: for displays of 100, 150 and 200 %.
const PICTURES: [u32; 3] = [32, 48, 64];
/// Pictures of one that moves, and how long each is shown (sixtieths of a second).
const STEPS: usize = 18;
const TIME: u32 = 3;

/// Round corners, `r` large.
fn rounded(corners: &[Point], r: f32) -> Shape {
    let n = corners.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (a, b, c) = (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
        let toward = |p: Point| {
            let (dx, dy) = (p.0 - b.0, p.1 - b.1);
            let far = dx.hypot(dy).max(1e-4);
            let k = r.min(far / 2.0) / far;
            (b.0 + dx * k, b.1 + dy * k)
        };
        let (p, q) = (toward(a), toward(c));
        for s in 0..=6 {
            let t = s as f32 / 6.0;
            let mix = |x: f32, y: f32, z: f32| {
                (1.0 - t) * (1.0 - t) * x + 2.0 * t * (1.0 - t) * y + t * t * z
            };
            out.push((mix(p.0, b.0, q.0), mix(p.1, b.1, q.1)));
        }
    }
    out
}

/// A thick line with round ends.
fn capsule(a: Point, b: Point, r: f32) -> Shape {
    let way = (b.1 - a.1).atan2(b.0 - a.0);
    let mut out = Vec::new();
    for (end, turn) in [(b, -0.5), (a, 0.5f32)] {
        for s in 0..=10 {
            let w = way + std::f32::consts::PI * (turn + s as f32 / 10.0);
            out.push((end.0 + r * w.cos(), end.1 + r * w.sin()));
        }
    }
    out
}

fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> Shape {
    (0..40)
        .map(|i| {
            let (s, c) = (i as f32 / 40.0 * std::f32::consts::TAU).sin_cos();
            (x + rx * c, y + ry * s)
        })
        .collect()
}

fn turned(s: &Shape, degrees: f32) -> Shape {
    let (sin, cos) = degrees.to_radians().sin_cos();
    s.iter()
        .map(|(x, y)| (x * cos - y * sin, x * sin + y * cos))
        .collect()
}

fn moved(s: &Shape, dx: f32, dy: f32) -> Shape {
    s.iter().map(|(x, y)| (x + dx, y + dy)).collect()
}

fn arrow() -> Shape {
    rounded(
        &[
            (0.0, 0.0),
            (0.0, 24.5),
            (5.9, 19.2),
            (9.7, 27.6),
            (13.9, 25.8),
            (10.2, 17.6),
            (17.6, 16.9),
        ],
        1.0,
    )
}

/// Two arrow heads with a bar between them, up and down, around (0, 0).
fn both_ways() -> Shape {
    rounded(
        &[
            (0.0, -13.5),
            (6.4, -6.2),
            (2.1, -6.2),
            (2.1, 6.2),
            (6.4, 6.2),
            (0.0, 13.5),
            (-6.4, 6.2),
            (-2.1, 6.2),
            (-2.1, -6.2),
            (-6.4, -6.2),
        ],
        0.8,
    )
}

/// The same for four ways: its heads leave room for the others.
fn four_ways() -> Shape {
    rounded(
        &[
            (0.0, -14.5),
            (4.4, -9.4),
            (1.6, -9.4),
            (1.6, 9.4),
            (4.4, 9.4),
            (0.0, 14.5),
            (-4.4, 9.4),
            (-1.6, 9.4),
            (-1.6, -9.4),
            (-4.4, -9.4),
        ],
        0.7,
    )
}

/// What a pointer looks like: where its tip is in a square of 32, its shapes (which grow
/// together) and lines within them.
struct Art {
    tip: Point,
    shapes: Vec<Shape>,
    lines: Vec<(Point, Point)>,
    /// A ring that turns: its middle and radius.
    ring: Option<(Point, f32)>,
    /// A mark in a color of its own: shapes.
    mark: Vec<(Shape, Color)>,
}

fn art(role: &str) -> Art {
    let mut a = Art {
        tip: (16.0, 16.0),
        shapes: Vec::new(),
        lines: Vec::new(),
        ring: None,
        mark: Vec::new(),
    };
    const CORNER: Point = (1.5, 1.5);
    let red = Color::rgba(232, 60, 54, 1.0);
    let blue = Color::rgba(40, 120, 240, 1.0);
    let white = Color::rgba(255, 255, 255, 1.0);
    match role {
        "Arrow" => (a.tip, a.shapes) = (CORNER, vec![arrow()]),
        "AppStarting" => {
            (a.tip, a.shapes) = (CORNER, vec![arrow()]);
            a.ring = Some(((22.0, 7.5), 5.6));
        }
        "Help" => {
            (a.tip, a.shapes) = (CORNER, vec![arrow()]);
            let dot = |x, y, r| ellipse(x, y, r, r);
            a.mark = vec![(dot(22.0, 8.0, 6.8), blue)];
            // A question mark: an arc, a stem and a dot.
            let mut hook: Vec<Shape> = (0..9)
                .map(|i| {
                    let w = (-170.0 + i as f32 * 27.0f32).to_radians();
                    dot(22.0 + 2.6 * w.cos(), 6.6 + 2.6 * w.sin(), 0.95)
                })
                .collect();
            hook.push(capsule((22.0, 9.2), (22.0, 10.0), 0.95));
            hook.push(dot(22.0, 12.6, 1.1));
            a.mark.extend(hook.into_iter().map(|s| (s, white)));
        }
        "Wait" => a.ring = Some(((0.0, 0.0), 11.0)),
        "Crosshair" => {
            a.shapes = [0.0, 90.0, 180.0, 270.0]
                .map(|d| turned(&capsule((0.0, -13.0), (0.0, -4.0), 0.8), d))
                .into();
            a.shapes.push(ellipse(0.0, 0.0, 1.0, 1.0));
        }
        "IBeam" => {
            let half = [
                capsule((0.0, -9.5), (0.0, 9.5), 0.85),
                capsule((-3.6, -11.6), (-0.6, -10.0), 0.85),
                capsule((3.6, -11.6), (0.6, -10.0), 0.85),
                capsule((-3.6, 11.6), (-0.6, 10.0), 0.85),
                capsule((3.6, 11.6), (0.6, 10.0), 0.85),
            ];
            a.shapes = half.into();
        }
        "NWPen" => {
            a.tip = (2.0, 2.0);
            let pen = rounded(
                &[
                    (0.0, 0.0),
                    (4.0, 8.0),
                    (4.0, 31.0),
                    (-4.0, 31.0),
                    (-4.0, 8.0),
                ],
                0.9,
            );
            a.shapes = vec![turned(&pen, -45.0)];
            let p = |x: f32, y: f32| turned(&vec![(x, y)], -45.0)[0];
            a.lines = vec![(p(-4.0, 8.0), p(4.0, 8.0)), (p(-4.0, 26.0), p(4.0, 26.0))];
        }
        "No" => {
            let circle: Vec<Shape> = (0..40)
                .map(|i| {
                    let at = |i: usize| {
                        let (s, c) = (i as f32 / 40.0 * std::f32::consts::TAU).sin_cos();
                        (10.5 * c, 10.5 * s)
                    };
                    capsule(at(i), at(i + 1), 1.9)
                })
                .collect();
            a.mark = circle.into_iter().map(|s| (s, red)).collect();
            a.mark.push((capsule((-7.3, -7.3), (7.3, 7.3), 1.9), red));
        }
        "SizeNS" => a.shapes = vec![both_ways()],
        "SizeWE" => a.shapes = vec![turned(&both_ways(), 90.0)],
        "SizeNWSE" => a.shapes = vec![turned(&both_ways(), -45.0)],
        "SizeNESW" => a.shapes = vec![turned(&both_ways(), 45.0)],
        "SizeAll" => a.shapes = vec![four_ways(), turned(&four_ways(), 90.0)],
        "UpArrow" => {
            a.tip = (16.0, 2.0);
            let up = [
                (0.0, 0.0),
                (8.0, 9.5),
                (2.4, 9.5),
                (2.4, 26.0),
                (-2.4, 26.0),
                (-2.4, 9.5),
                (-8.0, 9.5),
            ];
            a.shapes = vec![rounded(&up, 0.9)];
        }
        "Hand" => {
            a.tip = (11.0, 1.5);
            a.shapes = vec![
                capsule((0.0, 2.3), (0.0, 16.0), 2.3),
                capsule((4.5, 11.2), (4.5, 18.0), 2.3),
                capsule((8.9, 12.0), (8.9, 18.0), 2.2),
                capsule((13.0, 13.6), (13.0, 19.0), 2.0),
                capsule((-6.6, 14.6), (-1.0, 21.5), 2.2),
                rounded(
                    &[
                        (-2.3, 13.0),
                        (15.0, 13.5),
                        (15.0, 20.0),
                        (12.2, 28.0),
                        (1.0, 28.0),
                        (-3.4, 22.5),
                    ],
                    2.6,
                ),
            ];
            a.lines = vec![
                ((2.3, 12.4), (2.3, 17.6)),
                ((6.7, 13.4), (6.7, 17.6)),
                ((11.0, 14.4), (11.0, 17.8)),
            ];
        }
        "Pin" | "Person" => {
            (a.tip, a.shapes) = (CORNER, vec![arrow()]);
            a.mark = match role {
                "Pin" => {
                    let mut drop: Shape = (0..=24)
                        .map(|i| {
                            let w = (150.0 + i as f32 * 10.0f32).to_radians();
                            (23.0 + 5.2 * w.cos(), 6.6 + 5.2 * w.sin())
                        })
                        .collect();
                    drop.push((23.0, 16.0));
                    vec![(drop, blue), (ellipse(23.0, 6.6, 2.0, 2.0), white)]
                }
                _ => {
                    let body =
                        rounded(&[(17.0, 16.0), (18.0, 9.6), (28.0, 9.6), (29.0, 16.0)], 3.0);
                    vec![(ellipse(23.0, 4.8, 3.6, 3.6), blue), (body, blue)]
                }
            };
        }
        _ => a.shapes = vec![arrow()],
    }
    a
}

/// Draws a pointer: its tip at `at`, 32 units `size` large. `turn`: how far the ring is
/// (0 to 1).
pub fn draw(c: &mut Canvas<'_>, role: &str, at: Point, size: f32, p: &Paint, turn: f32) {
    let a = art(role);
    let k = size / 32.0;
    let place = |s: &Shape| -> Shape {
        s.iter()
            .map(|(x, y)| (at.0 + x * k, at.1 + y * k))
            .collect()
    };
    let around = |c: &mut Canvas<'_>, s: &Shape, color: Color, wide: f32| {
        let mut line = place(s);
        line.extend_from_within(..2);
        c.fill_polygon(&line, color);
        c.polyline(&line, color, 2.0 * wide * k);
    };
    let all = || a.shapes.iter().chain(a.mark.iter().map(|m| &m.0));
    // A soft shadow, the edge, and what is inside it.
    for (wide, dark) in [(3.0, 0.05), (2.2, 0.07), (1.5, 0.09)] {
        for s in all() {
            let s = moved(s, 0.5, 1.2);
            around(c, &s, Color::rgba(0, 0, 0, dark / 2.0), wide);
        }
    }
    for s in &a.shapes {
        around(c, s, p.edge, 1.35);
    }
    for s in &a.shapes {
        c.fill_polygon(&place(s), p.fill);
    }
    for (from, to) in &a.lines {
        let two = place(&vec![*from, *to]);
        c.line(two[0], two[1], p.edge, 1.1 * k);
    }
    for (s, _) in &a.mark {
        around(c, s, Color::rgba(255, 255, 255, 1.0), 1.1);
    }
    for (s, color) in &a.mark {
        c.fill_polygon(&place(s), *color);
    }
    if let Some(((x, y), r)) = a.ring {
        let wide = r * 0.36;
        let ring = |c: &mut Canvas<'_>, from: f32, to: f32, color: Color, wide: f32| {
            let n = 48;
            let points: Vec<Point> = (0..=n)
                .map(|i| {
                    let w = (from + (to - from) * i as f32 / n as f32) * std::f32::consts::TAU;
                    (at.0 + (x + r * w.sin()) * k, at.1 + (y - r * w.cos()) * k)
                })
                .collect();
            c.polyline(&points, color, wide * k);
        };
        ring(c, 0.0, 1.0, p.edge, wide + 1.8);
        ring(c, 0.0, 1.0, p.fill, wide);
        ring(c, turn, turn + 0.36, p.ring, wide);
    }
}

/// Where the tip is in a square of 32 that the pointer fills to `fills`.
fn tip(role: &str, fills: f32) -> Point {
    let t = art(role).tip;
    // What points from its middle stays in the middle.
    if t == (16.0, 16.0) {
        return t;
    }
    let off = |v: f32| {
        if v == 16.0 {
            16.0
        } else {
            v.min(v * fills + 0.5)
        }
    };
    (off(t.0), off(t.1))
}

fn picture(
    r: &Renderer,
    role: &str,
    px: u32,
    fills: f32,
    p: &Paint,
    turn: f32,
) -> crow_render::Result<Pixels> {
    let k = px as f32 / 32.0;
    let t = tip(role, fills);
    r.pixels(px, px, 96, |c| {
        c.clear(Color::TRANSPARENT);
        draw(c, role, (t.0 * k, t.1 * k), px as f32 * fills, p, turn);
    })
}

/// A `.cur` file of pictures, with where the tip is in each.
fn cur(pictures: &[(Pixels, (u16, u16))]) -> Vec<u8> {
    let mut out = vec![0, 0, 2, 0, pictures.len() as u8, 0];
    let mut at = 6 + 16 * pictures.len();
    let mut data = Vec::new();
    for (p, tip) in pictures {
        let mask_row = (p.width as usize).div_ceil(32) * 4;
        let mut d = Vec::new();
        // A bitmap twice as high as the picture: the colors, then who may be seen.
        d.extend(40u32.to_le_bytes());
        d.extend(p.width.to_le_bytes());
        d.extend((p.height * 2).to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(32u16.to_le_bytes());
        d.extend([0; 24]);
        let row = p.width as usize * 4;
        for line in p.data.chunks_exact(row).rev() {
            for c in line.as_chunks::<4>().0 {
                // Colors are not multiplied by their alpha here.
                let full = |v: u8| match c[3] {
                    0 => 0,
                    a => (u32::from(v) * 255 / u32::from(a)).min(255) as u8,
                };
                d.extend([full(c[0]), full(c[1]), full(c[2]), c[3]]);
            }
        }
        for line in p.data.chunks_exact(row).rev() {
            let mut bits = vec![0u8; mask_row];
            for (x, c) in line.as_chunks::<4>().0.iter().enumerate() {
                if c[3] == 0 {
                    bits[x / 8] |= 0x80 >> (x % 8);
                }
            }
            d.extend(bits);
        }
        out.extend([p.width as u8, p.height as u8, 0, 0]);
        out.extend(tip.0.to_le_bytes());
        out.extend(tip.1.to_le_bytes());
        out.extend((d.len() as u32).to_le_bytes());
        out.extend((at as u32).to_le_bytes());
        at += d.len();
        data.extend(d);
    }
    out.extend(data);
    out
}

/// An `.ani` file of `.cur` files, shown one after the other.
fn ani(frames: &[Vec<u8>]) -> Vec<u8> {
    let chunk = |id: &[u8; 4], data: &[u8]| {
        let mut c = id.to_vec();
        c.extend((data.len() as u32).to_le_bytes());
        c.extend(data);
        if data.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let n = frames.len() as u32;
    let head: Vec<u8> = [36, n, n, 0, 0, 0, 0, TIME, 1]
        .iter()
        .flat_map(|v: &u32| v.to_le_bytes())
        .collect();
    let mut list = b"fram".to_vec();
    for f in frames {
        list.extend(chunk(b"icon", f));
    }
    let mut all = b"ACON".to_vec();
    all.extend(chunk(b"anih", &head));
    all.extend(chunk(b"LIST", &list));
    chunk(b"RIFF", &all)
}

fn file(
    r: &Renderer,
    role: &str,
    fills: f32,
    p: &Paint,
    turn: f32,
) -> crow_render::Result<Vec<u8>> {
    let mut all = Vec::new();
    for px in PICTURES {
        let k = px as f32 / 32.0;
        let t = tip(role, fills);
        let hot = ((t.0 * k) as u16, (t.1 * k) as u16);
        all.push((picture(r, role, px, fills, p, turn)?, hot));
    }
    Ok(cur(&all))
}

/// Writes a set into a folder: a file for each purpose.
pub fn write(r: &Renderer, dir: &Path, fills: f32, p: &Paint) -> crow_win32::Result<Files> {
    std::fs::create_dir_all(dir)?;
    let mut out = Files::default();
    for (i, (role, _)) in ROLES.iter().enumerate() {
        let moving = art(role).ring.is_some();
        let (name, data) = if moving {
            let mut frames = Vec::new();
            for s in 0..STEPS {
                frames.push(file(r, role, fills, p, s as f32 / STEPS as f32)?);
            }
            (format!("{role}.ani"), ani(&frames))
        } else {
            (format!("{role}.cur"), file(r, role, fills, p, 0.0)?)
        };
        let f = dir.join(name);
        std::fs::write(&f, data)?;
        out[i] = f.to_string_lossy().into_owned();
    }
    Ok(out)
}

/// Where a set is kept. Each color and size has a folder of its own: Windows goes on using
/// the files of the one before until the new ones are chosen.
pub fn folder(set: &str, size: usize, p: &Paint) -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let hex = |c: Color| {
        let n = |v: f32| (v * 255.0).round() as u8;
        format!("{:02x}{:02x}{:02x}", n(c.r), n(c.g), n(c.b))
    };
    let set = set.rsplit(' ').next().unwrap_or(set).to_lowercase();
    let name = format!("{set}-{size}-{}{}", hex(p.fill), hex(p.ring));
    Some(local.join("CrowShell").join("pointers").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pointers_windows_can_read() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-pointers-{}", std::process::id()));
        let paint = sets(Color::rgba(10, 132, 255, 1.0))[0].1;
        let files = write(&r, &dir, 0.64, &paint).unwrap();
        for f in &files {
            let icon = crow_win32::pointers::load(f, 32);
            assert!(icon.is_some(), "{f}");
            let img = r.image_from_icon(&icon.unwrap()).unwrap();
            assert_eq!(img.size(), (32, 32));
        }
        // The arrow's tip is where the pointer is.
        let b = std::fs::read(&files[0]).unwrap();
        let hot = u16::from_le_bytes([b[10], b[11]]);
        assert!(hot <= 2, "{hot}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
