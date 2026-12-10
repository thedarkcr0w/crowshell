//! Ribbons: silk bands that fly through the dark.

use crow_render::stage::{Draw, Shader, Stage};
use crow_render::{Color, Result};

use crate::math::{V3, add, cross, hsv, look, mul, perspective, sub, times, unit};
use crate::styles::{Style, World, solid};

/// Points along a ribbon, and how far apart they are in time.
const POINTS: usize = 170;
const STEP: f32 = 0.032;

struct Ribbon {
    /// How fast it swings each way, and where it began.
    swing: [(f32, f32); 6],
    hue: f32,
    wide: f32,
    start: f32,
}

impl Ribbon {
    /// Where it was at a time.
    fn at(&self, t: f32) -> V3 {
        let s = &self.swing;
        let w = |i: usize| (s[i].0 * t + s[i].1).sin();
        [
            4.6 * (0.62 * w(0) + 0.38 * w(1)),
            2.5 * (0.60 * w(2) + 0.40 * w(3)),
            3.0 * (0.60 * w(4) + 0.40 * w(5)),
        ]
    }
}

pub struct Ribbons {
    shader: Shader,
    list: Vec<Ribbon>,
    speed: f32,
}

impl Ribbons {
    pub fn new(w: &World<'_>) -> Result<Self> {
        let mut d = w.dice();
        let n = w.amount(2.0, 14.0).round() as usize;
        let first = d.range(0.0, 1.0);
        let list = (0..n).map(|i| Ribbon {
            swing: [
                (0.50, 0.21),
                (0.93, 0.2),
                (0.66, 0.2),
                (1.15, 0.25),
                (0.58, 0.2),
                (1.05, 0.2),
            ]
            .map(|(fast, more)| (fast + d.range(-more, more), d.angle())),
            hue: first + i as f32 / n as f32 * 0.85,
            wide: d.range(0.34, 0.62),
            start: d.range(0.0, 400.0),
        });
        Ok(Self {
            list: list.collect(),
            shader: solid!(w.gpu, "lit", &[3, 3, 3])?,
            speed: w.speed(),
        })
    }
}

impl Style for Ribbons {
    fn frame(&mut self, stage: &mut Stage, t: f32, _: f32) {
        let now = t * self.speed;
        let mut corners = Vec::new();
        for (n, r) in self.list.iter().enumerate() {
            let head = r.start + now;
            let mut last: Option<[(V3, V3, V3); 2]> = None;
            for i in 0..POINTS {
                // It grows out of nothing at the beginning.
                let back = i as f32 * STEP;
                if back > now {
                    break;
                }
                let k = i as f32 / (POINTS - 1) as f32;
                let p = r.at(head - back);
                let along = unit(sub(r.at(head - back + 0.01), p));
                // Which way its width goes turns along it.
                let turn = head * 0.5 - back * 1.3 + n as f32;
                let up = [turn.sin() * 0.6, 1.0, turn.cos() * 0.6];
                let side = unit(cross(along, up));
                let normal = cross(side, along);
                // Pointed at both ends, and darker the older it is.
                let wide = r.wide * (k * 14.0).min(1.0).powf(0.6) * (1.0 - k).powf(0.55);
                let color = times(
                    hsv(r.hue + 0.10 * k + now * 0.012, 0.82, 1.0),
                    (1.0 - k).powf(0.75),
                );
                let edge = |sign: f32| {
                    // Bent across, as cloth is: the light runs over it.
                    let m = unit(add(normal, times(side, 0.55 * sign)));
                    (add(p, times(side, wide * sign)), m, color)
                };
                let two = [edge(-1.0), edge(1.0)];
                if let Some(old) = last {
                    for c in [old[0], old[1], two[0], two[0], old[1], two[1]] {
                        corners.extend(c.0);
                        corners.extend(c.1);
                        corners.extend(c.2);
                    }
                }
                last = Some(two);
            }
        }
        let eye = [0.0, 0.0, -9.5];
        stage.draw(Some(Color::rgba(0, 0, 0, 1.0)), |s| {
            let m = mul(
                &perspective(0.75, s.aspect(), 0.5, 60.0),
                &look(eye, [0.0; 3]),
            );
            let mut u = m.concat();
            u.extend([eye[0], eye[1], eye[2], 0.55, 1.0]);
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
