//! What a USB screen shows: the background, and the gadgets over it, each drawn by its own
//! code at the size it has there; and the test picture, which says which way up the screen
//! is.
//!
//! The picture that is sent is kept ([`Kept`]), already turned and darkened as the user
//! said: when a gadget changes, only its own box is drawn again (into a small picture of its
//! own, [`part`]) and put over the background there; when a film's picture comes, all of it is
//! put together again from what is kept, without drawing anything.

use crow_render::{Canvas, Color, Pixels, Rect};

use super::backdrop::Frame;
use crate::gadget::{Gadget, Kit, Look, Type};

/// A gadget as it is drawn on the screen: its pixels (premultiplied) and its top left corner.
#[derive(Clone, Default)]
pub struct Part {
    pub px: Pixels,
    pub at: (i32, i32),
}

impl Part {
    /// Its box: x, y, width, height.
    pub fn area(&self) -> (i32, i32, i32, i32) {
        (
            self.at.0,
            self.at.1,
            self.px.width as i32,
            self.px.height as i32,
        )
    }

    /// Whether it looks as another does, where the other does.
    #[cfg(test)]
    pub fn same(&self, o: &Part) -> bool {
        self.at == o.at
            && (self.px.width, self.px.height) == (o.px.width, o.px.height)
            && self.px.data == o.px.data
    }
}

/// Draws a gadget at `(x, y)`, `scale` times its size, into a picture of its own.
pub fn part(kit: &Kit, g: &dyn Gadget, at: (f32, f32, f32)) -> Part {
    let mut p = Part::default();
    redraw(kit, g, at, &mut p);
    p
}

/// Draws a gadget again as [`part`] does; when it looks other than `part`, that becomes it,
/// and where it was and is now is given back. Drawn on the thread's software Direct3D device (WARP), which gives its memory back
/// by itself between pictures: Direct2D's own software renderer draws a gadget in a sixth of
/// the time but keeps some 18 MB more for good (measured).
pub fn redraw(
    kit: &Kit,
    g: &dyn Gadget,
    (x, y, scale): (f32, f32, f32),
    part: &mut Part,
) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = g.size();
    // Some draw a little beyond their size (letters' tops, glows): room for that around it.
    let m = (w.max(h) * scale * 0.04).ceil().max(4.0);
    // Whole pixels: the corner where it begins, and room for what it covers beyond that.
    let (left, top) = ((x - m).floor(), (y - m).floor());
    let (dx, dy) = (x - left, y - top);
    let pw = ((w * scale + dx + m).ceil() as u32).clamp(1, 4096);
    let ph = ((h * scale + dy + m).ceil() as u32).clamp(1, 4096);
    let drawn = kit.r.pixels(pw, ph, 96, |c| {
        c.moved(dx, dy, |c| {
            c.scaled((0.0, 0.0), (scale, scale), |c| {
                g.draw(c, kit, Look::default())
            });
        });
    });
    let px = drawn
        .inspect_err(|e| eprintln!("USB screen gadget not drawn: {e}"))
        .ok()?;
    let at = (left as i32, top as i32);
    let size = (px.width, px.height);
    if part.at == at && (part.px.width, part.px.height) == size && part.px.data == px.data {
        return None;
    }
    let was = part.area();
    part.px = px;
    part.at = at;
    Some(union(was, part.area()))
}

/// The picture a screen is sent, kept as it was sent.
pub struct Kept {
    /// Upright, as the user sees it.
    pub size: (u32, u32),
    /// How far it is turned, clockwise: 0, 90, 180 or 270.
    pub degrees: u32,
    /// Opaque BGRA, turned: what is made a JPEG.
    pub out: Vec<u8>,
    color: [u8; 3],
    /// Brightness, of each value.
    bright: [u8; 256],
    /// A row as it is put together.
    row: Vec<u8>,
}

