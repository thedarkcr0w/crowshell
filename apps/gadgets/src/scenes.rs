//! Drawn wallpapers, one for each theme: what a theme's picture shows behind its gadgets,
//! and the wallpaper it brings along, if the user wants it to. They are drawn in any size.

use core::f32::consts::TAU;

use crow_render::{Canvas, Color, Paint, Rect};

use crate::gadget::{black, white};
use crate::pictures;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    Mist,
    Night,
    Paper,
    Aurora,
    Hills,
    Terminal,
    Mono,
    Studio,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::rgba(r, g, b, 1.0)
}

/// Numbers that look like chance, from 0 to 1.
fn chance(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    ((x ^ (x >> 16)) & 0xFF_FFFF) as f32 / 16_777_215.0
}

/// A mountain range over the width of `r`, about `at` of its height.
fn range(r: Rect, at: f32, high: f32, seed: f32) -> Vec<(f32, f32)> {
    let mut v = vec![(r.x, r.bottom() + 1.0)];
    for i in 0..=160 {
        let t = i as f32 / 160.0;
        let mut y = 0.0;
        let (mut a, mut f) = (0.5, 1.3);
        for k in 0..6 {
            let p = t * f + seed * (1.0 + k as f32 * 0.7);
            // Ridges: waves with sharp tops.
            y += a * (1.0 - ((p * TAU).sin() * 0.5 + (p * 1.7 * TAU).cos() * 0.5).abs() * 2.0);
            a *= 0.5;
            f *= 1.9;
        }
        v.push((r.x + t * r.w, r.y + (at - y * high) * r.h));
    }
    v.push((r.right(), r.bottom() + 1.0));
    v
}

/// Soft hills.
fn hills(r: Rect, at: f32, waves: &[(f32, f32, f32)]) -> Vec<(f32, f32)> {
    let mut v = vec![(r.x, r.bottom() + 1.0)];
    for i in 0..=96 {
        let t = i as f32 / 96.0;
        let y: f32 = waves
            .iter()
            .map(|(h, turns, from)| h * ((t * turns + from) * TAU).sin())
            .sum();
        v.push((r.x + t * r.w, r.y + (at + y) * r.h));
    }
    v.push((r.right(), r.bottom() + 1.0));
    v
}

fn glow(c: &mut Canvas<'_>, r: Rect, (x, y, d): (f32, f32, f32), color: Color) {
    let at = (r.x + x * r.w, r.y + y * r.h);
    c.fill_circle_radial(at, d * r.w, color, color.with_alpha(0.0));
}

fn down(c: &mut Canvas<'_>, r: Rect, a: Color, b: Color) {
    c.fill_round_rects_paint(&[r], 0.0, &Paint::down(r, a, b));
}

impl Scene {
    pub fn draw(self, c: &mut Canvas<'_>, r: Rect) {
        c.clip(r, |c| self.paint(c, r));
    }

