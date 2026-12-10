//! Starfield, flying through the stars; and Mystify, lines that bounce about: both are
//! strokes of light.

use std::collections::VecDeque;

use crow_render::stage::{Blend, Draw, Shader, Stage};
use crow_render::{Color, Result};

use crate::math::{Dice, V3, hsv, times};
use crate::styles::{Style, World, quad, solid};

const BLACK: Option<Color> = Some(Color::rgba(0, 0, 0, 1.0));

/// A stroke from `a` to `b` (-1 to 1 on the screen), `wide` pixels to each side.
fn stroke(out: &mut Vec<f32>, (w, h): (f32, f32), a: (f32, f32), b: (f32, f32), wide: f32, c: V3) {
    let (dx, dy) = ((b.0 - a.0) * w, (b.1 - a.1) * h);
    let far = dx.hypot(dy).max(1e-3);
    let (tx, ty) = (dx / far * 2.0 * wide, dy / far * 2.0 * wide);
    let (nx, ny) = (-ty, tx);
    let ends = [(a, -1.0), (b, 1.0)];
    let corner = |(p, e): ((f32, f32), f32), side: f32| {
        [
            p.0 + (e * tx + side * nx) / w,
            p.1 + (e * ty + side * ny) / h,
            0.0,
            side,
            c[0],
            c[1],
            c[2],
        ]
    };
    // The ends are round: there the light falls off along it as well.
    let mut body = [ends[0], ends[1]];
    (body[0].1, body[1].1) = (0.0, 0.0);
    let four = [
        corner(body[0], -1.0),
        corner(body[1], -1.0),
        corner(body[0], 1.0),
        corner(body[1], 1.0),
    ];
    quad(out, four);
    for (i, out_by) in [(0, -1.0), (1, 1.0f32)] {
        let mut cap = [
            corner(ends[i], -1.0),
            corner(body[i], -1.0),
            corner(ends[i], 1.0),
            corner(body[i], 1.0),
        ];
        cap[0][2] = out_by;
        cap[2][2] = out_by;
        quad(out, cap);
    }
}

pub struct Stars {
    shader: Shader,
    /// Across, up and away (0: here, 1: far).
    list: Vec<[f32; 3]>,
    dice: Dice,
    speed: f32,
}

impl Stars {
    pub fn new(w: &World<'_>) -> Result<Self> {
        let mut dice = w.dice();
        let n = w.amount(150.0, 2200.0) as usize;
        let list = (0..n)
            .map(|_| {
                [
                    dice.range(-1.0, 1.0),
                    dice.range(-1.0, 1.0),
                    dice.range(0.02, 1.0),
                ]
            })
            .collect();
        Ok(Self {
            shader: solid!(w.gpu, "glow", &[2, 2, 3])?,
            list,
            dice,
            speed: 0.16 * w.speed(),
        })
    }
}

impl Style for Stars {
    fn frame(&mut self, stage: &mut Stage, t: f32, dt: f32) {
        let (w, h) = stage.size();
        let size = (w as f32, h as f32);
        let aspect = size.0 / size.1;
        let px = size.1 / 1080.0;
        // Slower and faster again, gently.
        let speed = self.speed * (1.0 + 0.35 * (t * 0.11).sin());
        // The whole sky turns, hardly.
        let (s, c) = (t * 0.015).sin_cos();
        let mut corners = Vec::new();
        for p in &mut self.list {
            p[2] -= speed * dt;
            if p[2] <= 0.012 {
                *p = [self.dice.range(-1.0, 1.0), self.dice.range(-1.0, 1.0), 1.0];
            }
            let on = |z: f32| {
                let (x, y) = (p[0] * c - p[1] * s, p[0] * s + p[1] * c);
                (x / z * 0.55, y / z * 0.55 * aspect)
            };
            let (a, b) = (on(p[2]), on(p[2] + speed * 0.045));
            if b.0.abs() > 1.1 || b.1.abs() > 1.1 {
                continue;
            }
            let near = 1.0 - p[2];
            let bright = (near * near * 1.6).min(1.0) * (near * 12.0).min(1.0);
            let tint = match (p[0].to_bits() >> 4) % 7 {
                0 => [0.65, 0.78, 1.0],
                1 => [1.0, 0.86, 0.70],
                _ => [0.95, 0.97, 1.0],
            };
            let wide = px * (0.9 + 3.2 * near * near);
            stroke(&mut corners, size, a, b, wide, times(tint, bright));
        }
        stage.draw(BLACK, |s| {
            s.draw(
                &self.shader,
                &Draw {
                    vertices: &corners,
                    blend: Blend::Add,
                    ..Default::default()
                },
            );
        });
    }
}

