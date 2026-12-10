//! The text as it is seen: rows on the screen, scrolling, what is at a point, where the caret
//! goes.
//!
//! Only what is in the window is ever laid out. A line longer than a few KB (a whole file on
//! one line is common) is shown in stretches of that length, one below the other.

use std::collections::HashMap;
use std::rc::Rc;

use crow_render::{Align, Rect, Renderer, TextLayout, TextStyle, WEIGHT_NORMAL};
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, RED, TEXT};
use crow_ui::app::field::{to_byte, to_unit};
use crow_ui::app::{Ui, utf16};

use crate::doc::Doc;
use crate::find::Finder;
use crate::spell::Speller;
use crate::text::Text;

/// The longest stretch of a line that is laid out as one.
const STRETCH: usize = 4096;
pub const SIZES: std::ops::RangeInclusive<f32> = 6.0..=60.0;
pub const DEFAULT_SIZE: f32 = 14.0;
const TAB: f32 = 4.0;

/// A line, or a stretch of a long one, laid out.
pub struct Seg {
    pub line: usize,
    /// The start of its line.
    first: bool,
    /// The end of its line.
    last: bool,
    pub start: usize,
    /// Without the line break.
    pub end: usize,
    next: Option<usize>,
    s: String,
    layout: TextLayout,
    h: f32,
    w: f32,
}

impl Seg {
    /// Where the caret is, from the stretch's top left.
    fn caret(&self, at: usize) -> Rect {
        let o = at.clamp(self.start, self.end) - self.start;
        self.layout.caret(to_unit(&self.s, o))
    }

    /// The place at a point.
    fn at(&self, x: f32, y: f32) -> usize {
        self.start + to_byte(&self.s, self.layout.at(x, y))
    }
}

pub struct View {
    pub size: f32,
    pub wrap: bool,
    pub numbers: bool,
    family: String,
    /// What it is as long as none was chosen.
    usual: &'static str,
    style: TextStyle,
    number: TextStyle,
    row: f32,
    char_w: f32,
    /// Where the text is, after it was drawn.
    pub area: Rect,
    /// Which document, which state of it and which width the rows are of.
    key: (u64, u64, u32),
    cache: HashMap<usize, Rc<Seg>>,
    /// Parts of the whole, for the scroll bar: at the top, how much is seen.
    pub position: f32,
    pub shown: f32,
    /// The widest row seen so far.
    pub widest: f32,
}

fn styles(
    r: &Renderer,
    family: &str,
    size: f32,
) -> crow_render::Result<(TextStyle, TextStyle, f32, f32)> {
    let plain = r.text_style(family, size, WEIGHT_NORMAL, Align::Leading)?;
    let char_w = r.measure(&utf16("0000000000"), &plain) / 10.0;
    let row = (size * 1.36).round();
    let style = plain.editor(row, TAB * char_w)?;
    let number = r.text_style(
        family,
        (size * 0.86).max(6.0),
        WEIGHT_NORMAL,
        Align::Trailing,
    )?;
    Ok((style, number, row, char_w))
}

