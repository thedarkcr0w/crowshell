//! Settings > Control Panel: everything by what it is about, as Windows 7's Control Panel had
//! it: a card for each category, whose lines open the pages.

use crow_render::{Align, Canvas, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FONT, FONT_DISPLAY, FONT_ICONS, TEXT};
use crow_win32::Win;

use crate::SECTIONS;
use crate::nav::CATEGORIES;
use crate::page::{Note, Page};

const GAP: f32 = 12.0;
const HEAD: f32 = 54.0;
const LINE: f32 = 28.0;
const FOOT: f32 = 14.0;
const LEAST_W: f32 = 400.0;

pub struct HomePage {
    head: TextStyle,
    icon: TextStyle,
    glyph: TextStyle,
    line: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl HomePage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            head: r.text_style(FONT_DISPLAY, 16.0, S, Align::Leading)?,
            icon: r.text_style(FONT_ICONS, 22.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
            line: r.text_style(FONT, 12.5, N, Align::Leading)?,
        })
    }

    /// Each category's card, and how far down they go: each goes where the cards end first.
    fn cards(area: Rect) -> (Vec<Rect>, f32) {
        let cols = ((area.w + GAP) / (LEAST_W + GAP)).floor().clamp(1.0, 4.0) as usize;
        let w = (area.w - GAP * (cols as f32 - 1.0)) / cols as f32;
        let mut ends = vec![0.0f32; cols];
        let cards = CATEGORIES
            .iter()
            .map(|cat| {
                let col = (0..cols).fold(0, |a, b| if ends[b] < ends[a] { b } else { a });
                let h = HEAD + cat.sections.len().div_ceil(2) as f32 * LINE + FOOT;
                let x = area.x + col as f32 * (w + GAP);
                let r = Rect::new(x, area.y + ends[col], w, h);
                ends[col] += h + GAP;
                r
            })
            .collect();
        (cards, ends.into_iter().fold(0.0, f32::max))
    }

    /// The lines of a card, in two columns.
    fn lines(card: Rect, sections: &'static [usize]) -> impl Iterator<Item = (usize, Rect)> {
        let down = sections.len().div_ceil(2);
        let w = (card.w - 24.0) / 2.0;
        sections.iter().enumerate().map(move |(i, &s)| {
            let (col, row) = ((i / down) as f32, (i % down) as f32);
            let (x, y) = (card.x + 12.0 + col * w, card.y + HEAD + row * LINE);
            (s, Rect::new(x, y, w - 4.0, LINE))
        })
    }
}

impl Page for HomePage {
    fn height(&self, area: Rect) -> f32 {
        Self::cards(area).1
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let (cards, _) = Self::cards(area);
        CATEGORIES.iter().zip(cards).find_map(|(cat, card)| {
            let found = |(s, r): (usize, Rect)| r.contains(x, y).then_some(s);
            Self::lines(card, cat.sections).find_map(found)
        })
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        crate::go(win, hit);
        None
    }

    fn draw(&self, c: &mut Canvas<'_>, _: &Renderer, area: Rect, _: Rect, hover: Option<usize>) {
        let (cards, _) = Self::cards(area);
        for (cat, card) in CATEGORIES.iter().zip(cards) {
            c.fill_round_rect(card, 12.0, CARD);
            let icon = Rect::new(card.x + 12.0, card.y + 8.0, 36.0, 40.0);
            c.text(&utf16(&cat.glyph.to_string()), &self.icon, icon, ACCENT);
            let title = Rect::new(card.x + 56.0, card.y + 8.0, card.w - 68.0, 40.0);
            c.text(&utf16(cat.title), &self.head, title, TEXT);
            for (s, r) in Self::lines(card, cat.sections) {
                let lit = hover == Some(s);
                if lit {
                    c.fill_round_rect(r, 7.0, CARD_HOVER);
                }
                let (glyph, name) = SECTIONS[s];
                let at = Rect::new(r.x + 6.0, r.y, 22.0, r.h);
                c.text(&utf16(&glyph.to_string()), &self.glyph, at, TEXT);
                let at = Rect::new(r.x + 38.0, r.y, r.w - 42.0, r.h);
                c.text(
                    &utf16(name),
                    &self.line,
                    at,
                    if lit { ACCENT } else { TEXT },
                );
            }
        }
    }
}
