//! Pipes: they grow through space until it is full, then begin again.

use std::collections::HashSet;

use crow_render::stage::{Blend, Draw, Shader, Stage};
use crow_render::{Color, Result};

use crate::math::{Dice, M4, V3, add, cross, hsv, look, mul, perspective, times, turn, unit};
use crate::styles::{Style, World, full, solid};

/// Half the space, in cells.
const HALF: [i32; 3] = [11, 6, 6];
const RADIUS: f32 = 0.22;
const SIDES: usize = 20;
/// The space is full after so many cells.
const ENOUGH: usize = 1000;
const FADE: f32 = 1.6;

const WAYS: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

struct Pipe {
    at: [i32; 3],
    way: usize,
    color: V3,
    left: usize,
}

pub struct Pipes {
    shader: Shader,
    dark: Shader,
    dice: Dice,
    taken: HashSet<[i32; 3]>,
    list: Vec<Pipe>,
    /// How many grow at once.
    many: usize,
    /// Seconds until the next cell.
    wait: f32,
    step: f32,
    camera: (M4, V3),
    /// Seconds of fading away that are left.
    fading: f32,
    began: bool,
}

fn point(p: [i32; 3]) -> V3 {
    p.map(|n| n as f32)
}

fn vertex(out: &mut Vec<f32>, p: V3, n: V3, c: V3) {
    out.extend(p);
    out.extend(n);
    out.extend(c);
}

