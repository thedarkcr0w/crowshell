//! 3D Text: the time, or words of the user's, as a solid thing that turns in space.

use crow_render::stage::{Draw, Shader, Stage};
use crow_render::{Renderer, Result, Shape, WEIGHT_BOLD};
use crow_win32::clock;

use crate::math::{V3, add, cross, hsv, look, mul, perspective, sub, times, turn, unit};
use crate::styles::{Style, World, full, solid};

/// Half of how thick it is, for text 1 high; and the slope of its edges.
const THICK: f32 = 0.16;

pub struct Text {
    shader: Shader,
    backdrop: Shader,
    renderer: Renderer,
    clock: bool,
    shown: String,
    shape: Shape,
    /// How wide it counts as, so a clock does not jump every second.
    width: f32,
    speed: f32,
    phase: f32,
}

impl Text {
    pub fn new(w: &World<'_>) -> Result<Self> {
        let mut s = Self {
            shader: solid!(w.gpu, "lit", &[3, 3, 3])?,
            backdrop: full!(w.gpu, "backdrop")?,
            renderer: w.renderer.clone(),
            clock: w.saver.clock,
            shown: String::new(),
            shape: Shape::default(),
            width: 1.0,
            speed: w.speed(),
            phase: w.dice().range(0.0, 60.0),
        };
        s.say(match w.saver.clock {
            true => time(),
            false => w.saver.text.clone(),
        });
        Ok(s)
    }

    fn say(&mut self, text: String) {
        if text == self.shown {
            return;
        }
        let r = &self.renderer;
        if let Ok(s) = r.shape(&text, "Segoe UI Variable Display", WEIGHT_BOLD) {
            let same = text.len() == self.shown.len();
            self.width = if same {
                self.width.max(s.width)
            } else {
                s.width
            };
            self.shape = s;
        }
        self.shown = text;
    }

    /// Its corners: place (turned, then moved by `drift`), which way its surface looks, color.
    fn solid(&self, turned: impl Fn(V3) -> V3, drift: V3, size: f32, hue: f32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut corner = |p: V3, n: V3, c: V3| {
            out.extend(add(turned(times(p, size)), drift));
            out.extend(turned(n));
            out.extend(c);
        };
        let color = |x: f32| hsv(hue + x / self.width * 0.16, 0.72, 0.95);
        for t in &self.shape.triangles {
            for (z, n) in [(-THICK, -1.0), (THICK, 1.0)] {
                for (x, y) in t {
                    corner([*x, -y, z], [0.0, 0.0, n], color(*x));
                }
            }
        }
        for line in &self.shape.outlines {
            let n = line.len();
            let p = |i: usize| [line[i % n].0, -line[i % n].1, 0.0f32];
            // Which way each piece of the line looks; around curves it changes smoothly.
            let face = |i: usize| {
                let d = sub(p(i + 1), p(i));
                unit(cross(d, [0.0, 0.0, 1.0]))
            };
            let flat = |i: usize| {
                let d = sub(p(i + 1), p(i));
                d[0].hypot(d[1]) < 1e-5
            };
            let pieces: Vec<usize> = (0..n).filter(|i| !flat(*i)).collect();
            for (k, &i) in pieces.iter().enumerate() {
                let m = pieces.len();
                let here = face(i);
                let mix = |other: usize| {
                    let o = face(pieces[other % m]);
                    let close = o[0] * here[0] + o[1] * here[1] > 0.6;
                    if close { unit(add(here, o)) } else { here }
                };
                let (n0, n1) = (mix(k + m - 1), mix(k + 1));
                let (a, b) = (p(i), p(i + 1));
                let at = |p: V3, z: f32| [p[0], p[1], z];
                let dim = |x: f32| times(color(x), 0.75);
                for (q, z, m) in [
                    (a, -THICK, n0),
                    (b, -THICK, n1),
                    (a, THICK, n0),
                    (a, THICK, n0),
                    (b, -THICK, n1),
                    (b, THICK, n1),
                ] {
                    corner(at(q, z), m, dim(q[0]));
                }
            }
        }
        out
    }
}

/// "21:07:45", as this PC writes it, with seconds.
fn time() -> String {
    let now = clock::now();
    let short = String::from_utf16_lossy(&now.time_short());
    // Between the digits and what comes after them ("9:07 PM").
    let end = short
        .rfind(|c: char| c.is_ascii_digit())
        .map_or(short.len(), |i| i + 1);
    let (digits, rest) = short.split_at(end);
    format!("{digits}:{:02}{rest}", now.second())
}

impl Style for Text {
    fn frame(&mut self, stage: &mut Stage, t: f32, _: f32) {
        if self.clock {
            self.say(time());
        }
        let a = self.phase + t * self.speed;
        let turned = turn(0.62 * (a * 0.55).sin(), 0.26 * (a * 0.41).sin());
        let drift = [0.55 * (a * 0.23).sin(), 0.45 * (a * 0.31).sin(), 0.0];
        let aspect = stage.size().0 as f32 / stage.size().1 as f32;
        // As wide as three fifths of the screen, but not higher than two.
        let size = (4.0 * aspect / self.width).min(2.6);
        let corners = self.solid(turned, drift, size, a * 0.015);
        let eye = [0.0, 0.0, -9.0];
        stage.draw(Some(crow_render::Color::rgba(0, 0, 0, 1.0)), |s| {
            s.draw(
                &self.backdrop,
                &Draw {
                    uniforms: &[0.0, 0.0, 0.0, 0.0, 0.035, 0.04, 0.06],
                    ..Default::default()
                },
            );
            let m = mul(&perspective(0.75, aspect, 1.0, 40.0), &look(eye, [0.0; 3]));
            let mut u = m.concat();
            u.extend([eye[0], eye[1], eye[2], 0.8, 1.0]);
            s.draw(
                &self.shader,
                &Draw {
                    vertices: &corners,
                    uniforms: &u,
                    depth: true,
                    ..Default::default()
                },
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_has_seconds() {
        let t = time();
        assert!(t.matches(':').count() >= 2, "{t}");
    }
}
