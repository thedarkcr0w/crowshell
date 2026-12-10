//! What the meters are drawn with: colors, and rings, dials, bars and graphs.

use core::f32::consts::TAU;

use crow_render::{Arc, Canvas, Color, Rect};

use crate::gadget::{Kit, Type, black, white};

/// The dial's range: three quarters of a turn, open at the bottom.
const DIAL_FROM: f32 = -0.375 * TAU;
const DIAL_SWEEP: f32 = 0.75 * TAU;

/// What something is colored with: from a light color to a deep one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hue {
    #[default]
    Blue,
    Cyan,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
    White,
    /// The user's accent color.
    Accent,
}

impl Hue {
    pub const ALL: [(Hue, &'static str, &'static str); 10] = [
        (Hue::Accent, "accent", "Accent color"),
        (Hue::Blue, "blue", "Blue"),
        (Hue::Cyan, "cyan", "Cyan"),
        (Hue::Green, "green", "Green"),
        (Hue::Yellow, "yellow", "Yellow"),
        (Hue::Orange, "orange", "Orange"),
        (Hue::Red, "red", "Red"),
        (Hue::Pink, "pink", "Pink"),
        (Hue::Purple, "purple", "Purple"),
        (Hue::White, "white", "White"),
    ];

    /// Its light and its deep color.
    pub fn colors(self) -> (Color, Color) {
        let rgb = |v: u32| Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0);
        let (light, deep) = match self {
            Hue::Blue => (0x7CD0FF, 0x1E8CFF),
            Hue::Cyan => (0x8CF5E4, 0x14B8C8),
            Hue::Green => (0xB4F58A, 0x2CC46A),
            Hue::Yellow => (0xFFE89A, 0xF5B81E),
            Hue::Orange => (0xFFCB78, 0xFF7A2F),
            Hue::Red => (0xFF9C8F, 0xF23B4C),
            Hue::Pink => (0xFFB0D8, 0xF0449A),
            Hue::Purple => (0xDDB4FF, 0x8F5BFF),
            Hue::White => (0xFFFFFF, 0xC2CAD6),
            Hue::Accent => {
                let deep = Color::accent(1.0).resolved();
                let part = |v: f32| v + (1.0 - v) * 0.45;
                let light = Color {
                    r: part(deep.r),
                    g: part(deep.g),
                    b: part(deep.b),
                    a: 1.0,
                };
                return (light, deep);
            }
        };
        (rgb(light), rgb(deep))
    }

    pub fn light(self) -> Color {
        self.colors().0
    }

    /// By how much of something there is.
    pub fn by_load(part: f32) -> Self {
        match part {
            p if p >= 0.88 => Hue::Red,
            p if p >= 0.65 => Hue::Orange,
            _ => Hue::Green,
        }
    }

    /// By how warm it is.
    pub fn by_heat(celsius: f32) -> Self {
        match celsius {
            c if c >= 85.0 => Hue::Red,
            c if c >= 72.0 => Hue::Orange,
            c if c >= 50.0 => Hue::Yellow,
            _ => Hue::Cyan,
        }
    }
}

/// A frame being drawn. Without a pane behind it (`bare`), what is drawn has a shadow, so that
/// it can be read on any wallpaper.
pub struct Ink<'a, 'c> {
    pub c: &'a mut Canvas<'c>,
    pub kit: &'a Kit,
    pub bare: bool,
}

pub fn strong() -> Color {
    white(0.96)
}

pub fn soft() -> Color {
    white(0.64)
}

impl Ink<'_, '_> {
    /// Nothing yet, on a bar or ring.
    fn track(&self) -> Color {
        if self.bare { black(0.38) } else { white(0.10) }
    }

    pub fn text(&mut self, s: &str, t: Type, r: Rect, color: Color) {
        if s.is_empty() {
            return;
        }
        let mut color = color;
        if self.bare {
            color = color.with_alpha((color.a * 1.5).min(1.0));
            for (dx, dy, a) in [(0.0, 1.0, 0.55), (0.0, 0.0, 0.30), (0.6, 1.4, 0.25)] {
                self.kit.text(self.c, s, t, r.offset(dx, dy), black(a));
            }
        }
        self.kit.text(self.c, s, t, r, color);
    }