impl View {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        let mono = std::path::Path::new(r"C:\Windows\Fonts\CascadiaMono.ttf").exists();
        let family = if mono { "Cascadia Mono" } else { "Consolas" };
        let (style, number, row, char_w) = styles(r, family, DEFAULT_SIZE)?;
        Ok(Self {
            size: DEFAULT_SIZE,
            wrap: true,
            numbers: false,
            family: family.into(),
            usual: family,
            style,
            number,
            row,
            char_w,
            area: Rect::new(0.0, 0.0, 800.0, 500.0),
            key: (0, 0, 0),
            cache: HashMap::new(),
            position: 0.0,
            shown: 1.0,
            widest: 0.0,
        })
    }

    pub fn set_size(&mut self, r: &Renderer, size: f32) {
        let size = size.clamp(*SIZES.start(), *SIZES.end());
        if let Ok((style, number, row, char_w)) = styles(r, &self.family, size) {
            (self.style, self.number, self.row, self.char_w) = (style, number, row, char_w);
            self.size = size;
            self.forget();
        }
    }

    pub fn set_font(&mut self, r: &Renderer, family: &str) {
        self.family = family.into();
        self.set_size(r, self.size);
        self.widest = 0.0;
    }

    pub fn family(&self) -> &str {
        &self.family
    }

    /// The font that was chosen, if it is not the usual one.
    pub fn font(&self) -> Option<&str> {
        Some(self.family.as_str()).filter(|f| *f != self.usual)
    }

    pub fn row(&self) -> f32 {
        self.row
    }

    pub fn forget(&mut self) {
        self.key = (0, 0, 0);
    }

    /// Forgets what was laid out when it is of something else.
    fn ready(&mut self, d: &Doc) {
        let key = (d.id, d.edits, self.area.w.to_bits());
        if key != self.key {
            if self.key.0 != d.id {
                self.widest = 0.0;
            }
            self.key = key;
            self.cache.clear();
        }
        if self.cache.len() > 600 {
            self.cache.clear();
        }
    }

    /// The stretch a place is in.
    fn seg(&mut self, r: &Renderer, t: &Text, at: usize) -> Option<Rc<Seg>> {
        if let Some(s) = self.cache.get(&at) {
            return Some(s.clone());
        }
        let line = t.line_of(at);
        let (ls, le) = (t.line_start(line), t.line_end(line));
        let mut k = (at.min(le) - ls).min((le - ls).saturating_sub(1)) / STRETCH;
        // A stretch starts a little sooner when that would be in the middle of a character.
        let next = ls + (k + 1) * STRETCH;
        if next < le && t.floor(next) <= at {
            k += 1;
        }
        let start = if k == 0 {
            ls
        } else {
            t.floor(ls + k * STRETCH)
        };
        if start != at
            && let Some(s) = self.cache.get(&start)
        {
            return Some(s.clone());
        }
        let cut = ls + (k + 1) * STRETCH;
        let end = if cut >= le { le } else { t.floor(cut) };
        let last = end == le;
        let next = if !last {
            Some(end)
        } else if line + 1 < t.lines() {
            Some(t.line_start(line + 1))
        } else {
            None
        };
        let s = t.slice(start..end);
        let width = self.wrap.then_some(self.area.w);
        let layout = r.layout(&utf16(&s), &self.style, width).ok()?;
        let (w, h) = layout.size();
        let seg = Rc::new(Seg {
            line,
            first: start == ls,
            last,
            start,
            end,
            next,
            s,
            layout,
            h: h.max(self.row),
            w,
        });
        self.cache.insert(start, seg.clone());
        Some(seg)
    }

    fn prev(&mut self, r: &Renderer, t: &Text, s: &Seg) -> Option<Rc<Seg>> {
        if s.start == 0 {
            return None;
        }
        let at = if s.first {
            t.line_end(s.line - 1)
        } else {
            s.start - 1
        };
        self.seg(r, t, at)
    }

    /// Puts the top of the window on a stretch that is there, and not past the end.
    fn settle(&mut self, r: &Renderer, d: &mut Doc) {
        self.ready(d);
        let Some(mut s) = self.seg(r, &d.text, d.top) else {
            return;
        };
        loop {
            if d.dy < 0.0 {
                match self.prev(r, &d.text, &s) {
                    Some(p) => {
                        d.dy += p.h;
                        s = p;
                    }
                    None => {
                        d.dy = 0.0;
                        break;
                    }
                }
            } else if d.dy >= s.h {
                let next = s.next.and_then(|n| self.seg(r, &d.text, n));
                match next {
                    Some(n) => {
                        d.dy -= s.h;
                        s = n;
                    }
                    None => {
                        d.dy = s.h;
                        break;
                    }
                }
            } else {
                break;
            }
        }
        // Not past the end, when there is something above to fill the window with.
        let (mut h, mut at) = (s.h - d.dy, s.clone());
        while h < self.area.h {
            match at.next.and_then(|n| self.seg(r, &d.text, n)) {
                Some(n) => {
                    h += n.h;
                    at = n;
                }
                None => break,
            }
        }
        let mut gap = self.area.h - h;
        if gap > 0.5 {
            d.dy -= gap;
            while d.dy < 0.0 {
                match self.prev(r, &d.text, &s) {
                    Some(p) => {
                        d.dy += p.h;
                        s = p;
                    }
                    None => {
                        gap = 0.0;
                        d.dy = gap;
                    }
                }
            }
        }
        d.top = s.start;
        if self.wrap {
            d.dx = 0.0;
        }
    }

    /// Scrolls down by DIPs.
    pub fn scroll(&mut self, r: &Renderer, d: &mut Doc, by: f32) {
        d.dy += by;
        self.settle(r, d);
    }

    /// Scrolls so that a part (of 1) of the text is above the window.
    pub fn scroll_to(&mut self, r: &Renderer, d: &mut Doc, part: f32) {
        self.ready(d);
        let room = (1.0 - self.shown).max(0.0);
        let units = part.clamp(0.0, 1.0) * room * d.text.lines() as f32;
        let line = units as usize;
        let (ls, le) = (d.text.line_start(line), d.text.line_end(line));
        let into = (units - line as f32) * (le - ls) as f32;
        let at = d.text.floor(ls + into as usize);
        if let Some(s) = self.seg(r, &d.text, at) {
            d.top = s.start;
            let frac = if le > ls {
                (at - s.start) as f32 / (s.end - s.start).max(1) as f32
            } else {
                units - line as f32
            };
            d.dy = frac * s.h;
        }
        self.settle(r, d);
    }

    /// Scrolls no further than it takes to show the caret.
    pub fn reveal(&mut self, r: &Renderer, d: &mut Doc) {
        self.settle(r, d);
        let Some(s) = self.seg(r, &d.text, d.caret) else {
            return;
        };
        let c = s.caret(d.caret);
        // Down from the top of the window to the caret.
        let mut y = None;
        if s.start >= d.top {
            let mut h = -d.dy;
            let mut at = self.seg(r, &d.text, d.top);
            while let Some(q) = at {
                if q.start == s.start {
                    y = Some(h + c.y);
                    break;
                }
                h += q.h;
                if h > self.area.h {
                    break;
                }
                at = q.next.and_then(|n| self.seg(r, &d.text, n));
            }
        }
        let above = s.start < d.top || y.is_some_and(|y| y < 0.0);
        let below = !above && y.is_none_or(|y| y + self.row > self.area.h);
        // From far away: to the middle, where one sees what is around it.
        let far = y.is_none();
        if above || below {
            d.top = s.start;
            d.dy = match (far, above) {
                (true, _) => c.y - (self.area.h - self.row) / 2.0,
                (_, true) => c.y,
                _ => c.y + self.row - self.area.h,
            };
            self.settle(r, d);
        }
        if !self.wrap {
            let margin = (6.0 * self.char_w).min(self.area.w / 4.0);
            if c.x < d.dx + margin {
                d.dx = (c.x - margin).max(0.0);
            } else if c.x + margin > d.dx + self.area.w {
                d.dx = c.x + margin - self.area.w;
            }
        }
    }

    /// The place at a point of the window.
    pub fn at(&mut self, r: &Renderer, d: &mut Doc, x: f32, y: f32) -> usize {
        self.settle(r, d);
        let (x, y) = (x - self.area.x + d.dx, y - self.area.y);
        let mut h = -d.dy;
        let Some(mut s) = self.seg(r, &d.text, d.top) else {
            return 0;
        };
        while y >= h + s.h {
            h += s.h;
            match s.next.and_then(|n| self.seg(r, &d.text, n)) {
                Some(n) => s = n,
                None => return s.at(x, s.h - 1.0),
            }
        }
        s.at(x, y - h)
    }

    /// The place rows below another (or above); what is at the same distance from the left.
    pub fn down(&mut self, r: &Renderer, d: &mut Doc, at: usize, rows: i32) -> usize {
        self.ready(d);
        let Some(mut s) = self.seg(r, &d.text, at) else {
            return at;
        };
        let c = s.caret(at);
        let x = *d.goal.get_or_insert(c.x);
        let mut y = c.y + rows as f32 * self.row + self.row / 2.0;
        while y < 0.0 {
            match self.prev(r, &d.text, &s) {
                Some(p) => {
                    y += p.h;
                    s = p;
                }
                None => return 0,
            }
        }
        while y >= s.h {
            match s.next.and_then(|n| self.seg(r, &d.text, n)) {
                Some(n) => {
                    y -= s.h;
                    s = n;
                }
                None => return d.text.len(),
            }
        }
        s.at(x, y)
    }

    /// Where the row of a place starts and ends.
    pub fn row_ends(&mut self, r: &Renderer, d: &Doc, at: usize) -> (usize, usize) {
        self.ready(d);
        let Some(s) = self.seg(r, &d.text, at) else {
            return (at, at);
        };
        let y = s.caret(at).y + self.row / 2.0;
        let (start, mut end) = (s.at(-10.0, y), s.at(1.0e7, y));
        if end < s.end && end > start {
            // The end of a wrapped row is the start of the next: stay before its last
            // character, a space mostly.
            end = self.left(r, d, end);
        }
        (start, end)
    }

    /// The place one character to the left.
    pub fn left(&mut self, r: &Renderer, d: &Doc, at: usize) -> usize {
        self.ready(d);
        let line = d.text.line_of(at);
        if at == d.text.line_start(line) {
            return if line == 0 {
                0
            } else {
                d.text.line_end(line - 1)
            };
        }
        let prev = d.text.floor(at - 1);
        self.cluster(r, d, prev).0
    }

    pub fn right(&mut self, r: &Renderer, d: &Doc, at: usize) -> usize {
        self.ready(d);
        let line = d.text.line_of(at);
        if at >= d.text.line_end(line) {
            return d.text.line_start(line + 1).max(at);
        }
        self.cluster(r, d, at).1.max(at + 1)
    }

    /// The whole character (with its accents, or the whole emoji) at a place.
    fn cluster(&mut self, r: &Renderer, d: &Doc, at: usize) -> (usize, usize) {
        let Some(s) = self.seg(r, &d.text, at) else {
            return (at, at);
        };
        let (a, b) = s.layout.cluster(to_unit(&s.s, at - s.start));
        (
            s.start + to_byte(&s.s, a),
            (s.start + to_byte(&s.s, b)).max(d.text.floor(at)),
        )
    }

    /// Where the caret is in the window, if it can be seen.
    pub fn caret_rect(&mut self, r: &Renderer, d: &mut Doc) -> Option<Rect> {
        self.settle(r, d);
        let target = self.seg(r, &d.text, d.caret)?;
        let mut y = self.area.y - d.dy;
        let mut s = self.seg(r, &d.text, d.top)?;
        while y < self.area.bottom() {
            if s.start == target.start {
                let c = s.caret(d.caret);
                return Some(Rect::new(self.area.x + c.x - d.dx, y + c.y, c.w, self.row));
            }
            y += s.h;
            s = self.seg(r, &d.text, s.next?)?;
        }
        None
    }

    /// Rows a page is.
    pub fn page(&self) -> i32 {
        ((self.area.h / self.row) as i32 - 1).max(1)
    }

    /// Where a stretch is in the whole, in lines and parts of one.
    fn units(t: &Text, s: &Seg, part: f32) -> f32 {
        let (ls, le) = (t.line_start(s.line), t.line_end(s.line));
        let len = (le - ls).max(1) as f32;
        let own = if s.end > s.start {
            (s.end - s.start) as f32
        } else {
            len
        };
        s.line as f32 + ((s.start - ls) as f32 + own * part) / len
    }

    /// Draws the document into `frame` and notes where its text is. With `spell`, words that
    /// are wrong are underlined, but not the one being typed.
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_, '_>,
        d: &mut Doc,
        frame: Rect,
        caret: bool,
        marks: Option<&Finder>,
        mut spell: Option<(&mut Speller, bool)>,
    ) {
        let digits = d.text.lines().to_string().len().max(2) as f32;
        let gutter = if self.numbers {
            (digits * self.char_w * 0.86 + 30.0).ceil()
        } else {
            16.0
        };
        self.area = Rect::new(
            frame.x + gutter,
            frame.y + 8.0,
            (frame.w - gutter - 18.0).max(40.0),
            (frame.h - 12.0).max(self.row),
        );
        let r = ui.r;
        self.settle(r, d);
        let area = self.area;
        let sel = d.selection();
        let lines = d.text.lines() as f32;
        let own_line = d.text.line_of(d.caret);
        let mut top = 0.0;
        let mut bottom = lines;
        ui.clip(Rect::new(frame.x, frame.y, frame.w, frame.h), |ui| {
            let mut y = area.y - d.dy;
            let mut s = self.seg(r, &d.text, d.top);
            let mut first = true;
            while let Some(q) = s {
                if first {
                    top = Self::units(&d.text, &q, d.dy / q.h);
                    first = false;
                }
                self.widest = self.widest.max(q.w);
                if self.numbers && q.first {
                    let at = Rect::new(frame.x, y, gutter - 16.0, self.row);
                    let color = if q.line == own_line { MUTED } else { FAINT };
                    let n = utf16(&(q.line + 1).to_string());
                    ui.c.text(&n, &self.number, at, color);
                }
                let x = area.x - d.dx;
                let text = Rect::new(area.x - 2.0, frame.y, area.w + 18.0, frame.h);
                ui.clip(text, |ui| {
                    for m in marks.iter().flat_map(|f| f.all(&q.s)) {
                        let (a, b) = (to_unit(&q.s, m.start), to_unit(&q.s, m.end));
                        for k in q.layout.range(a, b) {
                            let at = Rect::new(x + k.x, y + k.y, k.w, k.h);
                            ui.c.fill_round_rect(at, 3.0, AMBER.with_alpha(0.35));
                        }
                    }
                    if sel.start < sel.end && sel.start <= q.end && sel.end >= q.start {
                        let a = to_unit(&q.s, sel.start.max(q.start) - q.start);
                        let b = to_unit(&q.s, sel.end.min(q.end) - q.start);
                        let color = ACCENT.with_alpha(0.42);
                        for k in q.layout.range(a, b) {
                            ui.c.fill_rect(Rect::new(x + k.x, y + k.y, k.w, k.h), color);
                        }
                        // The line break too.
                        if q.last && sel.end > q.end && sel.start <= q.end {
                            let k = q.caret(q.end);
                            let w = (0.6 * self.char_w).max(4.0);
                            ui.c.fill_rect(Rect::new(x + k.x, y + k.y, w, self.row), color);
                        }
                    }
                    ui.c.text_layout(&q.layout, x, y, TEXT);
                    if let Some((s, typing)) = &mut spell {
                        for m in s.wrong(&q.s) {
                            // Not the word that is just being typed.
                            let (a, b) = (q.start + m.start, q.start + m.end);
                            if *typing && (a..=b).contains(&d.caret) {
                                continue;
                            }
                            let (a, b) = (to_unit(&q.s, m.start), to_unit(&q.s, m.end));
                            for k in q.layout.range(a, b) {
                                squiggle(ui, x + k.x, y + k.bottom() - 2.5, k.w);
                            }
                        }
                    }
                    if caret && d.caret >= q.start && d.caret <= q.end && {
                        // Where two stretches of a line meet, it is the second's.
                        d.caret < q.end || q.last
                    } {
                        let k = q.caret(d.caret);
                        let at = Rect::new((x + k.x).round(), y + k.y + 1.0, 1.5, self.row - 2.0);
                        ui.c.fill_rect(at, ACCENT);
                    }
                });
                y += q.h;
                if y >= area.bottom() {
                    let part = 1.0 - (y - area.bottom()) / q.h;
                    bottom = Self::units(&d.text, &q, part);
                    break;
                }
                s = q.next.and_then(|n| self.seg(r, &d.text, n));
            }
        });
        self.shown = ((bottom - top) / lines).clamp(0.0, 1.0);
        if y_fits(top, bottom, lines) {
            self.shown = 1.0;
        }
        let room = lines - (bottom - top);
        self.position = if room > 0.0 { top / room } else { 0.0 };
    }
}

