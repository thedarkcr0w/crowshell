//! The papers of the notes, as Windows 7's, and how a sheet of one is drawn.

use crow_render::{Canvas, Color, Rect};

pub struct Paper {
    pub key: &'static str,
    pub name: &'static str,
    top: Color,
    bottom: Color,
    /// The strip on top.
    strip: Color,
    pub dark: bool,
}

const fn paper(
    key: &'static str,
    name: &'static str,
    colors: [(u8, u8, u8); 3],
    dark: bool,
) -> Paper {
    const fn c((r, g, b): (u8, u8, u8)) -> Color {
        Color::rgba(r, g, b, 1.0)
    }
    Paper {
        key,
        name,
        top: c(colors[0]),
        bottom: c(colors[1]),
        strip: c(colors[2]),
        dark,
    }
}

/// The first is what a new note is. The keys are those of the gadgets' notes.
pub const PAPERS: [Paper; 7] = [
    paper(
        "yellow",
        "Yellow",
        [(254, 254, 206), (252, 247, 154), (247, 243, 156)],
        false,
    ),
    paper(
        "blue",
        "Blue",
        [(220, 244, 252), (180, 217, 244), (194, 229, 246)],
        false,
    ),
    paper(
        "green",
        "Green",
        [(216, 254, 209), (174, 230, 170), (190, 242, 184)],
        false,
    ),
    paper(
        "pink",
        "Pink",
        [(249, 218, 249), (236, 176, 236), (240, 194, 240)],
        false,
    ),
    paper(
        "purple",
        "Purple",
        [(225, 220, 254), (198, 184, 254), (208, 198, 250)],
        false,
    ),
    paper(
        "white",
        "White",
        [(255, 255, 255), (235, 235, 235), (236, 236, 236)],
        false,
    ),
    paper(
        "charcoal",
        "Charcoal",
        [(70, 72, 78), (48, 50, 55), (44, 45, 50)],
        true,
    ),
];

pub fn find(key: &str) -> Option<usize> {
    PAPERS.iter().position(|p| p.key == key)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 1.0,
    }
}

pub fn black(a: f32) -> Color {
    Color::rgba(0, 0, 0, a)
}

/// Draws on whole pixels: lengths are DIPs, `scale` pixels each.
#[derive(Clone, Copy)]
pub struct Pixels(pub f32);

impl Pixels {
    /// To the nearest edge of a pixel.
    pub fn at(self, v: f32) -> f32 {
        (v * self.0).round() / self.0
    }

    /// A length of whole pixels, one at least.
    pub fn len(self, v: f32) -> f32 {
        (v * self.0).round().max(1.0) / self.0
    }

    /// A bar or a square about a point: `w` and `h` long.
    fn about(self, (x, y): (f32, f32), w: f32, h: f32) -> Rect {
        let (w, h) = (self.len(w), self.len(h));
        Rect::new(self.at(x - w / 2.0), self.at(y - h / 2.0), w, h)
    }
}

impl Paper {
    /// What is written with.
    pub fn ink(&self) -> Color {
        if self.dark {
            Color::rgba(240, 241, 244, 1.0)
        } else {
            Color::rgba(0, 0, 0, 1.0)
        }
    }

    pub fn link(&self) -> Color {
        if self.dark {
            Color::rgba(132, 190, 255, 1.0)
        } else {
            Color::rgba(0, 76, 186, 1.0)
        }
    }

    /// What is selected.
    pub fn marked(&self) -> Color {
        Color::rgba(40, 120, 220, if self.dark { 0.55 } else { 0.30 })
    }

    /// A little darker (or lighter, if it is dark).
    pub fn band(&self) -> Color {
        if self.dark {
            mix(self.strip, Color::rgba(255, 255, 255, 1.0), 0.05)
        } else {
            mix(self.strip, black(1.0), 0.05)
        }
    }

    /// A sheet with its shadow. `strip` is the height of the strip on top.
    pub fn sheet(&self, c: &mut Canvas<'_>, r: Rect, strip: f32, active: bool, px: Pixels) {
        let (near, far) = if active { (0.30, 0.34) } else { (0.22, 0.24) };
        c.shadow(r, 1.0, 1.0, 4.0, black(near));
        c.shadow(r, 2.0, 4.0, 18.0, black(far));
        c.fill_round_rect_vgradient(r, 0.0, self.top, self.bottom);
        let h = px.at(strip);
        c.fill_round_rect_vgradient(
            Rect::new(r.x, r.y, r.w, h),
            0.0,
            mix(self.strip, self.top, 0.35),
            self.strip,
        );
        let hair = px.len(0.6);
        if self.dark {
            let edge = Color::rgba(255, 255, 255, 0.09);
            c.stroke_round_rect(r.inset(hair / 2.0, hair / 2.0), 0.0, edge, hair);
            return;
        }
        // The light on the upper edge, and where the sheet ends below.
        c.fill_rect(
            Rect::new(r.x, r.y, r.w, hair),
            Color::rgba(255, 255, 255, 0.5),
        );
        c.fill_rect(
            Rect::new(r.x, r.bottom() - hair, r.w, hair),
            mix(self.bottom, black(1.0), 0.10),
        );
    }