impl Kept {
    /// `color` is `0xRRGGBB`; `brightness` in percent.
    pub fn new(size: (u32, u32), degrees: u32, color: u32, brightness: u32) -> Self {
        let b = brightness.min(100);
        Self {
            size,
            degrees: degrees % 360,
            out: vec![0; size.0 as usize * size.1 as usize * 4],
            color: [color as u8, (color >> 8) as u8, (color >> 16) as u8],
            bright: std::array::from_fn(|v| (v as u32 * b / 100) as u8),
            row: Vec::new(),
        }
    }

    /// Its size as it is sent (turned).
    pub fn sent(&self) -> (u32, u32) {
        match self.degrees {
            90 | 270 => (self.size.1, self.size.0),
            _ => self.size,
        }
    }

    /// Puts `area` (x, y, width, height; upright) together again: the background, then the
    /// gadgets over it in their order.
    pub fn redo(&mut self, area: (i32, i32, i32, i32), back: Option<&Frame>, parts: &[Part]) {
        let (cw, ch) = (self.size.0 as i32, self.size.1 as i32);
        let x0 = area.0.clamp(0, cw);
        let x1 = (area.0 + area.2).clamp(0, cw);
        let y0 = area.1.clamp(0, ch);
        let y1 = (area.1 + area.3).clamp(0, ch);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let n = (x1 - x0) as usize;
        let mut row = std::mem::take(&mut self.row);
        row.resize(n * 4, 0);
        for y in y0..y1 {
            // The color, then the background's picture where it is.
            for p in row.as_chunks_mut::<4>().0 {
                *p = [self.color[0], self.color[1], self.color[2], 255];
            }
            if let Some(f) = back {
                let (fx, fy) = (f.at.0 as i32, f.at.1 as i32);
                let (fw, fh) = (f.size.0 as i32, f.size.1 as i32);
                if y >= fy && y < fy + fh {
                    let a = x0.max(fx);
                    let b = x1.min(fx + fw);
                    if a < b {
                        let s = (((y - fy) * fw + (a - fx)) * 4) as usize;
                        let d = ((a - x0) * 4) as usize;
                        let len = ((b - a) * 4) as usize;
                        if let Some(src) = f.data.get(s..s + len) {
                            row[d..d + len].copy_from_slice(src);
                        }
                    }
                }
            }
            for part in parts {
                let (px, py, pw, ph) = part.area();
                if y < py || y >= py + ph {
                    continue;
                }
                let a = x0.max(px);
                let b = x1.min(px + pw);
                if a >= b {
                    continue;
                }
                let s = (((y - py) * pw + (a - px)) * 4) as usize;
                let src = &part.px.data[s..s + ((b - a) * 4) as usize];
                let d = ((a - x0) * 4) as usize;
                let dst = &mut row[d..d + src.len()];
                for (o, i) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    let alpha = u32::from(i[3]);
                    if alpha == 0 {
                        continue;
                    }
                    if alpha == 255 {
                        o[..3].copy_from_slice(&i[..3]);
                        continue;
                    }
                    for k in 0..3 {
                        let under = u32::from(o[k]) * (255 - alpha);
                        o[k] = (u32::from(i[k]) + (under + 127) / 255).min(255) as u8;
                    }
                }
            }
            self.put_row(y as u32, x0 as u32, &row);
        }
        self.row = row;
    }

    /// A row of upright pixels from `(x, y)` to where it is sent, darkened as asked.
    fn put_row(&mut self, y: u32, x: u32, row: &[u8]) {
        let (cw, ch) = (self.size.0 as usize, self.size.1 as usize);
        let (x, y) = (x as usize, y as usize);
        let b = &self.bright;
        let px = row.as_chunks::<4>().0;
        let put = |out: &mut [u8], i: usize, p: &[u8; 4]| {
            out[i * 4..i * 4 + 4].copy_from_slice(&[
                b[p[0] as usize],
                b[p[1] as usize],
                b[p[2] as usize],
                255,
            ]);
        };
        match self.degrees {
            0 => {
                for (k, p) in px.iter().enumerate() {
                    put(&mut self.out, y * cw + x + k, p);
                }
            }
            180 => {
                for (k, p) in px.iter().enumerate() {
                    put(&mut self.out, (ch - 1 - y) * cw + (cw - 1 - x - k), p);
                }
            }
            // A row of the upright picture is a column of the one that is sent.
            90 => {
                for (k, p) in px.iter().enumerate() {
                    put(&mut self.out, (x + k) * ch + (ch - 1 - y), p);
                }
            }
            _ => {
                for (k, p) in px.iter().enumerate() {
                    put(&mut self.out, (cw - 1 - x - k) * ch + y, p);
                }
            }
        }
    }
}