    /// A figure with its unit small behind it, so that it ends (or is centered) at `x`.
    pub fn figure(&mut self, text: (&str, &str), size: f32, x: f32, y: f32, centered: bool) {
        let (digits, unit) = text;
        let big = Type::display(size).semibold();
        let small = Type::text((size * 0.52).max(8.5)).semibold();
        let dw = self.kit.measure(digits, big);
        let gap = if unit.is_empty() { 0.0 } else { size * 0.08 };
        let uw = match unit {
            "" => 0.0,
            u => self.kit.measure(u, small) + gap,
        };
        let x = match centered {
            true => x - (dw + uw) / 2.0,
            false => x - dw - uw,
        };
        let h = size * 1.4;
        self.text(digits, big, Rect::new(x, y, dw + 4.0, h), strong());
        // On the same line: lower by what is above its letters.
        let drop = size * 0.145;
        let at = Rect::new(x + dw + gap, y + drop, uw + 6.0, h);
        self.text(unit, small, at, soft());
    }

    pub fn bar(&mut self, r: Rect, part: f32, hue: Hue) {
        let radius = r.h / 2.0;
        self.c.fill_round_rect(r, radius, self.track());
        let part = part.clamp(0.0, 1.0);
        if part <= 0.0 {
            return;
        }
        let (light, deep) = hue.colors();
        let full = Rect::new(r.x, r.y, (r.w * part).max(r.h), r.h);
        self.c.fill_round_rects_linear(
            &[full],
            radius,
            (r.x, r.y),
            (full.right(), r.y),
            deep,
            light,
        );
    }

    pub fn ring(&mut self, center: (f32, f32), radius: f32, width: f32, part: f32, hue: Hue) {
        let (x, y) = center;
        let track = self.track();
        self.c.stroke_ellipse(x, y, radius, radius, track, width);
        let arc = Arc {
            center,
            radius,
            from: 0.0,
            sweep: part.clamp(0.0, 1.0) * TAU,
            width,
            round: true,
        };
        let (light, deep) = hue.colors();
        self.c.arc(&arc, light, deep);
    }

    /// A dial with a needle, as Windows 7's CPU meter had.
    pub fn dial(&mut self, center: (f32, f32), r: f32, part: f32, hue: Hue) {
        let (x, y) = center;
        let part = part.clamp(0.0, 1.0);
        let whole = Rect::new(x - r, y - r, 2.0 * r, 2.0 * r);
        if self.bare {
            self.c.shadow(whole, r, 2.0, 8.0, black(0.4));
        }
        let grey = |v: u8, a| Color::rgba(v, v + 3, v + 10, a);
        self.c
            .fill_round_rect_vgradient(whole, r, grey(96, 1.0), grey(30, 1.0));
        let rim = r * 0.035 + 0.7;
        let face = whole.inset(rim, rim);
        self.c
            .fill_round_rect_vgradient(face, r - rim, grey(34, 1.0), grey(12, 1.0));
        let at = |part: f32, r: f32| {
            let (s, k) = (DIAL_FROM + DIAL_SWEEP * part).sin_cos();
            (x + s * r, y - k * r)
        };
        let arc = |sweep: f32| Arc {
            center,
            radius: r * 0.80,
            from: DIAL_FROM,
            sweep: DIAL_SWEEP * sweep,
            width: r * 0.10,
            round: true,
        };
        self.c.arc(&arc(1.0), white(0.10), white(0.10));
        let (light, deep) = hue.colors();
        if part > 0.0 {
            self.c.arc(&arc(part), light, deep);
        }
        for i in 0..=8 {
            let long = if i % 4 == 0 { 0.56 } else { 0.60 };
            let t = i as f32 / 8.0;
            let lit = t <= part + 0.001;
            let color = if lit { light } else { white(0.35) };
            self.c.line(at(t, r * 0.665), at(t, r * long), color, 1.2);
        }
        // The needle, its shadow first.
        let (s, k) = (DIAL_FROM + DIAL_SWEEP * part).sin_cos();
        let tip = |along: f32, side: f32, dy: f32| {
            (x + s * along + k * side, y - k * along + s * side + dy)
        };
        let half = r * 0.04;
        for (dy, color) in [(1.5, black(0.45)), (0.0, white(0.96))] {
            let needle = [
                tip(-r * 0.14, -half, dy),
                tip(r * 0.64, -half * 0.3, dy),
                tip(r * 0.64, half * 0.3, dy),
                tip(-r * 0.14, half, dy),
            ];
            self.c.fill_polygon(&needle, color);
        }
        self.c.fill_ellipse(x, y, r * 0.10, r * 0.10, deep);
        self.c
            .fill_ellipse(x, y, r * 0.045, r * 0.045, grey(20, 1.0));
    }