    /// A little sheet that stands for a note, in a list.
    pub fn chip(&self, c: &mut Canvas<'_>, r: Rect, a: f32) {
        let soft = |c: Color| c.with_alpha(a);
        c.shadow(r, 2.0, 1.0, 5.0, black(0.35 * a));
        c.fill_round_rect_vgradient(r, 2.0, soft(self.top), soft(self.bottom));
        let strip = Rect::new(r.x, r.y, r.w, r.h * 0.26);
        c.clip(strip, |c| c.fill_round_rect(r, 2.0, soft(self.band())));
        if self.dark {
            let edge = Color::rgba(255, 255, 255, 0.16 * a);
            c.stroke_round_rect(r.inset(0.5, 0.5), 1.5, edge, 1.0);
        }
    }

    /// The plus of a new note.
    pub fn plus(&self, c: &mut Canvas<'_>, r: Rect, hot: bool, px: Pixels) {
        let ink = self.sign(hot);
        // As long as an odd or even number of pixels as it is wide, so that the middle is.
        let wide = (1.6 * px.0).round().max(1.0);
        let mut long = (11.0 * px.0).round();
        if (long - wide) as i32 % 2 != 0 {
            long += 1.0;
        }
        let (wide, long) = (wide / px.0, long / px.0);
        let at = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let across = px.about(at, long, wide);
        let x = across.x + (long - wide) / 2.0;
        let y = across.y - (long - wide) / 2.0;
        c.fill_rect(across, ink);
        c.fill_rect(Rect::new(x, y, wide, (long - wide) / 2.0), ink);
        let below = across.bottom();
        c.fill_rect(Rect::new(x, below, wide, (long - wide) / 2.0), ink);
    }

    /// The cross that throws a note away.
    pub fn cross(&self, c: &mut Canvas<'_>, r: Rect, hot: bool, px: Pixels) {
        let ink = self.sign(hot);
        let (x, y) = (px.at(r.x + r.w / 2.0), px.at(r.y + r.h / 2.0));
        let d = px.at(4.5);
        let wide = (1.6 * px.0).round().max(1.0) / px.0 * 1.05;
        c.line((x - d, y - d), (x + d, y + d), ink, wide);
        c.line((x - d, y + d), (x + d, y - d), ink, wide);
    }

    // Not see-through: where its lines cross it would be darker.
    fn sign(&self, hot: bool) -> Color {
        mix(self.strip, self.ink(), if hot { 0.92 } else { 0.52 })
    }

    /// Writing that is done with.
    pub fn faded(&self) -> Color {
        mix(mix(self.top, self.bottom, 0.5), self.ink(), 0.45)
    }

    /// The grip at the bottom right.
    pub fn grip(&self, c: &mut Canvas<'_>, r: Rect, px: Pixels) {
        let (dot, step) = (px.len(1.6), px.len(3.6));
        let ink = self.ink().with_alpha(0.34);
        for row in 0..3 {
            for col in 0..=row {
                let x = r.right() - px.len(4.0) - dot - col as f32 * step;
                let y = r.bottom() - px.len(4.0) - dot - (2 - row) as f32 * step;
                c.fill_rect(Rect::new(x, y, dot, dot), ink);
            }
        }
    }

    /// The box of a line to tick.
    pub fn tick_box(&self, c: &mut Canvas<'_>, r: Rect, on: bool, hot: bool, px: Pixels) {
        let side = px.len(r.w);
        let r = Rect::new(px.at(r.x), px.at(r.y), side, side);
        let ink = self.ink();
        let wide = px.len(1.2);
        let radius = side * 0.18;
        if on {
            c.fill_round_rect(r, radius, ink.with_alpha(if hot { 0.62 } else { 0.48 }));
            let at = |x: f32, y: f32| (r.x + x * side, r.y + y * side);
            c.polyline(
                &[at(0.22, 0.52), at(0.43, 0.72), at(0.80, 0.28)],
                mix(self.top, self.bottom, 0.4),
                side * 0.13,
            );
        } else {
            if hot {
                c.fill_round_rect(r, radius, ink.with_alpha(0.10));
            }
            c.stroke_round_rect(
                r.inset(wide / 2.0, wide / 2.0),
                (radius - wide / 2.0).max(0.0),
                ink.with_alpha(if hot { 0.8 } else { 0.55 }),
                wide,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn papers_have_one_name_each() {
        for (i, p) in PAPERS.iter().enumerate() {
            assert_eq!(find(p.key), Some(i));
        }
        assert_eq!(find("plaid"), None);
    }

    #[test]
    fn lengths_are_whole_pixels() {
        for dpi in [96.0f32, 120.0, 144.0, 168.0, 192.0] {
            let px = Pixels(dpi / 96.0);
            for v in [0.3, 1.0, 1.6, 7.77] {
                let n = px.len(v) * px.0;
                assert!((n - n.round()).abs() < 1e-3 && n >= 1.0);
            }
        }
    }
}
