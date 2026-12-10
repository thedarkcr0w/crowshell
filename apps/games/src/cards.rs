//! Playing cards, drawn by ourselves: faces, pips, the back, and the pictures of them that
//! are kept for as long as they have one size.

use std::collections::HashMap;
use std::f32::consts::TAU;

use crow_render::{
    Align, Canvas, Color, Image, Rect, Renderer, TextStyle, WEIGHT_BOLD, WEIGHT_SEMIBOLD,
};
use crow_ui::app::utf16;

/// Height of a card for its width.
pub const RATIO: f32 = 1.42;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Card {
    /// 1 (ace) to 13 (king).
    pub rank: u8,
    /// Clubs, diamonds, hearts, spades.
    pub suit: u8,
    /// Tells the two decks of Spider apart.
    pub deck: u8,
    pub up: bool,
}

impl Card {
    pub fn red(self) -> bool {
        self.suit == 1 || self.suit == 2
    }

    /// Which card it is, whichever way up.
    pub fn id(self) -> usize {
        usize::from(self.deck) * 52 + self.face()
    }

    /// Which face it has.
    pub fn face(self) -> usize {
        usize::from(self.suit) * 13 + usize::from(self.rank) - 1
    }

    pub fn to_text(self) -> String {
        let n = self.id() + usize::from(self.up) * 1000;
        n.to_string()
    }

    pub fn parse(s: &str) -> Option<Self> {
        let n: usize = s.parse().ok()?;
        let (up, n) = (n >= 1000, n % 1000);
        (n < 52 * 8).then_some(Self {
            deck: (n / 52) as u8,
            suit: (n % 52 / 13) as u8,
            rank: (n % 13 + 1) as u8,
            up,
        })
    }
}

/// `decks` times four suits; with fewer suits, they come more often.
pub fn deck(decks: u8, suits: u8) -> Vec<Card> {
    let mut v = Vec::new();
    for deck in 0..decks {
        for s in 0..4u8 {
            for rank in 1..=13 {
                let suit = match suits {
                    1 => 3,
                    2 => [2, 3][usize::from(s % 2)],
                    _ => s,
                };
                // Equal cards are told apart by the deck they are said to be of.
                let deck = match suits {
                    1 => deck * 4 + s,
                    2 => deck * 2 + s / 2,
                    _ => deck,
                };
                v.push(Card {
                    rank,
                    suit,
                    deck,
                    up: false,
                });
            }
        }
    }
    v
}

