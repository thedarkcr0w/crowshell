//! The document as it is seen: a white sheet, paragraphs on it, what is at a point.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use std::sync::Arc;

use crow_render::{
    Align as TextAlign, Color, Rect, Renderer, RichAlign, RichText, Room, Run, TextStyle,
};
use crow_theme::ACCENT;
use crow_ui::app::field::{to_byte, to_unit};
use crow_ui::app::{Ui, utf16};

use crate::model::{Align, Doc, List, Para, Pos, Rgb, Style};
use crate::picture::{OBJECT, Picture};
use crate::shown::Shown;

/// How far from a selected picture's corner its handle can be taken, in DIPs.
pub const HANDLE: f32 = 6.0;

/// A sheet as wide as A4, and its margins.
const SHEET: f32 = 794.0;
const MARGIN: f32 = 76.0;
const TOP: f32 = 56.0;
/// How wide a picture is at most when it is put in, in twips: as the sheet between its
/// margins.
pub const ROOM: i32 = ((SHEET - 2.0 * MARGIN) * 15.0) as i32;
pub const BLACK: Color = Color::rgba(20, 20, 24, 1.0);

struct Laid {
    /// Keeps it, so that nothing else gets its address.
    _para: Rc<Para>,
    /// Only near what is seen: it takes 20 KB a paragraph. Made again when it is wanted.
    text: Option<Rc<RichText>>,
    h: f32,
}

pub struct Page {
    pub zoom: f32,
    pub scroll: f32,
    /// Where the document is in the window, and the sheet in it.
    pub area: Rect,
    sheet: Rect,
    laid: RefCell<HashMap<*const Para, Laid>>,
    /// What lays them out.
    renderer: Option<Renderer>,
    /// The part of the document whose paragraphs stay laid out, from the top of the sheet.
    near: (f32, f32),
    /// Of which width and zoom they are.
    key: (u32, u32),
    /// Where each paragraph's text begins, from the top of the sheet, and the end.
    tops: Vec<f32>,
    height: f32,
    marks: HashMap<u32, TextStyle>,
}

pub fn rgb(c: Rgb) -> Color {
    Color::rgba(c[0], c[1], c[2], 1.0)
}

/// Twentieths of a point in DIPs.
pub fn dips(v: i32) -> f32 {
    v as f32 / 15.0
}

impl Page {
    pub fn new() -> Self {
        Self {
            zoom: 1.0,
            scroll: 0.0,
            area: Rect::new(0.0, 0.0, 800.0, 600.0),
            sheet: Rect::new(0.0, 0.0, SHEET, 600.0),
            laid: Default::default(),
            renderer: None,
            near: (0.0, 0.0),
            key: (0, 0),
            tops: Vec::new(),
            height: 0.0,
            marks: HashMap::new(),
        }
    }

    fn margin(&self) -> f32 {
        (MARGIN * self.zoom).min(self.sheet.w * 0.12)
    }

    /// Where a paragraph's text is across: its left edge, and how wide it is.
    fn across(&self, p: &Para) -> (f32, f32) {
        let m = self.margin();
        let w = self.sheet.w - 2.0 * m;
        let indent = (dips(p.look.indent) * self.zoom).min(w * 0.7);
        (self.sheet.x + m + indent, w - indent)
    }

