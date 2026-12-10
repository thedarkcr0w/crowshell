//! What the simpler Settings pages have in common: [`Page`], which `main` draws and clicks
//! without knowing which page it is, and [`ListPage`], a page of titled groups of rows with
//! buttons, which only needs to be told what to show ([`Source`]).

use crow_render::{Align, Canvas, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER, SELECTED};
use crow_theme::{FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::Win;

/// A message for the bottom of the window, and whether it is bad news.
pub type Note = Option<(String, bool)>;

pub trait Page {
    /// Read what it shows again (the page was opened, or Settings came back to the front).
    fn refresh(&mut self) {}
    /// Height of the whole page, for scrolling.
    fn height(&self, area: Rect) -> f32;
    /// What is at a point; `area` is scrolled.
    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize>;
    fn click(&mut self, hit: usize, win: Win) -> Note;
    /// A typed character; returns whether the page used it.
    fn typed(&mut self, _c: char) -> bool {
        false
    }
    /// A used character goes to the top of the page (a search does).
    fn typing_scrolls_up(&self) -> bool {
        true
    }
    /// The window, once there is one: pages with workers post to it.
    fn window(&mut self, _win: Win) {}
    /// A worker posted: take what it found.
    fn poll(&mut self) {}
    /// Do now what a worker would do (snapshots, which have no window).
    fn settle(&mut self) {}
    /// The left button went down; `true`: a drag begins, and no click comes of it.
    fn press(&mut self, _area: Rect, _x: f32, _y: f32) -> bool {
        false
    }
    /// The pointer moved during a drag.
    fn drag(&mut self, _area: Rect, _x: f32, _y: f32) {}
    /// The drag is over.
    fn release(&mut self) -> Note {
        None
    }
    /// A click on nothing.
    fn click_away(&mut self) {}
    /// `view` is the part of the window the page shows in.
    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>);
}

pub struct Button {
    pub label: String,
    /// The choice that is on now.
    pub on: bool,
    pub id: usize,
}

pub fn button(label: impl Into<String>, id: usize) -> Button {
    Button {
        label: label.into(),
        on: false,
        id,
    }
}

pub struct Row {
    pub glyph: char,
    pub title: String,
    pub sub: String,
    pub buttons: Vec<Button>,
}

pub struct Group {
    pub title: String,
    pub rows: Vec<Row>,
}

/// What a [`ListPage`] shows.
pub trait Source {
    fn groups(&mut self) -> Vec<Group>;
    /// Button `id` was clicked.
    fn click(&mut self, id: usize, win: Win) -> Note;
}

const HEAD_H: f32 = 34.0;
const ROW_H: f32 = 64.0;
const GAP: f32 = 6.0;
const BUTTON_H: f32 = 32.0;

pub struct ListPage<S> {
    source: S,
    groups: Vec<Group>,
    /// Widths of the buttons, in the order of the rows.
    widths: Vec<f32>,
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
    measure: Renderer,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl<S: Source> ListPage<S> {
    pub fn new(r: &Renderer, source: S) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        let mut p = Self {
            source,
            groups: Vec::new(),
            widths: Vec::new(),
            head: r.text_style(FONT, 12.5, B, Align::Leading)?,
            title: r.text_style(FONT, 13.0, B, Align::Leading)?,
            sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            button: r.text_style(FONT, 12.0, B, Align::Center)?,
            measure: Renderer::new()?,
        };
        p.reload();
        Ok(p)
    }

    fn reload(&mut self) {
        self.groups = self.source.groups();
        let rows = self.groups.iter().flat_map(|g| &g.rows);
        self.widths = rows
            .flat_map(|r| &r.buttons)
            .map(|b| (self.measure.measure(&utf16(&b.label), &self.button) + 28.0).ceil())
            .collect();
    }