/// Where two boxes together are.
pub fn union(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    if a.2 <= 0 || a.3 <= 0 {
        return b;
    }
    if b.2 <= 0 || b.3 <= 0 {
        return a;
    }
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    (
        x,
        y,
        (a.0 + a.2).max(b.0 + b.2) - x,
        (a.1 + a.3).max(b.1 + b.3) - y,
    )
}

pub fn black(w: u32, h: u32) -> Pixels {
    let mut data = vec![0u8; (w * h * 4) as usize];
    data.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|p| p[3] = 255);
    Pixels {
        width: w,
        height: h,
        data,
    }
}

/// A picture that can only be seen one way up: an arrow to the top left corner that says so,
/// the other corners named, and a line of color from red on the left to blue on the right.
pub fn test_picture(kit: &Kit, w: u32, h: u32) -> Pixels {
    let (fw, fh) = (w as f32, h as f32);
    let drawn = kit.r.pixels(w, h, 96, |c| {
        c.fill_rect(Rect::new(0.0, 0.0, fw, fh), Color::rgba(12, 14, 20, 1.0));
        let unit = fh.min(fw) / 10.0;
        // The colors, along the bottom.
        let band = Rect::new(0.0, fh - unit, fw, unit);
        let steps = 48;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let color = Color::rgba((255.0 * (1.0 - t)) as u8, 60, (255.0 * t) as u8, 1.0);
            let x = band.x + band.w * i as f32 / steps as f32;
            c.fill_rect(
                Rect::new(x, band.y, band.w / steps as f32 + 1.0, band.h),
                color,
            );
        }
        // The arrow, into the top left corner.
        let yellow = Color::rgba(255, 214, 10, 1.0);
        let tip = (unit * 0.4, unit * 0.4);
        c.fill_polygon(
            &[
                tip,
                (tip.0 + unit * 2.6, tip.1),
                (tip.0, tip.1 + unit * 2.6),
            ],
            yellow,
        );
        c.line(
            (tip.0 + unit, tip.1 + unit),
            (tip.0 + unit * 4.2, tip.1 + unit * 4.2),
            yellow,
            unit * 0.7,
        );
        corner(
            c,
            kit,
            "\u{2196} TOP LEFT",
            Rect::new(unit * 5.0, unit * 0.3, fw * 0.4, unit * 1.6),
            false,
            yellow,
        );
        corner(
            c,
            kit,
            "TOP RIGHT \u{2197}",
            Rect::new(fw * 0.55, unit * 0.3, fw * 0.45 - unit * 0.4, unit * 1.6),
            true,
            white(),
        );
        corner(
            c,
            kit,
            "BOTTOM RIGHT \u{2198}",
            Rect::new(
                fw * 0.55,
                fh - unit * 3.0,
                fw * 0.45 - unit * 0.4,
                unit * 1.6,
            ),
            true,
            white(),
        );
        let middle = Rect::new(unit * 5.0, fh * 0.3, fw - unit * 10.0, fh * 0.4);
        kit.text(
            c,
            "CrowShell \u{2014} this way up",
            Type::display((unit * 2.2).max(8.0)).semibold().center(),
            middle,
            white(),
        );
        // A frame on the very edge: rows that wrap or are cut show at once.
        c.stroke_round_rect(
            Rect::new(1.0, 1.0, fw - 2.0, fh - 2.0),
            0.0,
            Color::rgba(0, 200, 120, 1.0),
            2.0,
        );
    });
    drawn.unwrap_or_else(|_| black(w, h))
}