/// The line under a word that is wrong.
fn squiggle(ui: &mut Ui<'_, '_>, x: f32, y: f32, w: f32) {
    let n = (w / 2.0).round().max(2.0) as usize;
    let points: Vec<(f32, f32)> = (0..=n)
        .map(|i| {
            let up = if i % 2 == 0 { 0.0 } else { 2.0 };
            (x + w * i as f32 / n as f32, y - up)
        })
        .collect();
    ui.c.polyline(&points, RED, 1.0);
}

/// Everything there is can be seen.
fn y_fits(top: f32, bottom: f32, lines: f32) -> bool {
    top <= 0.0 && bottom >= lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(s: &str, w: f32, wrap: bool) -> (Renderer, View, Doc) {
        // As long as its thread.
        std::mem::forget(crow_win32::com::init_sta());
        let r = Renderer::new().unwrap();
        let mut v = View::new(&r).unwrap();
        v.area = Rect::new(0.0, 0.0, w, 200.0);
        v.wrap = wrap;
        let mut d = Doc::new(1);
        d.text = Text::from(s);
        (r, v, d)
    }

    #[test]
    fn left_and_right() {
        let (r, mut v, d) = set("aé\r\n👨‍👩‍👧b", 800.0, true);
        let mut at = 0;
        let mut seen = vec![0];
        while at < d.text.len() {
            at = v.right(&r, &d, at);
            seen.push(at);
        }
        // "a", "é", the line break, the family of three, "b".
        let end = d.text.len();
        assert_eq!(seen, [0, 1, 3, 5, end - 1, end]);
        for w in seen.windows(2).rev() {
            assert_eq!(v.left(&r, &d, w[1]), w[0]);
        }
        assert_eq!(v.left(&r, &d, 0), 0);
        assert_eq!(v.right(&r, &d, end), end);
    }

    #[test]
    fn up_and_down() {
        let (r, mut v, mut d) = set("hello there\nhi\nhello again", 800.0, false);
        let at = v.down(&r, &mut d, 8, 1);
        assert_eq!(at, 14); // the end of "hi"
        // The column is remembered.
        assert_eq!(v.down(&r, &mut d, at, 1), 23);
        assert_eq!(v.down(&r, &mut d, 23, -2), 8);
        assert_eq!(v.down(&r, &mut d, 3, -1), 0);
        assert_eq!(v.down(&r, &mut d, 20, 1), d.text.len());
    }

    #[test]
    fn wrapped_rows() {
        let s = "word ".repeat(100);
        let (r, mut v, mut d) = set(&s, 200.0, true);
        let next = v.down(&r, &mut d, 0, 1);
        assert!(next > 5 && next < 60, "{next}");
        let (a, b) = v.row_ends(&r, &d, next + 2);
        assert_eq!(a, next);
        assert!(b > a && b < v.down(&r, &mut d, next, 1) + next);
    }

    /// A line of megabytes is laid out in stretches, and can be walked through.
    #[test]
    fn one_enormous_line() {
        let s = "0123456789".repeat(300_000);
        let (r, mut v, mut d) = set(&s, 400.0, true);
        d.caret = d.text.len();
        v.reveal(&r, &mut d);
        assert!(d.top > d.text.len() - 3 * STRETCH);
        let at = v.right(&r, &d, STRETCH);
        assert_eq!(at, STRETCH + 1);
        assert_eq!(v.left(&r, &d, STRETCH), STRETCH - 1);
        v.scroll_to(&r, &mut d, 0.5);
        v.scroll(&r, &mut d, -1.0e6);
        assert!(v.cache.len() <= 700);
        v.scroll(&r, &mut d, -1.0e9);
        assert_eq!((d.top, d.dy), (0, 0.0));
    }

    /// The same where the stretches would begin in the middle of a character.
    #[test]
    fn one_long_line_of_wide_characters() {
        for s in ["中".repeat(9_000), format!("a{}", "é😀".repeat(5_000))] {
            let (r, mut v, mut d) = set(&s, 400.0, true);
            // Down from stretch to stretch, and back.
            let (mut at, mut all, mut starts) = (Some(0), String::new(), Vec::new());
            while let Some(a) = at {
                let q = v.seg(&r, &d.text, a).unwrap();
                assert_eq!(q.start, all.len());
                all.push_str(&q.s);
                starts.push(q.start);
                at = q.next;
            }
            assert_eq!(all, s);
            let mut q = v.seg(&r, &d.text, s.len()).unwrap();
            for &start in starts.iter().rev() {
                assert_eq!(q.start, start);
                v.cache.clear();
                match v.prev(&r, &d.text, &q) {
                    Some(p) => q = p,
                    None => assert_eq!(start, 0),
                }
            }
            d.caret = s.len();
            v.reveal(&r, &mut d);
            v.scroll(&r, &mut d, -1.0e9);
            assert_eq!(d.top, 0);
        }
    }

    #[test]
    fn scrolls_no_further_than_the_end() {
        let s = "x\n".repeat(1000);
        let (r, mut v, mut d) = set(&s, 400.0, true);
        v.scroll(&r, &mut d, 1.0e9);
        let rows = (1001 - d.text.line_of(d.top)) as f32;
        assert!((rows * v.row - d.dy - 200.0).abs() < 1.0);
        v.scroll(&r, &mut d, -1.0e9);
        assert_eq!((d.top, d.dy), (0, 0.0));
        d.caret = d.text.line_start(500);
        v.reveal(&r, &mut d);
        let top = d.text.line_of(d.top);
        assert!((490..500).contains(&top), "{top}");
    }
}