/// Chance, from a seed.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn from_clock() -> Self {
        use std::hash::{BuildHasher, Hasher};
        // Every one of these is seeded anew by the system.
        let h = std::collections::hash_map::RandomState::new();
        let mut h = h.build_hasher();
        h.write_u32(std::process::id());
        Self(h.finish() | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

const RED: Color = Color::rgba(206, 32, 48, 1.0);
const BLACK: Color = Color::rgba(26, 28, 36, 1.0);
const WHITE: Color = Color::rgba(255, 255, 255, 1.0);

pub fn ink(suit: u8) -> Color {
    if suit == 1 || suit == 2 { RED } else { BLACK }
}

fn heart(n: usize) -> Vec<(f32, f32)> {
    (0..n)
        .map(|i| {
            let t = TAU * i as f32 / n as f32;
            let y =
                13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            (16.0 * t.sin().powi(3) / 34.0, -(y + 2.5) / 34.0)
        })
        .collect()
}

/// A suit's sign, `s` high, about a point.
pub fn suit(c: &mut Canvas<'_>, suit: u8, x: f32, y: f32, s: f32, color: Color) {
    let at = |v: &[(f32, f32)]| -> Vec<(f32, f32)> {
        v.iter().map(|(a, b)| (x + a * s, y + b * s)).collect()
    };
    let stem = [
        (-0.05, 0.05),
        (0.05, 0.05),
        (0.08, 0.3),
        (0.22, 0.49),
        (-0.22, 0.49),
        (-0.08, 0.3),
    ];
    match suit {
        0 => {
            for (cx, cy) in [(0.0, -0.24), (-0.25, 0.12), (0.25, 0.12)] {
                let r = 0.235 * s;
                c.fill_ellipse(x + cx * s, y + cy * s, r, r, color);
            }
            c.fill_ellipse(x, y, 0.12 * s, 0.14 * s, color);
            c.fill_polygon(&at(&stem), color);
        }
        1 => {
            // Its sides bend inwards a little.
            let corner = [(0.0, -0.52), (0.4, 0.0), (0.0, 0.52), (-0.4, 0.0)];
            let mut v = Vec::new();
            for i in 0..4 {
                let (a, b) = (corner[i], corner[(i + 1) % 4]);
                let m = ((a.0 + b.0) * 0.43, (a.1 + b.1) * 0.43);
                for k in 0..8 {
                    let t = k as f32 / 8.0;
                    let u = 1.0 - t;
                    v.push((
                        u * u * a.0 + 2.0 * u * t * m.0 + t * t * b.0,
                        u * u * a.1 + 2.0 * u * t * m.1 + t * t * b.1,
                    ));
                }
            }
            c.fill_polygon(&at(&v), color);
        }
        2 => c.fill_polygon(&at(&heart(48)), color),
        _ => {
            let v: Vec<_> = heart(48)
                .into_iter()
                .map(|(a, b)| (a * 0.96, -b * 0.92 - 0.06))
                .collect();
            c.fill_polygon(&at(&v), color);
            c.fill_polygon(&at(&stem), color);
        }
    }
}

fn rank_name(rank: u8) -> String {
    match rank {
        1 => "A".into(),
        11 => "J".into(),
        12 => "Q".into(),
        13 => "K".into(),
        n => n.to_string(),
    }
}

/// Where the pips of a number are: across (-1, 0, 1) and down (0 to 1).
fn pips(rank: u8) -> &'static [(f32, f32)] {
    match rank {
        2 => &[(0.0, 0.0), (0.0, 1.0)],
        3 => &[(0.0, 0.0), (0.0, 0.5), (0.0, 1.0)],
        4 => &[(-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (1.0, 1.0)],
        5 => &[(-1.0, 0.0), (1.0, 0.0), (0.0, 0.5), (-1.0, 1.0), (1.0, 1.0)],
        6 => &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ],
        7 => &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (0.0, 0.25),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ],
        8 => &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (0.0, 0.25),
            (-1.0, 0.5),
            (1.0, 0.5),
            (0.0, 0.75),
            (-1.0, 1.0),
            (1.0, 1.0),
        ],
        9 => &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.333),
            (1.0, 0.333),
            (0.0, 0.5),
            (-1.0, 0.667),
            (1.0, 0.667),
            (-1.0, 1.0),
            (1.0, 1.0),
        ],
        10 => &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (0.0, 0.167),
            (-1.0, 0.333),
            (1.0, 0.333),
            (-1.0, 0.667),
            (1.0, 0.667),
            (0.0, 0.833),
            (-1.0, 1.0),
            (1.0, 1.0),
        ],
        _ => &[],
    }
}

/// The styles for cards of one width.
struct Type {
    index: TextStyle,
    letter: TextStyle,
}

impl Type {
    fn new(r: &Renderer, w: f32) -> crow_render::Result<Self> {
        let f = crow_theme::FONT_DISPLAY;
        Ok(Self {
            index: r
                .text_style(f, w * 0.2, WEIGHT_BOLD, Align::Center)?
                .untrimmed()?,
            letter: r
                .text_style(f, w * 0.34, WEIGHT_SEMIBOLD, Align::Center)?
                .untrimmed()?,
        })
    }
}

fn paper(c: &mut Canvas<'_>, w: f32, h: f32) {
    let r = Rect::new(0.0, 0.0, w, h);
    let k = w * 0.075;
    c.fill_round_rect(r, k, Color::rgba(0, 0, 0, 0.28));
    let inner = r.inset(0.6, 0.6);
    c.fill_round_rect_vgradient(
        inner,
        k - 0.5,
        Color::rgba(255, 255, 255, 1.0),
        Color::rgba(243, 244, 248, 1.0),
    );
}

/// The emblem over a court card's letter: a feather, a tiara, a crown.
fn emblem(c: &mut Canvas<'_>, rank: u8, x: f32, y: f32, s: f32, color: Color) {
    let at = |v: &[(f32, f32)]| -> Vec<(f32, f32)> {
        v.iter().map(|(a, b)| (x + a * s, y + b * s)).collect()
    };
    let gold = Color::rgba(232, 172, 46, 1.0);
    match rank {
        11 => {
            let feather = [
                (-0.5, 0.35),
                (-0.28, 0.02),
                (0.05, -0.26),
                (0.5, -0.4),
                (0.4, -0.08),
                (0.14, 0.2),
                (-0.2, 0.3),
            ];
            c.fill_polygon(&at(&feather), gold);
            let v = at(&[(-0.6, 0.45), (0.34, -0.26)]);
            c.line(v[0], v[1], color, (s * 0.06).max(1.0));
        }
        12 => {
            let tiara = [
                (-0.55, -0.12),
                (-0.28, 0.08),
                (0.0, -0.42),
                (0.28, 0.08),
                (0.55, -0.12),
                (0.46, 0.4),
                (-0.46, 0.4),
            ];
            c.fill_polygon(&at(&tiara), gold);
            for (a, b) in [(-0.55, -0.16), (0.0, -0.46), (0.55, -0.16)] {
                c.fill_ellipse(x + a * s, y + b * s, s * 0.09, s * 0.09, color);
            }
        }
        _ => {
            let crown = [
                (-0.6, -0.3),
                (-0.3, 0.02),
                (-0.16, -0.36),
                (0.0, -0.08),
                (0.16, -0.36),
                (0.3, 0.02),
                (0.6, -0.3),
                (0.48, 0.4),
                (-0.48, 0.4),
            ];
            c.fill_polygon(&at(&crown), gold);
            let band = Rect::new(x - 0.47 * s, y + 0.22 * s, 0.94 * s, 0.13 * s);
            c.fill_rect(band, color);
            for (a, b) in [(-0.6, -0.34), (-0.16, -0.4), (0.16, -0.4), (0.6, -0.34)] {
                c.fill_ellipse(x + a * s, y + b * s, s * 0.07, s * 0.07, color);
            }
        }
    }
}