/// Its corners, where they are and where they go.
type Corners = [((f32, f32), (f32, f32)); 4];

struct Figure {
    corners: Corners,
    /// Where they were.
    past: VecDeque<[(f32, f32); 4]>,
    hue: f32,
}

pub struct Mystify {
    shader: Shader,
    list: Vec<Figure>,
    speed: f32,
    /// Seconds until where they are is kept.
    keep: f32,
}

impl Mystify {
    const ECHOES: usize = 14;

    pub fn new(w: &World<'_>) -> Result<Self> {
        let mut d = w.dice();
        let n = w.amount(1.0, 4.0).round() as usize;
        let hue = d.range(0.0, 1.0);
        let mut fly = || {
            let (way, fast) = (d.angle(), d.range(0.30, 0.55));
            (
                (d.range(-0.9, 0.9), d.range(-0.9, 0.9)),
                (way.cos() * fast, way.sin() * fast),
            )
        };
        let list = (0..n)
            .map(|i| Figure {
                corners: std::array::from_fn(|_| fly()),
                past: VecDeque::new(),
                hue: hue + i as f32 / n as f32,
            })
            .collect();
        Ok(Self {
            shader: solid!(w.gpu, "glow", &[2, 2, 3])?,
            list,
            speed: w.speed(),
            keep: 0.0,
        })
    }
}

impl Style for Mystify {
    fn frame(&mut self, stage: &mut Stage, t: f32, dt: f32) {
        let (w, h) = stage.size();
        let size = (w as f32, h as f32);
        let px = size.1 / 1080.0;
        let dt = dt * self.speed;
        self.keep -= dt;
        let keep = self.keep <= 0.0;
        if keep {
            self.keep = 0.05;
        }
        let mut corners = Vec::new();
        for f in &mut self.list {
            if keep {
                f.past.push_front(f.corners.map(|c| c.0));
                f.past.truncate(Self::ECHOES);
            }
            for (p, v) in &mut f.corners {
                p.0 += v.0 * dt;
                p.1 += v.1 * dt;
                for (x, vx) in [(&mut p.0, &mut v.0), (&mut p.1, &mut v.1)] {
                    if x.abs() > 1.0 {
                        *vx = -x.signum() * vx.abs();
                        *x = x.clamp(-1.0, 1.0);
                    }
                }
            }
            let now = f.corners.map(|c| c.0);
            let all = std::iter::once(&now).chain(&f.past);
            for (k, shape) in all.enumerate() {
                let old = 1.0 - k as f32 / (Self::ECHOES + 1) as f32;
                let color = hsv(f.hue + t * 0.02 - k as f32 * 0.012, 0.85, 1.0);
                for i in 0..4 {
                    let (a, b) = (shape[i], shape[(i + 1) % 4]);
                    let wide = if k == 0 { 2.2 } else { 1.5 };
                    let c = times(color, old * old);
                    stroke(&mut corners, size, a, b, wide * px, c);
                    if k == 0 {
                        // A glow around the first.
                        let c = times(color, 0.10);
                        stroke(&mut corners, size, a, b, 14.0 * px, c);
                    }
                }
            }
        }
        stage.draw(BLACK, |s| {
            s.draw(
                &self.shader,
                &Draw {
                    vertices: &corners,
                    blend: Blend::Add,
                    ..Default::default()
                },
            );
        });
    }
}