    /// Calls `f` with each part and where it goes.
    fn lay_out(&self, area: Rect, mut f: impl FnMut(Part<'_>, Rect)) -> f32 {
        let mut y = area.y;
        let mut n = 0;
        for g in &self.groups {
            if !g.title.is_empty() {
                let at = Rect::new(area.x + 2.0, y, area.w - 4.0, HEAD_H);
                f(Part::Head(&g.title), at);
                y += HEAD_H;
            }
            for row in &g.rows {
                let card = Rect::new(area.x, y, area.w, ROW_H);
                let widths = &self.widths[n..n + row.buttons.len()];
                n += row.buttons.len();
                let total: f32 = widths.iter().map(|w| w + 8.0).sum();
                let mut x = card.right() - 16.0 - total + 8.0;
                f(Part::Row(row, x - 12.0), card);
                for (b, w) in row.buttons.iter().zip(widths) {
                    let at = Rect::new(x, y + (ROW_H - BUTTON_H) / 2.0, *w, BUTTON_H);
                    f(Part::Button(b), at);
                    x += w + 8.0;
                }
                y += ROW_H + GAP;
            }
            y += 8.0;
        }
        y - area.y
    }
}

enum Part<'a> {
    Head(&'a str),
    /// A row, and where its buttons start.
    Row(&'a Row, f32),
    Button(&'a Button),
}

impl<S: Source> Page for ListPage<S> {
    fn refresh(&mut self) {
        self.reload();
    }

    fn height(&self, area: Rect) -> f32 {
        self.lay_out(area, |_, _| ()) + 8.0
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let mut found = None;
        self.lay_out(area, |part, r| {
            if let Part::Button(b) = part
                && r.contains(x, y)
            {
                found = Some(b.id);
            }
        });
        found
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let note = self.source.click(hit, win);
        self.reload();
        note
    }

    fn draw(&self, c: &mut Canvas<'_>, _: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.lay_out(area, |part, r| {
            if r.bottom() < view.y || r.y > view.bottom() {
                return;
            }
            match part {
                Part::Head(t) => c.text(&utf16(t), &self.head, r, MUTED),
                Part::Row(row, right) => {
                    c.fill_round_rect(r, 12.0, CARD);
                    let g = Rect::new(r.x + 14.0, r.y, 32.0, r.h);
                    c.text(&utf16(&row.glyph.to_string()), &self.glyph, g, TEXT);
                    let x = r.x + 58.0;
                    let w = (right - x).max(0.0);
                    let (t, s) = if row.sub.is_empty() {
                        (Rect::new(x, r.y, w, r.h), None)
                    } else {
                        let sub = Rect::new(x, r.y + 33.0, w, 18.0);
                        (Rect::new(x, r.y + 12.0, w, 21.0), Some(sub))
                    };
                    c.text(&utf16(&row.title), &self.title, t, TEXT);
                    if let Some(s) = s {
                        c.text(&utf16(&row.sub), &self.sub, s, MUTED);
                    }
                }
                Part::Button(b) => {
                    let fill = match (b.on, hover == Some(b.id)) {
                        (true, _) => SELECTED,
                        (_, true) => CARD_HOVER,
                        _ => CARD,
                    };
                    c.fill_round_rect(r, 8.0, fill);
                    c.text(&utf16(&b.label), &self.button, r, TEXT);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Two;

    impl Source for Two {
        fn groups(&mut self) -> Vec<Group> {
            let row = |id| Row {
                glyph: 'x',
                title: "T".into(),
                sub: String::new(),
                buttons: vec![button("One", id), button("Two", id + 1)],
            };
            vec![
                Group {
                    title: "A".into(),
                    rows: vec![row(10)],
                },
                Group {
                    title: String::new(),
                    rows: vec![row(20)],
                },
            ]
        }
        fn click(&mut self, id: usize, _: Win) -> Note {
            Some((id.to_string(), false))
        }
    }

    #[test]
    fn finds_the_buttons() {
        let r = Renderer::new().unwrap();
        let p = ListPage::new(&r, Two).unwrap();
        let area = Rect::new(100.0, 50.0, 600.0, 400.0);
        let right = area.right() - 20.0;
        let first = area.y + HEAD_H + ROW_H / 2.0;
        assert_eq!(p.hit(area, right, first), Some(11));
        let second = area.y + HEAD_H + ROW_H + GAP + 8.0 + ROW_H / 2.0;
        assert_eq!(p.hit(area, right, second), Some(21));
        assert_eq!(p.hit(area, area.x + 30.0, first), None);
        assert!(p.height(area) > second - area.y);
    }
}