    /// Lays out what is new.
    pub fn settle(&mut self, r: &Renderer, d: &Doc) {
        let w = (SHEET * self.zoom).min(self.area.w - 40.0).max(200.0);
        let x = self.area.x + ((self.area.w - w) / 2.0).max(12.0);
        self.sheet = Rect::new(x, 0.0, w, 0.0);
        self.renderer.get_or_insert_with(|| r.clone());
        let key = (w.to_bits(), self.zoom.to_bits());
        let laid = self.laid.get_mut();
        if key != self.key {
            self.key = key;
            laid.clear();
        }
        if laid.len() > d.paras.len() + 32 {
            let there: std::collections::HashSet<_> = d.paras.iter().map(Rc::as_ptr).collect();
            laid.retain(|k, _| there.contains(k));
        }
        let near = (
            self.scroll - 2.0 * self.area.h,
            self.scroll + 3.0 * self.area.h,
        );
        // Scrolled on by a window: what was passed goes.
        let moved = (near.0 - self.near.0).abs() > self.area.h;
        if moved {
            self.near = near;
        }
        self.tops.clear();
        let mut y = TOP * self.zoom;
        for p in &d.paras {
            y += dips(p.look.before) * self.zoom;
            self.tops.push(y);
            let key = Rc::as_ptr(p);
            let (_, w) = self.across(p);
            let laid = self.laid.get_mut();
            let is_near = |h: f32| y + h > near.0 && y < near.1;
            match laid.get_mut(&key) {
                Some(l) if moved && l.text.is_some() && !is_near(l.h) => l.text = None,
                Some(_) => {}
                None => match lay(r, p, w, self.zoom) {
                    Ok((text, h)) => {
                        let l = Laid {
                            _para: p.clone(),
                            text: is_near(h).then(|| Rc::new(text)),
                            h,
                        };
                        laid.insert(key, l);
                    }
                    Err(e) => eprintln!("layout: {e}"),
                },
            }
            y += laid.get(&key).map_or(20.0, |l| l.h);
            y += dips(p.look.after) * self.zoom;
        }
        self.height = (y + TOP * self.zoom).max(self.area.h - 24.0);
        self.scroll = self.scroll.clamp(0.0, self.most());
    }

    /// The whole with room above and below.
    fn whole(&self) -> f32 {
        self.height + 24.0
    }

    fn most(&self) -> f32 {
        (self.whole() - self.area.h).max(0.0)
    }

    /// How much is seen, and where: parts of 1.
    pub fn bar(&self) -> (f32, f32) {
        let most = self.most();
        let at = if most > 0.0 { self.scroll / most } else { 0.0 };
        (at, (self.area.h / self.whole()).min(1.0))
    }

    pub fn scroll_to(&mut self, part: f32) {
        self.scroll = part.clamp(0.0, 1.0) * self.most();
    }

    fn top(&self) -> f32 {
        self.area.y + 12.0 - self.scroll
    }

    /// A paragraph's text as it is laid out, and how tall it is.
    fn get(&self, d: &Doc, p: usize) -> Option<(Rc<RichText>, f32)> {
        let para = &d.paras[p];
        let mut laid = self.laid.borrow_mut();
        let l = laid.get_mut(&Rc::as_ptr(para))?;
        if l.text.is_none() {
            let (_, w) = self.across(para);
            let (text, _) = lay(self.renderer.as_ref()?, para, w, self.zoom).ok()?;
            l.text = Some(Rc::new(text));
        }
        Some((l.text.clone()?, l.h))
    }

    /// How tall a paragraph is.
    fn tall(&self, d: &Doc, p: usize) -> Option<f32> {
        Some(self.laid.borrow().get(&Rc::as_ptr(&d.paras[p]))?.h)
    }

    /// The place at a point of the window.
    pub fn at(&self, d: &Doc, x: f32, y: f32) -> Pos {
        let y = y - self.top();
        let after = self.tops.partition_point(|t| *t <= y);
        let p = after.saturating_sub(1).min(d.paras.len() - 1);
        let (Some((text, h)), Some(top)) = (self.get(d, p), self.tops.get(p)) else {
            return Pos::new(p, 0);
        };
        let para = &d.paras[p];
        let (left, _) = self.across(para);
        // Tiny letters make rows of less than a pixel.
        let u = text
            .layout
            .at(x - left, (y - top).clamp(0.0, (h - 1.0).max(0.0)));
        Pos::new(p, to_byte(&para.text, u))
    }

    /// Where the caret before a place is, in the window.
    pub fn caret(&self, d: &Doc, at: Pos) -> Option<Rect> {
        let (text, _) = self.get(d, at.p)?;
        let para = &d.paras[at.p];
        let (left, _) = self.across(para);
        let c = text.layout.caret(to_unit(&para.text, at.o));
        let y = self.top() + self.tops.get(at.p)? + c.y;
        Some(Rect::new(left + c.x, y, 1.5, c.h))
    }

    /// The place a row further down (or up) and `by` beyond it, `x` from the left of the
    /// window.
    pub fn row(&self, d: &Doc, at: Pos, x: f32, down: bool, by: f32) -> Pos {
        let Some(c) = self.caret(d, at) else {
            return at;
        };
        if !down {
            return self.at(d, x, c.y - 2.0 - by);
        }
        let to = self.at(d, x, c.bottom() + 2.0 + by);
        // The gap between two paragraphs is the upper one's.
        let same = self.caret(d, to).is_some_and(|k| k.y <= c.y + 0.5);
        match self.tops.get(at.p + 1) {
            Some(t) if same => self.at(d, x, self.top() + t + 2.0),
            _ => to,
        }
    }

