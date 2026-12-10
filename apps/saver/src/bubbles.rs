//! Bubbles: soap bubbles that float over the desktop and bump into each other.

use crow_render::stage::{Blend, Draw, Picture, Shader, Stage};
use crow_render::{Pixels, Result};

use crate::styles::{Style, World, full, quad, solid};

struct Bubble {
    /// Middle, speed and radius, in pixels.
    at: (f32, f32),
    v: (f32, f32),
    r: f32,
    seed: f32,
    /// When it came, in seconds.
    born: f32,
}

pub struct Bubbles {
    shader: Shader,
    backdrop: Shader,
    behind: Picture,
    /// What is behind is a picture of the desktop.
    desktop: bool,
    list: Vec<Bubble>,
    speed: f32,
}

impl Bubbles {
    pub fn new(w: &World<'_>) -> Result<Self> {
        let mut d = w.dice();
        let (sw, sh) = (w.size.0 as f32, w.size.1 as f32);
        let small = sw.min(sh);
        let n = w.amount(6.0, 34.0) as usize;
        let mut list: Vec<Bubble> = Vec::new();
        for i in 0..n {
            let r = small * d.range(0.045, 0.105);
            // Where there is room; a few tries will do.
            let mut at = (0.0, 0.0);
            for _ in 0..40 {
                at = (d.range(r, (sw - r).max(r)), d.range(r, (sh - r).max(r)));
                let free = |b: &Bubble| (b.at.0 - at.0).hypot(b.at.1 - at.1) > b.r + r;
                if list.iter().all(free) {
                    break;
                }
            }
            let (way, fast) = (d.angle(), small * d.range(0.04, 0.11));
            list.push(Bubble {
                at,
                v: (way.cos() * fast, way.sin() * fast),
                r,
                seed: d.range(0.0, 1.0),
                born: i as f32 * 0.22,
            });
        }
        let (desktop, pixels) = match &w.behind {
            Some(p) if w.saver.desktop => (true, p),
            _ => (
                false,
                &Pixels {
                    width: 1,
                    height: 1,
                    data: vec![18, 10, 6, 255],
                },
            ),
        };
        Ok(Self {
            shader: solid!(w.gpu, "bubbles", &[2, 2, 3])?,
            backdrop: full!(w.gpu, "backdrop")?,
            behind: w.gpu.picture(pixels)?,
            desktop,
            list,
            speed: w.speed(),
        })
    }

    fn float(&mut self, (w, h): (f32, f32), t: f32, dt: f32) {
        let dt = dt * self.speed;
        for b in &mut self.list {
            b.at.0 += b.v.0 * dt;
            b.at.1 += b.v.1 * dt;
            // Off the walls.
            if b.at.0 < b.r {
                b.v.0 = b.v.0.abs();
            } else if b.at.0 > w - b.r {
                b.v.0 = -b.v.0.abs();
            }
            if b.at.1 < b.r {
                b.v.1 = b.v.1.abs();
            } else if b.at.1 > h - b.r {
                b.v.1 = -b.v.1.abs();
            }
        }
        for i in 0..self.list.len() {
            let (a, rest) = self.list[i..].split_at_mut(1);
            let a = &mut a[0];
            for b in rest {
                let (dx, dy) = (b.at.0 - a.at.0, b.at.1 - a.at.1);
                let far = dx.hypot(dy);
                if far >= a.r + b.r || far < 1.0 || a.born > t || b.born > t {
                    continue;
                }
                let (nx, ny) = (dx / far, dy / far);
                // As balls do, heavier the bigger they are.
                let (ma, mb) = (a.r * a.r, b.r * b.r);
                let closing = (b.v.0 - a.v.0) * nx + (b.v.1 - a.v.1) * ny;
                if closing < 0.0 {
                    let push = 2.0 * closing / (ma + mb);
                    a.v.0 += push * mb * nx;
                    a.v.1 += push * mb * ny;
                    b.v.0 -= push * ma * nx;
                    b.v.1 -= push * ma * ny;
                }
                // Not inside each other.
                let over = (a.r + b.r - far) / 2.0;
                a.at = (a.at.0 - nx * over, a.at.1 - ny * over);
                b.at = (b.at.0 + nx * over, b.at.1 + ny * over);
            }
        }
    }
}

impl Style for Bubbles {
    fn frame(&mut self, stage: &mut Stage, t: f32, dt: f32) {
        let (w, h) = stage.size();
        let (w, h) = (w as f32, h as f32);
        self.float((w, h), t, dt);
        let mut corners = Vec::new();
        for b in self.list.iter().filter(|b| b.born <= t) {
            // It is blown up, and wobbles a little.
            let grown = 1.0 - (1.0 - (t - b.born) / 0.7).clamp(0.0, 1.0).powi(3);
            let r = b.r * grown.max(0.02);
            let sway = 0.012 * (t * 2.1 + b.seed * 40.0).sin();
            let (rx, ry) = (r * (1.0 + sway), r * (1.0 - sway));
            let corner = |sx: f32, sy: f32| {
                // A pixel of room for the edge.
                let k = 1.0 + 1.0 / r;
                let (x, y) = (b.at.0 + sx * rx * k, b.at.1 + sy * ry * k);
                [
                    x / w * 2.0 - 1.0,
                    1.0 - y / h * 2.0,
                    sx * k,
                    sy * k,
                    r,
                    b.seed,
                    t,
                ]
            };
            let c = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
            quad(&mut corners, c.map(|(x, y)| corner(x, y)));
        }
        stage.draw(None, |s| {
            let kind = f32::from(u8::from(self.desktop));
            s.draw(
                &self.backdrop,
                &Draw {
                    uniforms: &[kind, 0.0, 0.0, 0.0, 0.035, 0.06, 0.11],
                    pictures: &[&self.behind],
                    ..Default::default()
                },
            );
            s.draw(
                &self.shader,
                &Draw {
                    vertices: &corners,
                    uniforms: &[w, h],
                    pictures: &[&self.behind],
                    blend: Blend::Over,
                    ..Default::default()
                },
            );
        });
    }
}
