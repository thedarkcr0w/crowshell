//! Small pictures of devices for Settings > Lighting, their lights in the colors they show.

use std::f32::consts::{PI, TAU};

use crow_lighting::{Effect, Kind, Look};
use crow_render::{Canvas, Color, Rect, TextStyle};
use crow_theme::TEXT;

const BODY: Color = Color::rgba(255, 255, 255, 0.10);
const LINE: Color = Color::rgba(255, 255, 255, 0.28);

/// The color lights have at `pos` (0 to 1 across the device); no look: one to be seen by.
fn light(look: Option<Look>, pos: f32) -> Color {
    match look {
        Some(l) if l.effect == Effect::Dark => BODY,
        Some(l) => {
            // Never so dim that nothing is to be seen.
            let c = l.color_at(0.0, pos);
            let up = |c: u8| c.max(40);
            Color::rgba(up(c.0), up(c.1), up(c.2), 1.0)
        }
        None => Color::rgba(255, 255, 255, 0.30),
    }
}

/// A light bulb, for all devices and those of no particular sort.
pub fn bulb(c: &mut Canvas<'_>, glyph: &TextStyle, r: Rect, look: Option<Look>) {
    c.fill_round_rect(r, 10.0, Color::rgba(255, 255, 255, 0.07));
    let text: Vec<u16> = "\u{EA80}".encode_utf16().collect();
    c.text(&text, glyph, r, light(look, 0.0));
}