    /// Where the row of a place begins and ends.
    pub fn row_ends(&self, d: &Doc, at: Pos) -> (Pos, Pos) {
        let Some(c) = self.caret(d, at) else {
            return (at, at);
        };
        let y = c.y + c.h / 2.0;
        (self.at(d, -1.0e4, y), self.at(d, 1.0e6, y))
    }

    /// Scrolls no further than it takes to show the caret.
    pub fn reveal(&mut self, d: &Doc) {
        let Some(c) = self.caret(d, d.caret) else {
            return;
        };
        let (top, bottom) = (self.area.y + 12.0, self.area.bottom() - 24.0);
        if c.y < top {
            self.scroll -= top - c.y;
        } else if c.bottom() > bottom {
            self.scroll += c.bottom() - bottom;
        }
        self.scroll = self.scroll.clamp(0.0, self.most());
    }

    /// Where a picture's place is in the window, when it is laid out.
    pub fn picture_box(&self, d: &Doc, at: Pos) -> Option<Rect> {
        let (text, _) = self.get(d, at.p)?;
        let para = &d.paras[at.p];
        let u = to_unit(&para.text, at.o);
        let (_, r) = text.rooms().into_iter().find(|(k, _)| *k == u)?;
        let (left, _) = self.across(para);
        let y = self.top() + self.tops.get(at.p)?;
        Some(Rect::new(left + r.x, y + r.y, r.w, r.h))
    }