    fn paint(self, c: &mut Canvas<'_>, r: Rect) {
        match self {
            Scene::Mist => {
                down(c, r, rgb(92, 122, 158), rgb(226, 206, 196));
                glow(c, r, (0.68, 0.44, 0.34), Color::rgba(255, 236, 214, 0.85));
                for (at, high, seed, k) in [
                    (0.60, 0.16, 0.31, 0.22),
                    (0.68, 0.15, 1.72, 0.40),
                    (0.77, 0.14, 3.05, 0.62),
                    (0.88, 0.14, 4.41, 0.86),
                ] {
                    let v = range(r, at, high, seed);
                    let far = rgb(178, 182, 198);
                    let near = rgb(44, 58, 78);
                    let mix = |a: f32, b: f32| a + (b - a) * k;
                    let top = Color {
                        r: mix(far.r, near.r),
                        g: mix(far.g, near.g),
                        b: mix(far.b, near.b),
                        a: 1.0,
                    };
                    let foot = Color {
                        r: mix(0.86, top.r),
                        g: mix(0.82, top.g),
                        b: mix(0.82, top.b),
                        a: 1.0,
                    };
                    let band = Rect::new(r.x, r.y + (at - high) * r.h, r.w, r.h * 0.36);
                    c.fill_polygon_paint(&v, &Paint::down(band, top, foot));
                }
            }
            Scene::Night => {
                down(c, r, rgb(12, 8, 34), rgb(42, 12, 66));
                glow(c, r, (0.16, 0.10, 0.5), Color::rgba(32, 90, 220, 0.32));
                glow(c, r, (0.50, 0.66, 0.5), Color::rgba(255, 54, 148, 0.42));
                let ground = r.y + r.h * 0.66;
                // A striped sun.
                let (x, d) = (r.x + r.w * 0.5, r.w * 0.135);
                let sun = Rect::new(x - d, ground - d * 1.5, 2.0 * d, 2.0 * d);
                let top = Rect::new(sun.x, sun.y, sun.w, (ground - sun.y).max(0.0));
                c.clip(top, |c| {
                    let p = Paint::down(sun, rgb(255, 214, 96), rgb(255, 46, 146));
                    c.fill_round_rects_paint(&[sun], d, &p);
                    for i in 0..6 {
                        let t = i as f32 / 6.0;
                        let y = sun.y + sun.h * (0.40 + 0.42 * t);
                        let h = sun.h * (0.008 + 0.026 * t);
                        // As wide as the sun is there.
                        let off = ((y - (sun.y + d)) / d).clamp(-1.0, 1.0);
                        let half = d * (1.0 - off * off).sqrt() + 1.0;
                        c.fill_rect(Rect::new(x - half, y, 2.0 * half, h), rgb(62, 16, 80));
                    }
                });
                let floor = Rect::new(r.x, ground, r.w, r.bottom() - ground);
                down(c, floor, rgb(30, 8, 56), rgb(8, 6, 24));
                let line = Color::rgba(255, 70, 190, 0.55);
                let w = (r.h / 900.0).max(0.6);
                for i in 0..14 {
                    let t = (i as f32 / 13.0).powf(2.4);
                    let y = ground + floor.h * t;
                    let a = 0.22 + 0.6 * t;
                    c.line(
                        (r.x, y),
                        (r.right(), y),
                        line.with_alpha(line.a * a),
                        w * (0.6 + t),
                    );
                }
                for i in -22..=22 {
                    let x0 = r.x + r.w * (0.5 + i as f32 * 0.022);
                    let x1 = r.x + r.w * (0.5 + i as f32 * 0.17);
                    c.line((x0, ground), (x1, r.bottom()), line.with_alpha(0.28), w);
                }
                c.fill_rect(
                    Rect::new(r.x, ground - w, r.w, w * 2.0),
                    Color::rgba(255, 120, 220, 0.9),
                );
                for i in 0..90 {
                    let x = r.x + chance(i) * r.w;
                    let y = r.y + chance(i + 500).powf(1.4) * r.h * 0.56;
                    let k = (0.5 + chance(i + 900)) * r.w / 1900.0;
                    c.fill_ellipse(x, y, k, k, white(0.25 + 0.5 * chance(i + 70)));
                }
            }
            Scene::Paper => {
                down(c, r, rgb(244, 238, 228), rgb(232, 222, 208));
                let u = r.w / 1000.0;
                let mid = (r.x + r.w * 0.73, r.y + r.h * 0.40);
                c.fill_ellipse(mid.0, mid.1, 168.0 * u, 168.0 * u, rgb(226, 122, 92));
                let v = hills(r, 0.80, &[(0.07, 0.8, 0.10), (0.015, 2.1, 0.4)]);
                c.fill_polygon(&v, rgb(214, 190, 158));
                let v = hills(r, 0.90, &[(0.06, 0.7, 0.62), (0.012, 2.6, 0.1)]);
                c.fill_polygon(&v, rgb(124, 138, 118));
                let v = hills(r, 0.985, &[(0.035, 0.9, 0.2)]);
                c.fill_polygon(&v, rgb(58, 74, 70));
                for i in 0..1400 {
                    let x = r.x + chance(i) * r.w;
                    let y = r.y + chance(i + 4000) * r.h;
                    let k = 0.4 * u * (0.6 + chance(i + 9000));
                    c.fill_ellipse(x, y, k, k, black(0.05));
                }
            }
            Scene::Aurora => {
                down(c, r, rgb(6, 14, 34), rgb(16, 52, 72));
                for i in 0..130 {
                    let x = r.x + chance(i + 33) * r.w;
                    let y = r.y + chance(i + 700) * r.h * 0.8;
                    let k = (0.4 + chance(i + 90)) * r.w / 2000.0;
                    c.fill_ellipse(x, y, k, k, white(0.2 + 0.6 * chance(i + 41)));
                }
                // Curtains of light: thin upright strips beside each other.
                for (color, at, high, seed, a) in [
                    (rgb(120, 92, 255), 0.44, 0.42, 2.2, 0.13),
                    (rgb(52, 222, 180), 0.52, 0.46, 0.6, 0.19),
                    (rgb(84, 255, 158), 0.60, 0.30, 4.0, 0.19),
                ] {
                    let n = (r.w / 3.0).clamp(80.0, 640.0) as usize;
                    let step = r.w / n as f32;
                    // Edges as whole pixels: no seams between the strips.
                    c.jagged(true);
                    for i in 0..n {
                        let t = i as f32 / n as f32;
                        let sway = ((t * 1.6 + seed) * TAU).sin() * 0.07
                            + ((t * 3.7 + seed * 1.3) * TAU).sin() * 0.025;
                        let strong = 0.45 + 0.55 * ((t * 2.3 + seed * 0.7) * TAU).sin().powi(2);
                        let h = r.h * high * (0.55 + 0.45 * ((t * 5.1 + seed) * TAU).sin().abs());
                        let foot = r.y + r.h * (at + sway);
                        let k = color.with_alpha(a * strong);
                        let body = Rect::new(r.x + i as f32 * step, foot - h, step, h);
                        c.fill_round_rects_paint(
                            &[body],
                            0.0,
                            &Paint::down(body, k.with_alpha(0.0), k),
                        );
                        let below = Rect::new(body.x, foot, body.w, r.h * 0.035);
                        c.fill_round_rects_paint(
                            &[below],
                            0.0,
                            &Paint::down(below, k, k.with_alpha(0.0)),
                        );
                    }
                    c.jagged(false);
                }
                let v = range(r, 0.86, 0.12, 0.83);
                c.fill_polygon(&v, rgb(10, 26, 40));
                let v = range(r, 0.96, 0.10, 2.44);
                c.fill_polygon(&v, rgb(4, 12, 20));
            }
            Scene::Hills => pictures::Scene::Hills.draw(c, r),
            Scene::Terminal => {
                down(c, r, rgb(10, 14, 13), rgb(6, 9, 9));
                glow(c, r, (0.5, 0.5, 0.62), Color::rgba(40, 190, 120, 0.10));
                let step = r.h / 270.0;
                let mut y = r.y;
                while y < r.bottom() {
                    c.fill_rect(Rect::new(r.x, y, r.w, step * 0.45), black(0.22));
                    y += step;
                }
            }
            Scene::Mono => {
                down(c, r, rgb(52, 53, 57), rgb(22, 22, 25));
                let u = r.w / 1000.0;
                let mid = (r.x + r.w * 0.80, r.y + r.h * 0.66);
                for (k, a) in [(330.0, 0.035), (250.0, 0.045), (172.0, 0.06), (96.0, 0.08)] {
                    c.fill_ellipse(mid.0, mid.1, k * u, k * u, white(a));
                }
                glow(c, r, (0.1, 0.0, 0.6), white(0.10));
            }
            Scene::Studio => {
                down(c, r, rgb(20, 38, 58), rgb(14, 22, 36));
                glow(c, r, (0.88, 0.08, 0.62), Color::rgba(255, 126, 78, 0.80));
                glow(c, r, (0.62, 0.80, 0.50), Color::rgba(190, 58, 120, 0.55));
                glow(c, r, (0.08, 0.90, 0.52), Color::rgba(26, 156, 168, 0.62));
                glow(c, r, (0.22, 0.10, 0.42), Color::rgba(60, 86, 190, 0.45));
            }
        }
    }
}