/// The device's picture, made for a rectangle of 56 by 40.
pub fn picture(c: &mut Canvas<'_>, glyph: &TextStyle, kind: Kind, r: Rect, look: Option<Look>) {
    let light = |pos: f32| light(look, pos);
    let (mx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let mid = |w: f32, h: f32| Rect::new(mx - w / 2.0, my - h / 2.0, w, h);
    let shell = |c: &mut Canvas<'_>, b: Rect, radius: f32| {
        c.fill_round_rect(b, radius, BODY);
        c.stroke_round_rect(b, radius, LINE, 1.0);
    };
    match kind {
        Kind::Keyboard => {
            let b = mid(56.0, 28.0);
            shell(c, b, 5.0);
            for row in 0..4 {
                for col in 0..10 {
                    let x = b.x + 4.5 + col as f32 * 4.8;
                    let y = b.y + 4.5 + row as f32 * 5.0;
                    let key = Rect::new(x, y, 3.6, 3.6);
                    c.fill_round_rect(key, 1.0, light(col as f32 / 10.0));
                }
            }
        }
        Kind::Mouse => {
            let b = mid(25.0, 40.0);
            shell(c, b, 12.0);
            c.line((mx, b.y), (mx, b.y + 7.0), LINE, 1.0);
            let wheel = Rect::new(mx - 2.0, b.y + 7.0, 4.0, 9.0);
            c.fill_round_rect(wheel, 2.0, light(0.0));
            let logo = Rect::new(mx - 5.0, b.bottom() - 11.0, 10.0, 4.0);
            c.fill_round_rect(logo, 2.0, light(0.0));
        }
        Kind::Mousepad => {
            let b = mid(54.0, 36.0);
            shell(c, b, 5.0);
            c.stroke_round_rect(b.inset(1.5, 1.5), 4.0, light(0.0), 2.0);
        }
        Kind::Headset => {
            let band: Vec<(f32, f32)> = (0..=24)
                .map(|i| {
                    let a = PI * i as f32 / 24.0;
                    (mx - 16.0 * a.cos(), my + 2.0 - 18.0 * a.sin())
                })
                .collect();
            c.polyline(&band, LINE, 3.0);
            for (dx, pos) in [(-16.0, 0.0), (16.0, 0.8)] {
                shell(c, Rect::new(mx + dx - 5.0, my, 10.0, 18.0), 5.0);
                c.fill_ellipse(mx + dx, my + 9.0, 3.0, 5.0, light(pos));
            }
        }
        Kind::Memory => {
            for dy in [-9.0, 9.0] {
                let b = Rect::new(mx - 28.0, my + dy - 8.0, 56.0, 15.0);
                shell(c, b, 2.0);
                for i in 0..5 {
                    let x = b.x + 5.0 + i as f32 * 10.0;
                    c.fill_round_rect(Rect::new(x, b.y + 6.0, 6.0, 6.0), 1.0, LINE);
                }
                for i in 0..8 {
                    let x = b.x + 2.0 + i as f32 * 6.5;
                    let l = Rect::new(x, b.y + 1.0, 6.5, 2.5);
                    c.fill_rect(l, light(i as f32 / 8.0));
                }
            }
        }
        Kind::Motherboard => {
            let b = mid(38.0, 40.0);
            shell(c, b, 4.0);
            let processor = Rect::new(b.x + 8.0, b.y + 7.0, 13.0, 13.0);
            c.stroke_round_rect(processor, 2.0, LINE, 1.5);
            for i in 0..2 {
                let x = b.right() - 11.0 + i as f32 * 4.0;
                c.line((x, b.y + 6.0), (x, b.y + 21.0), LINE, 1.5);
                let y = b.y + 27.0 + i as f32 * 6.0;
                c.line((b.x + 6.0, y), (b.right() - 8.0, y), LINE, 1.5);
            }
            let cover = Rect::new(b.x - 1.0, b.y + 5.0, 3.0, 16.0);
            c.fill_round_rect(cover, 1.5, light(0.0));
            for i in 0..5 {
                let h = b.h / 5.0;
                let l = Rect::new(b.right() - 2.5, b.y + i as f32 * h, 3.0, h);
                c.fill_rect(l, light(i as f32 / 5.0));
            }
        }
        Kind::Gpu => {
            let b = mid(56.0, 28.0);
            // The bracket it is screwed to the case with.
            let bracket = Rect::new(b.x - 1.0, b.y - 3.0, 2.0, b.h + 8.0);
            c.fill_rect(bracket, LINE);
            shell(c, b, 4.0);
            for (dx, r) in [(-17.0, 6.5), (0.0, 7.5), (17.0, 6.5)] {
                c.stroke_ellipse(mx + dx, my + 2.5, r, r, LINE, 1.5);
                c.fill_ellipse(mx + dx, my + 2.5, 2.0, 2.0, LINE);
            }
            for i in 0..7 {
                let x = b.x + 3.0 + i as f32 * 7.0;
                let bar = Rect::new(x, b.y + 1.0, 7.0, 2.5);
                c.fill_rect(bar, light(i as f32 / 7.0));
            }
            let end = Rect::new(b.right() - 3.0, b.y + 3.0, 2.5, b.h - 6.0);
            c.fill_round_rect(end, 1.2, light(0.95));
        }
        Kind::Cooler | Kind::Case => {
            let mut size = 18.0;
            if kind == Kind::Case {
                shell(c, mid(30.0, 40.0), 4.0);
                size = 11.0;
            }
            let at = |a: f32, size: f32| (mx + size * a.cos(), my + size * a.sin());
            for i in 0..24 {
                let a = TAU * i as f32 / 24.0;
                // A hair longer, so no gaps show.
                let (from, to) = (at(a, size), at(a + TAU * 1.1 / 24.0, size));
                c.line(from, to, light(i as f32 / 24.0), 2.5);
            }
            for i in 0..5 {
                let to = at(TAU * i as f32 / 5.0, size - 4.0);
                c.line((mx, my), to, LINE, 2.0);
            }
        }
        Kind::Strip => {
            let b = mid(56.0, 10.0);
            shell(c, b, 4.0);
            for i in 0..7 {
                let x = b.x + 6.0 + i as f32 * 7.3;
                c.fill_ellipse(x, my, 2.4, 2.4, light(i as f32 / 7.0));
            }
        }
        Kind::Mixer => {
            let b = mid(48.0, 38.0);
            shell(c, b, 4.0);
            for (i, up) in [8.0, 3.0, 12.0, 6.0].into_iter().enumerate() {
                let x = b.x + 9.0 + i as f32 * 10.0;
                c.line((x, b.y + 5.0), (x, b.bottom() - 11.0), LINE, 1.5);
                let fader = Rect::new(x - 3.0, b.y + 7.0 + up, 6.0, 3.5);
                c.fill_round_rect(fader, 1.5, TEXT);
                let key = Rect::new(x - 3.5, b.bottom() - 8.0, 7.0, 4.0);
                c.fill_round_rect(key, 1.5, light(i as f32 / 4.0));
            }
        }
        Kind::Controller | Kind::Other => bulb(c, glyph, r, look),
    }
}