    /// The picture at a point of the window, if there is one.
    pub fn picture_at(&self, d: &Doc, x: f32, y: f32) -> Option<Pos> {
        let at = self.at(d, x, y);
        // The point is on its left half or its right one: the place before it or after it.
        let before = Pos::new(at.p, d.paras[at.p].prev(at.o));
        [at, before].into_iter().find(|&p| {
            d.picture_at(p).is_some()
                && self
                    .picture_box(d, p)
                    .is_some_and(|r| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
        })
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, d: &Doc, caret: bool, shown: &Shown) {
        self.settle(ui.r, d);
        let (a, b) = d.selection();
        // A picture by itself has a frame for it instead.
        let marked = a < b && d.picture_selected().is_none();
        let area = self.area;
        let top = self.top();
        let sheet = Rect::new(self.sheet.x, top, self.sheet.w, self.height);
        let mut marks = std::mem::take(&mut self.marks);
        ui.clip(area, |ui| {
            let shade = Color::rgba(0, 0, 0, 0.4);
            ui.c.shadow_around(sheet, 2.0, 2.0, 14.0, shade);
            ui.c.fill_rect(sheet, Color::rgba(255, 255, 255, 1.0));
            let first = self.tops.partition_point(|t| *t + top < area.y - 3000.0);
            let mut number = 0;
            for (p, para) in d.paras.iter().enumerate() {
                number = match para.look.list {
                    List::Number => number + 1,
                    _ => 0,
                };
                if p + 1 < first {
                    continue;
                }
                let y = top + self.tops[p];
                if y > area.bottom() {
                    break;
                }
                if self.tall(d, p).is_none_or(|h| y + h < area.y) {
                    continue;
                }
                let Some((text, _)) = self.get(d, p) else {
                    continue;
                };
                let (x, _) = self.across(para);
                ui.c.rich_back(&text, x, y);
                if marked && a.p <= p && p <= b.p {
                    let from = if a.p == p { a.o } else { 0 };
                    let to = if b.p == p { b.o } else { para.text.len() };
                    let u = |o| to_unit(&para.text, o);
                    let color = ACCENT.with_alpha(0.35);
                    for k in text.layout.range(u(from), u(to)) {
                        ui.c.fill_rect(Rect::new(x + k.x, y + k.y, k.w, k.h), color);
                    }
                    if b.p > p {
                        // The end of the paragraph too.
                        let k = text.layout.caret(u(para.text.len()));
                        ui.c.fill_rect(Rect::new(x + k.x, y + k.y, 5.0, k.h), color);
                    }
                }
                ui.c.rich_text(&text, x, y);
                let rooms = text.rooms();
                if !rooms.is_empty() {
                    for (u, o, pict) in pictures(para) {
                        let Some((_, r)) = rooms.iter().find(|(k, _)| *k == u) else {
                            continue;
                        };
                        let r = Rect::new(x + r.x, y + r.y, r.w, r.h);
                        shown.draw(ui.c, ui.r, pict, r);
                        let at = Pos::new(p, o);
                        if marked && a <= at && at < b {
                            ui.c.fill_rect(r, ACCENT.with_alpha(0.35));
                        }
                    }
                }
                if para.look.list != List::None {
                    let st = para.style_at(0);
                    let size = points(st.size) * self.zoom;
                    let row = text.layout.caret(0);
                    let mark = match para.look.list {
                        List::Number => format!("{number}."),
                        _ => "•".into(),
                    };
                    let key = size.to_bits();
                    if !marks.contains_key(&key)
                        && let Ok(s) = ui.r.text_style(
                            "Segoe UI",
                            size,
                            crow_render::WEIGHT_NORMAL,
                            TextAlign::Trailing,
                        )
                    {
                        marks.insert(key, s);
                    }
                    if let Some(style) = marks.get(&key) {
                        let w = 60.0 * self.zoom;
                        let r = Rect::new(x - w - 8.0 * self.zoom, y + row.y, w, row.h);
                        ui.text(&mark, style, r, st.color.map_or(BLACK, rgb));
                    }
                }
            }
            let picked = d.picture_selected();
            if let Some(r) = picked.and_then(|(at, _)| self.picture_box(d, at)) {
                // A frame, and a handle at each corner to make it larger or smaller by.
                let line = Color::rgba(60, 60, 66, 1.0);
                ui.c.stroke_round_rect(r.inset(-0.5, -0.5), 0.0, line, 1.0);
                for (hx, hy) in corners(r) {
                    let h = Rect::new(hx - 3.5, hy - 3.5, 7.0, 7.0);
                    ui.c.fill_rect(h, Color::rgba(255, 255, 255, 1.0));
                    ui.c.stroke_round_rect(h.inset(0.5, 0.5), 0.0, line, 1.0);
                }
            } else if caret && let Some(c) = self.caret(d, d.caret) {
                ui.c.fill_rect(Rect::new(c.x.round(), c.y, 1.5, c.h), BLACK);
            }
        });
        self.marks = marks;
    }
}

/// The corners of a picture: top left, top right, bottom right, bottom left.
pub fn corners(r: Rect) -> [(f32, f32); 4] {
    [
        (r.x, r.y),
        (r.right(), r.y),
        (r.right(), r.bottom()),
        (r.x, r.bottom()),
    ]
}

/// The pictures of a paragraph: the unit each is at, the byte, and the picture.
pub fn pictures(p: &Para) -> Vec<(usize, usize, &Arc<Picture>)> {
    let mut v = Vec::new();
    let (mut at, mut unit) = (0, 0);
    for s in &p.spans {
        let text = &p.text[at..at + s.len];
        if let Some(pict) = &s.style.pict {
            for (i, c) in text.char_indices() {
                if c == OBJECT {
                    v.push((unit + text[..i].encode_utf16().count(), at + i, pict));
                }
            }
        }
        unit += text.encode_utf16().count();
        at += s.len;
    }
    v
}

/// How large a picture is on the page: as it is, or as wide as the page and no wider.
pub fn picture_size(p: &Picture, w: f32, zoom: f32) -> (f32, f32) {
    let (tw, th) = p.size();
    let (pw, ph) = (dips(tw) * zoom, dips(th) * zoom);
    if pw > w && w > 1.0 {
        (w, ph * w / pw)
    } else {
        (pw, ph)
    }
}

/// Half points in DIPs.
pub fn points(size: u16) -> f32 {
    f32::from(size) / 2.0 * 96.0 / 72.0
}

fn run<'a>(s: &'a Style, range: Range<usize>, zoom: f32) -> Run<'a> {
    Run {
        range,
        family: &s.font,
        size: points(s.size) * zoom,
        bold: s.bold,
        italic: s.italic,
        underline: s.underline,
        strike: s.strike,
        color: s.color.map_or(BLACK, rgb),
        back: s.back.map(rgb),
    }
}

