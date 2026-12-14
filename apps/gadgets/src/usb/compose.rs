//! What a USB screen shows: gadgets side by side on black, drawn by their own code at the
//! size the strip lets them be ([`places`]), and the test picture, which says which way up
//! the screen is.

use crow_config::usbscreen::Layout;
use crow_render::{Canvas, Color, Pixels, Rect};

use crate::gadget::{Gadget, Kit, Look, Type};

/// The edge left around the gadgets, of the strip's short side.
const EDGE: f32 = 0.05;
/// Gadgets are never drawn more than so many times their size.
const MOST_SCALE: f32 = 4.0;

/// Where each gadget of these sizes goes on a strip of `size` (pure): its top left corner
/// and how many times its size it is drawn. A strip taller than wide (a screen turned by a
/// quarter) has them one under the other.
pub fn places(sizes: &[(f32, f32)], layout: Layout, size: (f32, f32)) -> Vec<(f32, f32, f32)> {
    let n = sizes.len();
    if n == 0 || size.0 <= 0.0 || size.1 <= 0.0 {
        return Vec::new();
    }
    // Along: the long side; across: the short one.
    let upright = size.1 > size.0;
    let (long, short) = if upright { (size.1, size.0) } else { size };
    let along = |s: (f32, f32)| if upright { s.1 } else { s.0 };
    let across = |s: (f32, f32)| if upright { s.0 } else { s.1 };
    let edge = short * EDGE;
    let room = short - 2.0 * edge;
    let scales: Vec<f32> = match layout {
        Layout::Equal => {
            let part = long / n as f32 - 2.0 * edge;
            sizes
                .iter()
                .map(|s| (part / along(*s).max(1.0)).min(room / across(*s).max(1.0)))
                .collect()
        }
        Layout::Same => {
            let s = sizes
                .iter()
                .map(|s| room / across(*s).max(1.0))
                .fold(f32::MAX, f32::min);
            let wide: f32 = sizes.iter().map(|z| along(*z)).sum();
            let fits = (long - (n as f32 + 1.0) * edge) / wide.max(1.0);
            vec![s.min(fits); n]
        }
    };
    let scales: Vec<f32> = scales.iter().map(|s| s.clamp(0.05, MOST_SCALE)).collect();
    let mut out = Vec::with_capacity(n);
    match layout {
        Layout::Equal => {
            let part = long / n as f32;
            for (i, (s, k)) in sizes.iter().zip(&scales).enumerate() {
                let (a, c) = (along(*s) * k, across(*s) * k);
                let at = part * i as f32 + (part - a) / 2.0;
                let cross = (short - c) / 2.0;
                out.push((at, cross, *k));
            }
        }
        Layout::Same => {
            let used: f32 = sizes.iter().zip(&scales).map(|(s, k)| along(*s) * k).sum();
            let gap = (long - used) / (n as f32 + 1.0);
            let mut at = gap;
            for (s, k) in sizes.iter().zip(&scales) {
                let cross = (short - across(*s) * k) / 2.0;
                out.push((at, cross, *k));
                at += along(*s) * k + gap;
            }
        }
    }
    if upright {
        out.iter_mut().for_each(|p| (p.0, p.1) = (p.1, p.0));
    }
    out
}

/// Draws the gadgets on a strip of `w` x `h` pixels.
pub fn strip(kit: &Kit, gadgets: &[&dyn Gadget], layout: Layout, w: u32, h: u32) -> Pixels {
    let sizes: Vec<(f32, f32)> = gadgets.iter().map(|g| g.size()).collect();
    let at = places(&sizes, layout, (w as f32, h as f32));
    let drawn = kit.r.pixels(w, h, 96, |c| {
        c.fill_rect(
            Rect::new(0.0, 0.0, w as f32, h as f32),
            Color::rgba(0, 0, 0, 1.0),
        );
        for (g, (x, y, s)) in gadgets.iter().zip(at) {
            c.moved(x, y, |c| {
                c.scaled((0.0, 0.0), (s, s), |c| g.draw(c, kit, Look::default()));
            });
        }
    });
    drawn.unwrap_or_else(|e| {
        eprintln!("USB screen not drawn: {e}");
        black(w, h)
    })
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

    #[test]
    fn equal_widths_share_the_strip() {
        let sizes = [(200.0, 100.0), (100.0, 200.0), (300.0, 300.0)];
        let p = places(&sizes, Layout::Equal, (1920.0, 462.0));
        assert_eq!(p.len(), 3);
        for (i, ((x, y, s), (w, h))) in p.iter().zip(sizes).enumerate() {
            let part = 640.0 * i as f32;
            assert!(*x >= part && x + w * s <= part + 640.0 + 0.01, "{i}");
            assert!(*y >= 0.0 && y + h * s <= 462.0 + 0.01, "{i}");
            // As large as the part lets it be (within the edge).
            assert!(
                w * s > 600.0 - 2.0 * 23.1 - 1.0 || h * s > 462.0 - 2.0 * 23.1 - 1.0,
                "{i}"
            );
        }
    }

    #[test]
    fn same_size_side_by_side() {
        let sizes = [(200.0, 100.0), (100.0, 200.0)];
        let p = places(&sizes, Layout::Same, (1920.0, 462.0));
        assert_eq!(p[0].2, p[1].2);
        // The taller one fills the height, and they don't overlap.
        assert!((200.0 * p[1].2 - 462.0 * 0.9).abs() < 0.5);
        assert!(p[0].0 + 200.0 * p[0].2 < p[1].0);
        // Too many to fit at that height: smaller, still inside.
        let many = [(300.0, 100.0); 8];
        let p = places(&many, Layout::Same, (1920.0, 462.0));
        let end = p.last().map(|q| q.0 + 300.0 * q.2).unwrap();
        assert!(end <= 1920.0 && p[0].0 >= 0.0);
    }

    #[test]
    fn upright_strips_go_down() {
        let p = places(&[(100.0, 100.0); 2], Layout::Equal, (462.0, 1920.0));
        assert!(p[1].1 > p[0].1 && (p[0].0 - p[1].0).abs() < 0.01);
    }

    #[test]
    fn nothing_and_odd_sizes() {
        assert!(places(&[], Layout::Equal, (1920.0, 462.0)).is_empty());
        assert!(places(&[(1.0, 1.0)], Layout::Same, (0.0, 462.0)).is_empty());
        let p = places(&[(0.0, 0.0)], Layout::Equal, (1920.0, 462.0));
        assert!(p[0].2 <= MOST_SCALE && p[0].2.is_finite());
    }
}
