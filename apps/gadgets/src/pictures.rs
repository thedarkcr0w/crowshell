//! Pictures for gadgets: found and decoded on a worker, cut to the shape they are shown in;
//! and three drawn ones for when there are none.

use std::path::{Path, PathBuf};

use crow_render::{Canvas, Color, Pixels, Rect, Renderer};

use crate::gadget::{black, white};

const KINDS: [&str; 10] = [
    "jpg", "jpeg", "jfif", "png", "bmp", "gif", "webp", "heic", "tif", "tiff",
];
/// Folders are looked into this deep, and for so many pictures.
const DEPTH: u32 = 3;
const MANY: usize = 3000;

pub fn is_picture(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| KINDS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The pictures in a folder and its subfolders.
pub fn find(folder: &Path) -> Vec<PathBuf> {
    fn look(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            if out.len() >= MANY {
                return;
            }
            let p = e.path();
            match e.file_type() {
                // Not through links, which may lead in a circle.
                Ok(t) if t.is_dir() && depth > 0 => look(&p, depth - 1, out),
                Ok(t) if t.is_file() && is_picture(&p) => out.push(p),
                _ => {}
            }
        }
    }
    let mut v = Vec::new();
    look(folder, DEPTH, &mut v);
    v
}

/// The middle of a picture in the shape of `w` x `h` pixels, and no larger than that.
pub fn cut(p: &Pixels, (w, h): (u32, u32)) -> Pixels {
    let cw = p.width.min((p.height * w).div_ceil(h.max(1))).max(1);
    let ch = p.height.min((p.width * h).div_ceil(w.max(1))).max(1);
    let (x0, y0) = ((p.width - cw) / 2, (p.height - ch) / 2);
    let mut data = Vec::with_capacity((cw * ch * 4) as usize);
    for y in 0..ch {
        let from = (((y0 + y) * p.width + x0) * 4) as usize;
        data.extend_from_slice(&p.data[from..from + (cw * 4) as usize]);
    }
    Pixels {
        width: cw,
        height: ch,
        data,
    }
}

/// Decodes a picture to cover `w` x `h` pixels, cut to that shape. Slow: on a worker.
pub fn cover(path: &Path, (w, h): (u32, u32)) -> Option<Pixels> {
    let r = Renderer::new().ok()?;
    let path = path.to_string_lossy();
    let (iw, ih) = r.file_image_size(&path).ok()?;
    let (iw, ih) = (iw.max(1) as f32, ih.max(1) as f32);
    let (w_, h_) = (w as f32, h as f32);
    // Large enough also when the picture turns out to lie on its side.
    let s = (w_ / iw).max(h_ / ih).max(w_ / ih).max(h_ / iw).min(1.0);
    let most = (iw.max(ih) * s).ceil() as u32;
    let photo = r.decode_photo(&path, (most, most), 0).ok()?;
    Some(cut(&photo.pixels, (w, h)))
}

/// A drawn picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    Hills,
    Dusk,
    Night,
}

/// A hill's outline over the width of `r`: waves about `at` of its height.
fn ridge(r: Rect, at: f32, waves: &[(f32, f32, f32)]) -> Vec<(f32, f32)> {
    let mut v = vec![(r.x, r.bottom())];
    for i in 0..=32 {
        let t = i as f32 / 32.0;
        let y: f32 = waves
            .iter()
            .map(|(height, turns, from)| {
                height * ((t * turns + from) * core::f32::consts::TAU).sin()
            })
            .sum();
        v.push((r.x + t * r.w, r.y + (at + y) * r.h));
    }
    v.push((r.right(), r.bottom()));
    v
}