fn face(c: &mut Canvas<'_>, t: &Type, card: usize, w: f32, h: f32) {
    let (s, rank) = ((card / 13) as u8, (card % 13 + 1) as u8);
    let color = ink(s);
    paper(c, w, h);
    let name = utf16(&rank_name(rank));
    let corner = |c: &mut Canvas<'_>| {
        let r = Rect::new(w * 0.003, h * 0.015, w * 0.25, w * 0.24);
        c.text(&name, &t.index, r, color);
        suit(c, s, w * 0.128, h * 0.222, w * 0.135, color);
    };
    corner(c);
    c.scaled((w / 2.0, h / 2.0), (-1.0, -1.0), corner);
    let (cx, cy) = (w / 2.0, h / 2.0);
    match rank {
        1 => {
            // The ace of spades is larger, as ever.
            let size = if s == 3 { 0.62 } else { 0.5 };
            suit(c, s, cx, cy, w * size, color);
        }
        11..=13 => {
            let panel = Rect::new(w * 0.24, h * 0.12, w * 0.52, h * 0.76);
            let tint = if color == RED {
                Color::rgba(250, 226, 228, 1.0)
            } else {
                Color::rgba(224, 228, 240, 1.0)
            };
            c.fill_round_rect(panel, w * 0.05, tint);
            c.stroke_round_rect(
                panel.inset(0.5, 0.5),
                w * 0.05,
                color.with_alpha(0.5),
                (w * 0.01).max(0.8),
            );
            c.line(
                (panel.x + w * 0.05, cy),
                (panel.right() - w * 0.05, cy),
                color.with_alpha(0.3),
                (w * 0.008).max(0.7),
            );
            let half = |c: &mut Canvas<'_>| {
                emblem(c, rank, cx, h * 0.2, w * 0.26, color);
                let r = Rect::new(panel.x, h * 0.19, panel.w, h * 0.3);
                c.text(&name, &t.letter, r, color);
                suit(c, s, cx - w * 0.17, h * 0.45, w * 0.09, color);
                suit(c, s, cx + w * 0.17, h * 0.45, w * 0.09, color);
            };
            half(c);
            c.scaled((cx, cy), (-1.0, -1.0), half);
        }
        n => {
            let (top, tall) = (h * 0.19, h * 0.62);
            let size = w * if n > 8 { 0.185 } else { 0.2 };
            let one = |c: &mut Canvas<'_>, x: f32, y: f32| {
                suit(c, s, cx + x * w * 0.165, top + y * tall, size, color);
            };
            // Those of the lower half stand on their heads.
            for &(x, y) in pips(n).iter().filter(|p| p.1 <= 0.5) {
                one(c, x, y);
            }
            c.scaled((cx, cy), (-1.0, -1.0), |c| {
                for &(x, y) in pips(n).iter().filter(|p| p.1 > 0.5) {
                    one(c, -x, 1.0 - y);
                }
            });
        }
    }
}