    /// A graph: `points` are parts of its height, the newest one at the right edge; `room` is
    /// how many fit. Upside down for what hangs from the top.
    pub fn graph(&mut self, r: Rect, points: &[f32], room: usize, hue: Hue, down: bool) {
        let step = r.w / (room.max(2) - 1) as f32;
        let n = points.len().min(room);
        let first = r.right() - step * n.saturating_sub(1) as f32;
        let y = |v: f32| {
            let v = v.clamp(0.0, 1.0) * (r.h - 2.0);
            if down { r.y + v } else { r.bottom() - v }
        };
        let line: Vec<(f32, f32)> = points[points.len() - n..]
            .iter()
            .enumerate()
            .map(|(i, v)| (first + step * i as f32, y(*v)))
            .collect();
        let Some(last) = line.last().copied() else {
            return;
        };
        let (light, deep) = hue.colors();
        let (base, peak) = match down {
            true => (r.y, r.bottom()),
            false => (r.bottom(), r.y),
        };
        if n >= 2 {
            let mut area = line.clone();
            area.push((last.0, base));
            area.push((line[0].0, base));
            self.c.fill_polygon_linear(
                &area,
                ((r.x, peak), deep.with_alpha(0.60)),
                ((r.x, base), deep.with_alpha(0.06)),
            );
            self.c.polyline(&line, light, 1.5);
        }
        self.c
            .fill_ellipse(last.0 - 1.5, last.1, 4.5, 4.5, light.with_alpha(0.25));
        self.c
            .fill_ellipse(last.0 - 1.5, last.1, 2.0, 2.0, white(1.0));
    }

    /// What a graph is drawn on.
    pub fn plot(&mut self, r: Rect, lines: u32) {
        let back = if self.bare { black(0.28) } else { white(0.045) };
        self.c.fill_round_rect(r, 7.0, back);
        for i in 1..=lines {
            let y = (r.y + r.h * i as f32 / (lines + 1) as f32).round();
            let line = Rect::new(r.x, y, r.w, 1.0);
            self.c.fill_rect(line, white(0.06));
        }
    }

    /// A row of columns, one for each processor.
    pub fn columns(&mut self, r: Rect, parts: &[f32], hue: Hue) {
        let n = parts.len().max(1) as f32;
        let gap = if n > 24.0 { 1.0 } else { 3.0 };
        let w = ((r.w - gap * (n - 1.0)) / n).max(1.0);
        let (light, deep) = hue.colors();
        let track = self.track();
        let column = |i: usize, part: f32| {
            let h = (r.h * part.clamp(0.0, 1.0)).max(2.0);
            Rect::new(r.x + i as f32 * (w + gap), r.bottom() - h, w, h)
        };
        let radius = (w / 2.0).min(2.0);
        for i in 0..parts.len() {
            self.c.fill_round_rect(column(i, 1.0), radius, track);
        }
        let full: Vec<Rect> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| column(i, *p))
            .collect();
        let (top, bottom) = ((r.x, r.y), (r.x, r.bottom()));
        self.c
            .fill_round_rects_linear(&full, radius, top, bottom, light, deep);
    }

    /// The symbol in front of a title.
    pub fn badge(&mut self, r: Rect, glyph: char, hue: Hue) {
        let (light, deep) = hue.colors();
        let back = deep.with_alpha(if self.bare { 0.55 } else { 0.28 });
        self.c.fill_round_rect(r, r.w * 0.3, back);
        let t = Type::glyph((r.w * 0.58).round());
        let s = glyph.encode_utf8(&mut [0; 4]).to_string();
        self.kit.text(self.c, &s, t, r, light);
    }
}