/// A piece of pipe from `a` to `b`.
fn tube(out: &mut Vec<f32>, a: V3, b: V3, r: f32, color: V3) {
    let along = unit(std::array::from_fn(|i| b[i] - a[i]));
    let x = if along[1].abs() > 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = unit(cross(along, x));
    let v = cross(along, u);
    let ring = |i: usize| {
        let (s, c) = (i as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
        add(times(u, c), times(v, s))
    };
    for i in 0..SIDES {
        let (m, n) = (ring(i), ring(i + 1));
        for (p, d) in [(a, m), (b, m), (a, n), (a, n), (b, m), (b, n)] {
            vertex(out, add(p, times(d, r)), d, color);
        }
    }
}

fn ball(out: &mut Vec<f32>, at: V3, r: f32, color: V3) {
    const ROWS: usize = 14;
    let dir = |i: usize, j: usize| {
        let (sa, ca) = (i as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
        let (sb, cb) = (j as f32 / ROWS as f32 * std::f32::consts::PI).sin_cos();
        [ca * sb, cb, sa * sb]
    };
    for i in 0..SIDES {
        for j in 0..ROWS {
            let q = [dir(i, j), dir(i + 1, j), dir(i, j + 1), dir(i + 1, j + 1)];
            for k in [0, 1, 2, 2, 1, 3] {
                vertex(out, add(at, times(q[k], r)), q[k], color);
            }
        }
    }
}

impl Pipes {
    pub fn new(w: &World<'_>) -> Result<Self> {
        Ok(Self {
            shader: solid!(w.gpu, "lit", &[3, 3, 3])?,
            dark: full!(w.gpu, "veil")?,
            dice: w.dice(),
            taken: HashSet::new(),
            list: Vec::new(),
            many: w.amount(1.0, 6.0).round() as usize,
            wait: 0.0,
            step: 0.055 / w.speed(),
            camera: Default::default(),
            fading: 0.0,
            began: false,
        })
    }

    fn free(&self, p: [i32; 3]) -> bool {
        (0..3).all(|i| p[i].abs() <= HALF[i]) && !self.taken.contains(&p)
    }

    fn begin(&mut self, aspect: f32) {
        self.taken.clear();
        self.list.clear();
        let d = &mut self.dice;
        let turned = turn(d.range(-0.5, 0.5), d.range(-0.25, 0.25));
        let eye = turned([0.0, 0.0, -19.0]);
        let m = mul(&perspective(0.80, aspect, 1.0, 80.0), &look(eye, [0.0; 3]));
        self.camera = (m, eye);
    }

    /// A new pipe somewhere free.
    fn sprout(&mut self, out: &mut Vec<f32>) -> Option<Pipe> {
        for _ in 0..60 {
            let d = &mut self.dice;
            let at: [i32; 3] =
                std::array::from_fn(|i| d.below(2 * HALF[i] as usize + 1) as i32 - HALF[i]);
            if !self.free(at) {
                continue;
            }
            let d = &mut self.dice;
            let color = match d.below(5) {
                0 => [0.78, 0.80, 0.84], // steel
                _ => hsv(d.range(0.0, 1.0), d.range(0.65, 0.95), 0.9),
            };
            let p = Pipe {
                at,
                way: d.below(6),
                color,
                left: 30 + d.below(70),
            };
            self.taken.insert(at);
            ball(out, point(at), RADIUS * 1.45, color);
            return Some(p);
        }
        None
    }

    /// Grows a pipe by a cell; false when it ends.
    fn grow(&mut self, p: &mut Pipe, out: &mut Vec<f32>) -> bool {
        let go = |w: usize| -> [i32; 3] { std::array::from_fn(|i| p.at[i] + WAYS[w][i]) };
        let open: Vec<usize> = (0..6).filter(|&w| self.free(go(w))).collect();
        if open.is_empty() || p.left == 0 {
            ball(out, point(p.at), RADIUS * 1.45, p.color);
            return false;
        }
        // Mostly straight on.
        let way = match open.contains(&p.way) && self.dice.below(100) < 68 {
            true => p.way,
            false => open[self.dice.below(open.len())],
        };
        let next = go(way);
        if way != p.way {
            // Around a corner: mostly a ball, sometimes just a bend.
            let big = if self.dice.below(4) > 0 { 1.45 } else { 1.0 };
            ball(out, point(p.at), RADIUS * big, p.color);
        }
        tube(out, point(p.at), point(next), RADIUS, p.color);
        self.taken.insert(next);
        (p.at, p.way, p.left) = (next, way, p.left - 1);
        true
    }
}

impl Style for Pipes {
    fn frame(&mut self, stage: &mut Stage, _: f32, dt: f32) {
        let aspect = stage.size().0 as f32 / stage.size().1 as f32;
        let mut clear = None;
        let mut fresh = Vec::new();
        if self.fading > 0.0 {
            self.fading -= dt;
            if self.fading > 0.0 {
                let veil = Draw {
                    uniforms: &[1.0 - (-dt * 4.0).exp()],
                    blend: Blend::Over,
                    ..Default::default()
                };
                stage.draw(None, |s| s.draw(&self.dark, &veil));
                return;
            }
            self.began = false;
        }
        if !self.began {
            self.began = true;
            self.begin(aspect);
            clear = Some(Color::rgba(0, 0, 0, 1.0));
        }
        self.wait -= dt;
        while self.wait <= 0.0 {
            self.wait += self.step;
            let mut list = std::mem::take(&mut self.list);
            list.retain_mut(|p| self.grow(p, &mut fresh));
            self.list = list;
            if self.taken.len() >= ENOUGH {
                if self.list.is_empty() {
                    self.fading = FADE;
                }
                self.list.iter_mut().for_each(|p| p.left = p.left.min(12));
                break;
            }
            while self.list.len() < self.many {
                match self.sprout(&mut fresh) {
                    Some(p) => self.list.push(p),
                    None => {
                        self.fading = FADE;
                        break;
                    }
                }
            }
        }
        let (m, eye) = self.camera;
        let mut u = m.concat();
        u.extend([eye[0], eye[1], eye[2], 0.75, 1.0]);
        // What was drawn before stays; only what is new is added.
        stage.draw(clear, |s| {
            s.draw(
                &self.shader,
                &Draw {
                    vertices: &fresh,
                    uniforms: &u,
                    depth: true,
                    ..Default::default()
                },
            );
        });
    }
}