fn back(c: &mut Canvas<'_>, w: f32, h: f32) {
    paper(c, w, h);
    let m = w * 0.06;
    let r = Rect::new(m, m, w - 2.0 * m, h - 2.0 * m);
    let k = w * 0.045;
    c.fill_round_rect_vgradient(
        r,
        k,
        Color::rgba(46, 108, 214, 1.0),
        Color::rgba(22, 44, 122, 1.0),
    );
    c.clip(r.inset(1.0, 1.0), |c| {
        let step = w / 7.0;
        let line = WHITE.with_alpha(0.13);
        let mut x = -h;
        while x < w + h {
            c.line((x, 0.0), (x + h, h), line, (w * 0.012).max(0.7));
            c.line((x + h, 0.0), (x, h), line, (w * 0.012).max(0.7));
            x += step;
        }
    });
    c.stroke_round_rect(
        r.inset(w * 0.025, w * 0.025),
        k * 0.6,
        WHITE.with_alpha(0.3),
        (w * 0.01).max(0.7),
    );
    let (cx, cy, s) = (w / 2.0, h / 2.0, w * 0.2);
    c.fill_ellipse(cx, cy, s, s, Color::rgba(20, 40, 110, 1.0));
    c.stroke_ellipse(cx, cy, s, s, WHITE.with_alpha(0.5), (w * 0.012).max(0.8));
    crow(c, cx, cy, s * 1.45, WHITE.with_alpha(0.92));
}

/// A crow in flight, about a point.
pub fn crow(c: &mut Canvas<'_>, x: f32, y: f32, s: f32, color: Color) {
    let crow: [(f32, f32); 14] = [
        (190.0, 560.0),
        (330.0, 500.0),
        (430.0, 300.0),
        (520.0, 250.0),
        (560.0, 420.0),
        (640.0, 400.0),
        (720.0, 420.0),
        (850.0, 480.0),
        (740.0, 510.0),
        (700.0, 600.0),
        (560.0, 690.0),
        (380.0, 690.0),
        (190.0, 780.0),
        (300.0, 640.0),
    ];
    let k = s / 1024.0;
    let v: Vec<_> = crow
        .iter()
        .map(|(a, b)| (x + (a - 520.0) * k, y + (b - 515.0) * k))
        .collect();
    c.fill_polygon(&v, color);
}

impl Pictures {
    /// The letter on an empty place.
    pub fn letter(&self, c: &mut Canvas<'_>, text: &str, r: Rect, color: Color) {
        if let Some(t) = &self.style {
            c.text(&utf16(text), &t.letter, r, color);
        }
    }
}

/// The pictures of the cards, for the size they are shown in.
#[derive(Default)]
pub struct Pictures {
    key: (u32, u32),
    style: Option<Type>,
    faces: HashMap<usize, Image>,
}

/// The card that is not turned up.
const BACK: usize = 99;

impl Pictures {
    /// Cards `w` DIPs wide from now on, at `scale` pixels a DIP.
    pub fn fit(&mut self, r: &Renderer, w: f32, scale: f32) {
        let key = (w.to_bits(), scale.to_bits());
        if self.key != key {
            self.faces.clear();
            self.style = Type::new(r, w).ok();
            self.key = key;
        }
    }

    pub fn release(&mut self) {
        self.faces.clear();
    }

    fn image(&mut self, r: &Renderer, n: usize) -> Option<&Image> {
        let (w, scale) = (f32::from_bits(self.key.0), f32::from_bits(self.key.1));
        let h = (w * RATIO).round();
        if !self.faces.contains_key(&n) {
            let t = self.style.as_ref()?;
            let i = r
                .picture(w, h, scale, |c| {
                    if n == BACK {
                        back(c, w, h);
                    } else {
                        face(c, t, n, w, h);
                    }
                })
                .ok()?;
            self.faces.insert(n, i);
        }
        self.faces.get(&n)
    }

    /// Draws a card in `at`; `turn` is how far it is turned over, 1 being flat.
    pub fn draw(&mut self, c: &mut Canvas<'_>, r: &Renderer, card: Card, at: Rect, turn: f32) {
        let n = if card.up { card.face() } else { BACK };
        if let Some(i) = self.image(r, n) {
            let w = at.w * turn.abs();
            let at = Rect::new(at.x + (at.w - w) / 2.0, at.y, w, at.h);
            c.image(i, at, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decks() {
        for (decks, suits, n) in [(1, 4, 52), (2, 4, 104), (2, 2, 104), (2, 1, 104)] {
            let d = deck(decks, suits);
            assert_eq!(d.len(), n);
            let mut ids: Vec<usize> = d.iter().map(|c| c.id()).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), n, "{decks} {suits}");
            for c in d {
                let c = Card { up: true, ..c };
                assert_eq!(Card::parse(&c.to_text()), Some(c));
            }
        }
        assert_eq!(Card::parse("x"), None);
    }

    #[test]
    fn as_many_pips_as_it_says() {
        for n in 2..=10 {
            assert_eq!(pips(n).len(), usize::from(n));
        }
    }

    #[test]
    fn shuffling_keeps_all() {
        let mut d = deck(1, 4);
        let mut r = Rng(7);
        r.shuffle(&mut d);
        assert_ne!(d, deck(1, 4));
        d.sort_by_key(|c| c.id());
        assert_eq!(d, deck(1, 4));
    }
}
