//! Pictures on sheets: one or several on each, as large as their place.

use std::path::PathBuf;

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_ui::print::{Area, Document, Look, Pages, Sort};

pub struct Pictures {
    files: Vec<PathBuf>,
    name: String,
    lies: bool,
}

impl Pictures {
    pub fn new(r: &Renderer, files: Vec<PathBuf>, name: Option<String>) -> Self {
        let first = files.first().map(|f| f.to_string_lossy().into_owned());
        // As it is shown: a photo may be stored lying.
        let lies = first
            .and_then(|f| r.decode_photo(&f, (64, 64), 0).ok())
            .is_some_and(|p| p.full.0 > p.full.1);
        let name = name.unwrap_or_else(|| match &files[..] {
            [one] => crate::name_of(one),
            all => format!("{} pictures", all.len()),
        });
        Self { files, name, lies }
    }
}

/// Columns and rows for so many on a page.
fn grid(n: usize, lies: bool) -> (usize, usize) {
    match n {
        2 if lies => (2, 1),
        2 => (1, 2),
        4 => (2, 2),
        9 => (3, 3),
        _ => (1, 1),
    }
}

/// Where the `i`th of them is.
fn place(inner: Rect, (cols, rows): (usize, usize), i: usize) -> Rect {
    const GAP: f32 = 16.0;
    let w = (inner.w - GAP * (cols - 1) as f32) / cols as f32;
    let h = (inner.h - GAP * (rows - 1) as f32) / rows as f32;
    let (x, y) = ((i % cols) as f32, (i / cols) as f32);
    Rect::new(inner.x + x * (w + GAP), inner.y + y * (h + GAP), w, h)
}

/// All of a picture in a place; `fill`: all of the place.
fn fitted((w, h): (f32, f32), at: Rect, fill: bool) -> Rect {
    let (kx, ky) = (at.w / w, at.h / h);
    let k = if fill { kx.max(ky) } else { kx.min(ky) };
    let (w, h) = (w * k, h * k);
    Rect::new(at.x + (at.w - w) / 2.0, at.y + (at.h - h) / 2.0, w, h)
}

impl Document for Pictures {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn sort(&self) -> Sort {
        Sort::Pictures
    }

    fn lies(&self) -> bool {
        self.lies
    }

    fn lay_out(&self, r: &Renderer, area: Area, look: Look) -> crow_render::Result<Box<dyn Pages>> {
        Ok(Box::new(Laid {
            files: self.files.clone(),
            area,
            look,
            seen: None,
            label: r.text_style("Segoe UI", 11.0, WEIGHT_NORMAL, Align::Center)?,
        }))
    }
}

struct Laid {
    files: Vec<PathBuf>,
    area: Area,
    look: Look,
    /// The pictures of the page drawn last.
    seen: Option<(usize, Vec<Option<Image>>)>,
    label: TextStyle,
}

impl Pages for Laid {
    fn count(&self) -> usize {
        self.files.len().div_ceil(self.look.per_page.max(1))
    }

    fn draw(&mut self, page: usize, c: &mut Canvas<'_>, r: &Renderer) {
        let n = self.look.per_page.max(1);
        let cells = grid(n, self.area.w > self.area.h);
        let from = (page * n).min(self.files.len());
        let files = &self.files[from..(from + n).min(self.files.len())];
        let one = place(self.area.inner, cells, 0);
        if self.seen.as_ref().is_none_or(|s| s.0 != page) {
            // Three hundred dots to an inch are as many as one sees.
            let k = if self.look.fine { 300.0 / 96.0 } else { 1.0 };
            let side = (one.w.max(one.h) * k) as u32;
            let images = files.iter().map(|f| {
                let p = r.decode_photo(&f.to_string_lossy(), (side, side), 0).ok()?;
                r.image_from_pixels(&p.pixels, 96.0).ok()
            });
            self.seen = Some((page, images.collect()));
        }
        let Some((_, images)) = &self.seen else {
            return;
        };
        for (i, (img, file)) in images.iter().zip(files).enumerate() {
            let mut at = place(self.area.inner, cells, i);
            let label: Vec<u16> = crate::name_of(file).encode_utf16().collect();
            let gray = Color::rgba(110, 110, 110, 1.0);
            if n > 1 {
                at.h -= 20.0;
                let below = Rect::new(at.x, at.bottom() + 2.0, at.w, 18.0);
                c.text(&label, &self.label, below, gray);
            }
            let Some(img) = img else {
                c.stroke_round_rect(at, 4.0, gray, 1.0);
                let text: Vec<u16> = "Can't be read".encode_utf16().collect();
                c.text(&text, &self.label, at, gray);
                continue;
            };
            let (w, h) = img.size();
            let to = fitted((w as f32, h as f32), at, self.look.fill);
            c.clip(at, |c| c.photo(img, to, 1.0, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arranges() {
        let inner = Rect::new(10.0, 10.0, 216.0, 316.0);
        assert_eq!(place(inner, grid(1, false), 0), inner);
        let last = place(inner, grid(4, false), 3);
        assert_eq!(last, Rect::new(126.0, 176.0, 100.0, 150.0));
        let at = Rect::new(0.0, 0.0, 100.0, 50.0);
        let all = fitted((10.0, 10.0), at, false);
        assert_eq!(all, Rect::new(25.0, 0.0, 50.0, 50.0));
        let full = fitted((10.0, 10.0), at, true);
        assert_eq!(full, Rect::new(0.0, -25.0, 100.0, 100.0));
    }
}