impl Scene {
    pub fn draw(self, c: &mut Canvas<'_>, r: Rect) {
        let rgb = |r, g, b| Color::rgba(r, g, b, 1.0);
        let dot = |c: &mut Canvas<'_>, x: f32, y: f32, d: f32, color: Color| {
            c.fill_ellipse(r.x + x * r.w, r.y + y * r.h, d * r.w, d * r.w, color);
        };
        match self {
            Scene::Hills => {
                c.fill_round_rect_vgradient(r, 0.0, rgb(40, 118, 220), rgb(188, 226, 255));
                for (x, y, d) in [
                    (0.20, 0.22, 0.07),
                    (0.27, 0.19, 0.09),
                    (0.36, 0.23, 0.07),
                    (0.70, 0.33, 0.06),
                    (0.77, 0.30, 0.08),
                    (0.85, 0.34, 0.06),
                ] {
                    dot(c, x, y, d, rgb(232, 243, 255));
                }
                let back = ridge(r, 0.64, &[(0.06, 0.8, 0.45)]);
                c.fill_polygon(&back, rgb(96, 172, 84));
                let front = ridge(r, 0.74, &[(0.10, 0.7, 0.95), (0.015, 2.0, 0.3)]);
                c.fill_polygon(&front, rgb(62, 146, 52));
                let near = ridge(r, 0.93, &[(0.06, 0.6, 0.5)]);
                c.fill_polygon(&near, rgb(44, 118, 40));
            }
            Scene::Dusk => {
                c.fill_round_rect_vgradient(r, 0.0, rgb(52, 36, 110), rgb(255, 150, 84));
                dot(c, 0.62, 0.56, 0.17, Color::rgba(255, 222, 150, 0.25));
                dot(c, 0.62, 0.56, 0.12, rgb(255, 226, 160));
                let far = ridge(r, 0.66, &[(0.07, 1.4, 0.1), (0.03, 4.0, 0.6)]);
                c.fill_polygon(&far, rgb(112, 60, 110));
                let near = ridge(r, 0.80, &[(0.08, 1.1, 0.6), (0.02, 5.0, 0.2)]);
                c.fill_polygon(&near, rgb(52, 30, 70));
            }
            Scene::Night => {
                c.fill_round_rect_vgradient(r, 0.0, rgb(6, 10, 34), rgb(34, 58, 110));
                for i in 0..28u32 {
                    let x = (i * 37 % 101) as f32 / 101.0;
                    let y = (i * 53 % 89) as f32 / 89.0 * 0.6;
                    dot(c, x, y, 0.004 + (i % 3) as f32 * 0.002, white(0.8));
                }
                dot(c, 0.72, 0.24, 0.13, white(0.07));
                dot(c, 0.72, 0.24, 0.09, rgb(246, 244, 226));
                dot(c, 0.69, 0.22, 0.02, black(0.07));
                dot(c, 0.75, 0.27, 0.028, black(0.06));
                let far = ridge(r, 0.72, &[(0.08, 1.2, 0.3), (0.03, 3.0, 0.1)]);
                c.fill_polygon(&far, rgb(92, 116, 170));
                let near = ridge(r, 0.86, &[(0.06, 0.9, 0.8)]);
                c.fill_polygon(&near, rgb(206, 218, 240));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(w: u32, h: u32) -> Pixels {
        Pixels {
            width: w,
            height: h,
            data: (0..w * h).flat_map(|i| [i as u8; 4]).collect(),
        }
    }

    #[test]
    fn cuts_out_the_middle() {
        let p = cut(&pixels(6, 2), (1, 1));
        assert_eq!((p.width, p.height), (2, 2));
        assert_eq!(
            p.data.chunks(4).map(|c| c[0]).collect::<Vec<_>>(),
            [2, 3, 8, 9]
        );
        let p = cut(&pixels(2, 5), (2, 1));
        assert_eq!((p.width, p.height), (2, 1));
        assert_eq!(p.data[0], 4);
    }

    #[test]
    fn knows_pictures() {
        assert!(is_picture(Path::new("C:\\a\\b.JPG")));
        assert!(!is_picture(Path::new("C:\\a\\jpg")));
    }
}