fn white() -> Color {
    Color::rgba(255, 255, 255, 1.0)
}

fn corner(c: &mut Canvas<'_>, kit: &Kit, text: &str, r: Rect, right: bool, color: Color) {
    let t = Type::display((r.h * 0.6).max(8.0)).bold();
    kit.text(c, text, if right { t.right() } else { t }, r, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crow_win32::usbscreen::{dim, turn};

    fn part_of(w: u32, h: u32, at: (i32, i32), c: [u8; 4]) -> Part {
        Part {
            px: Pixels {
                width: w,
                height: h,
                data: c.repeat((w * h) as usize),
            },
            at,
        }
    }

    /// The same picture made whole the slow way: as the screen showed it before.
    fn slow(size: (u32, u32), color: [u8; 3], back: Option<&Frame>, parts: &[Part]) -> Vec<u8> {
        let (w, h) = size;
        let mut v = Vec::new();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let mut p = [color[0], color[1], color[2], 255];
                if let Some(f) = back {
                    let (fx, fy) = (f.at.0 as i32, f.at.1 as i32);
                    if x >= fx && y >= fy && x < fx + f.size.0 as i32 && y < fy + f.size.1 as i32 {
                        let i = (((y - fy) * f.size.0 as i32 + x - fx) * 4) as usize;
                        p.copy_from_slice(&f.data[i..i + 4]);
                    }
                }
                for q in parts {
                    let (px, py, pw, ph) = q.area();
                    if x >= px && y >= py && x < px + pw && y < py + ph {
                        let i = (((y - py) * pw + x - px) * 4) as usize;
                        let s = &q.px.data[i..i + 4];
                        let a = u32::from(s[3]);
                        for k in 0..3 {
                            p[k] = (u32::from(s[k]) + (u32::from(p[k]) * (255 - a) + 127) / 255)
                                .min(255) as u8;
                        }
                    }
                }
                v.extend(p);
            }
        }
        v
    }

    #[test]
    fn put_together_turned_and_darkened() {
        let size = (24, 10);
        let back = Frame {
            data: (0..12 * 6).flat_map(|i| [i as u8, 50, 200, 255]).collect(),
            size: (12, 6),
            at: (6, 2),
        };
        let parts = [
            part_of(5, 5, (-2, -1), [0, 0, 120, 120]),
            part_of(8, 4, (14, 5), [200, 100, 0, 255]),
            part_of(3, 3, (9, 3), [0, 0, 0, 0]),
        ];
        let want = slow(size, [10, 20, 30], Some(&back), &parts);
        for degrees in [0, 90, 180, 270] {
            for bright in [100, 40] {
                let mut p = Kept::new(size, degrees, 0x1E140A, bright);
                p.redo((0, 0, 24, 10), Some(&back), &parts);
                let mut dimmed = want.clone();
                dim(&mut dimmed, bright);
                let (turned, w, h) = turn(&dimmed, 24, 10, degrees);
                assert_eq!(p.sent(), (w, h));
                assert!(p.out == turned, "{degrees} {bright}");
                // A part again gives the same.
                p.redo((5, 2, 7, 4), Some(&back), &parts);
                assert!(p.out == turned, "{degrees} {bright} part");
            }
        }
    }

    #[test]
    fn areas_out_of_the_picture_are_left_alone() {
        let mut p = Kept::new((4, 4), 0, 0xFFFFFF, 100);
        p.redo((-10, -10, 5, 5), None, &[]);
        p.redo((4, 0, 5, 5), None, &[]);
        p.redo((0, 0, 0, 0), None, &[]);
        assert!(p.out.iter().all(|v| *v == 0));
        p.redo((-1, -1, 2, 2), None, &[]);
        assert_eq!(p.out[..4], [255, 255, 255, 255]);
        assert_eq!(union((0, 0, 2, 2), (5, 5, 1, 1)), (0, 0, 6, 6));
        assert_eq!(union((0, 0, 0, 0), (5, 5, 1, 1)), (5, 5, 1, 1));
    }
}