/// A paragraph laid out, and how tall it is.
pub fn lay(r: &Renderer, p: &Para, w: f32, zoom: f32) -> crow_render::Result<(RichText, f32)> {
    let mut at = 0;
    let mut unit = 0;
    let runs: Vec<Run<'_>> = p
        .spans
        .iter()
        .map(|s| {
            let n = p.text[at..at + s.len].encode_utf16().count();
            at += s.len;
            unit += n;
            run(&s.style, unit - n..unit, zoom)
        })
        .collect();
    let align = match p.look.align {
        Align::Left => RichAlign::Left,
        Align::Center => RichAlign::Center,
        Align::Right => RichAlign::Right,
        Align::Justify => RichAlign::Justify,
    };
    let spacing = f32::from(p.look.spacing) / 100.0;
    let rooms: Vec<Room> = pictures(p)
        .into_iter()
        .map(|(at, _, pict)| {
            let (w, h) = picture_size(pict, w, zoom);
            Room { at, w, h }
        })
        .collect();
    let text = r.rich_text_with(&utf16(&p.text), &runs, &rooms, w, align, spacing)?;
    let (_, h) = text.layout.size();
    Ok((text, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::How;

    fn page(text: &str) -> (Renderer, Page, Doc) {
        let r = Renderer::new().unwrap();
        let mut d = Doc::default();
        d.insert(text, How::Other);
        let mut p = Page::new();
        p.settle(&r, &d);
        (r, p, d)
    }

    #[test]
    fn places_are_found_again() {
        let (_r, p, d) = page(
            "First line\nsecond, which is very long and goes on and on so that it has to wrap at the end of the sheet, at least once\n\nlast",
        );
        for at in [
            Pos::new(0, 0),
            Pos::new(0, 5),
            Pos::new(1, 3),
            Pos::new(1, 100),
            Pos::new(2, 0),
            Pos::new(3, 4),
        ] {
            let c = p.caret(&d, at).unwrap();
            assert_eq!(p.at(&d, c.x + 0.1, c.y + c.h / 2.0), at);
        }
        let laid = p.laid.borrow();
        let texts = laid.values().filter_map(|l| l.text.as_ref());
        let wide = texts.map(|t| t.layout.size().0);
        assert!(wide.fold(0.0, f32::max) <= SHEET - 2.0 * MARGIN + 1.0);
    }

    #[test]
    fn letters_of_no_size() {
        let r = Renderer::new().unwrap();
        let mut d = Doc::default();
        d.restyle(|s| s.size = 2);
        d.insert("tiny", How::Other);
        let mut p = Page::new();
        p.zoom = 0.4;
        p.settle(&r, &d);
        assert_eq!(p.at(&d, 300.0, 300.0).p, 0);
    }

    #[test]
    fn rows() {
        let (_r, p, d) = page("one\n\nthree");
        let x = p.caret(&d, Pos::new(0, 2)).unwrap().x;
        let a = p.row(&d, Pos::new(0, 2), x, true, 0.0);
        assert_eq!(a, Pos::new(1, 0));
        let b = p.row(&d, a, x, true, 0.0);
        assert!(b.p == 2 && (1..4).contains(&b.o));
        assert_eq!(p.row(&d, b, x, false, 0.0), Pos::new(1, 0));
        let ends = p.row_ends(&d, Pos::new(2, 2));
        assert_eq!(ends, (Pos::new(2, 0), Pos::new(2, 5)));
    }

    #[test]
    fn only_what_is_near_stays_laid_out() {
        let text = "A line of text.\n".repeat(3000);
        let (_r, p, d) = page(&text);
        let kept = |p: &Page| {
            let laid = p.laid.borrow();
            laid.values().filter(|l| l.text.is_some()).count()
        };
        assert!(kept(&p) < 300, "{}", kept(&p));
        // And is there when it is asked for.
        let c = p.caret(&d, Pos::new(2900, 3)).unwrap();
        assert_eq!(p.at(&d, c.x + 0.1, c.y + c.h / 2.0), Pos::new(2900, 3));
    }

    #[test]
    fn only_what_changed_is_laid_out_again() {
        let (r, mut p, mut d) = page("one\ntwo");
        let before: Vec<_> = d.paras.iter().map(Rc::as_ptr).collect();
        d.insert("!", How::Type);
        p.settle(&r, &d);
        assert_eq!(Rc::as_ptr(&d.paras[0]), before[0]);
        assert_ne!(Rc::as_ptr(&d.paras[1]), before[1]);
    }
}
