//! A note as it is seen: the sheet of paper, what is written on it, the strip with its
//! buttons, and the questions it asks. Places are DIPs from its top left.

use crow_render::{Canvas, Color, Rect};

use crate::edit::Edit;
use crate::paper::{PAPERS, Paper, Pixels};
use crate::store::{MAX, MIN, Note, TEXT_SIZES};
use crate::text::{Kit, Laid};
use crate::when;

/// The strip on top, by which a note is dragged.
pub const STRIP: f32 = 26.0;
const PAD: f32 = 11.0;
/// The question at the bottom.
const BAR: f32 = 66.0;
/// What is left of a note that was thrown away, for a moment.
const GONE: (f32, f32) = (208.0, 42.0);

/// A part of a note that can be clicked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// The plus.
    Another,
    /// The cross.
    Away,
    Yes,
    No,
    Undo,
    /// The scroll bar.
    Scroll,
    /// The box of a paragraph.
    Tick(usize),
}

/// What a note asks or says.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum Bar {
    #[default]
    None,
    /// Delete it?
    Delete,
    /// When to remind: what was typed, and whether it is all marked.
    Time(String, bool),
    /// It reminds.
    Reminder,
    /// It was deleted.
    Gone,
}

/// How it looks right now.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Look {
    /// The mouse is over it.
    pub over: bool,
    /// What of it the mouse is on.
    pub hot: Option<Part>,
    /// It has the keyboard.
    pub focus: bool,
    /// The caret shows (it blinks).
    pub caret: bool,
    /// What is selected shows, also without the keyboard (its menu is open).
    pub marked: bool,
    /// The last change could not be saved.
    pub failed: bool,
}

pub struct Sheet {
    pub note: Note,
    pub edit: Edit,
    pub bar: Bar,
    laid: Laid,
    scroll: f32,
}

impl Sheet {
    pub fn new(kit: &Kit, note: Note) -> Self {
        let edit = note.edit();
        let mut s = Self {
            edit,
            note,
            bar: Bar::None,
            laid: Laid::default(),
            scroll: 0.0,
        };
        s.lay(kit, false);
        s
    }

    pub fn size(&self) -> (f32, f32) {
        if self.bar == Bar::Gone {
            GONE
        } else {
            self.note.size
        }
    }

    pub fn paper(&self) -> &'static Paper {
        &PAPERS[self.note.color]
    }

    pub fn text_rect(&self) -> Rect {
        let (w, h) = self.note.size;
        let bottom = match self.bar {
            Bar::None | Bar::Gone => 10.0,
            _ => BAR + 2.0,
        };
        let top = STRIP + 6.0;
        Rect::new(PAD, top, w - 2.0 * PAD, (h - top - bottom).max(12.0))
    }

    /// Lays the text out; `follow` keeps the caret in view.
    pub fn lay(&mut self, kit: &Kit, follow: bool) {
        let font = self.note.font.as_deref().unwrap_or(kit.font());
        let area = self.text_rect();
        self.laid = Laid::new(
            kit,
            &self.edit,
            font,
            self.note.text_size,
            area.w,
            &self.laid,
        );
        if follow {
            self.show_caret();
        }
        self.scroll_by(0.0);
    }

    /// Scrolls to where the caret is.
    pub fn show_caret(&mut self) {
        let at = self.laid.caret(self.edit.caret());
        let h = self.text_rect().h;
        self.scroll = self.scroll.max(at.bottom() - h).min(at.y.max(0.0));
        self.scroll_by(0.0);
    }

    fn most(&self) -> f32 {
        (self.laid.height() - self.text_rect().h).max(0.0)
    }

    /// Scrolls by DIPs. Whether it moved.
    pub fn scroll_by(&mut self, by: f32) -> bool {
        let to = (self.scroll + by).clamp(0.0, self.most());
        std::mem::replace(&mut self.scroll, to) != to
    }

    /// The scroll bar's thumb, if not all of the text is in view.
    pub fn thumb(&self) -> Option<Rect> {
        let most = self.most();
        if most < 1.0 || self.bar == Bar::Gone {
            return None;
        }
        let a = self.text_rect();
        let h = (a.h * a.h / self.laid.height()).max(22.0).min(a.h);
        let y = a.y + (a.h - h) * self.scroll / most;
        Some(Rect::new(self.note.size.0 - 8.0, y, 5.0, h))
    }

    /// Scrolls so that the thumb's top is at `y`.
    pub fn drag_thumb(&mut self, y: f32) -> bool {
        let (Some(t), a) = (self.thumb(), self.text_rect()) else {
            return false;
        };
        let to = (y - a.y) / (a.h - t.h).max(1.0) * self.most();
        self.scroll_by(to - self.scroll)
    }

    /// From a place on the note to one in the text.
    fn inward(&self, x: f32, y: f32) -> (f32, f32) {
        let a = self.text_rect();
        (x - a.x, y - a.y + self.scroll)
    }

    /// The unit at a place.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let (x, y) = self.inward(x, y);
        self.laid.at(x, y)
    }

    /// Where the caret is.
    pub fn caret(&self) -> Rect {
        let a = self.text_rect();
        let r = self.laid.caret(self.edit.caret());
        r.offset(a.x, a.y - self.scroll)
    }

    /// The web address at a place.
    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        if !self.text_rect().contains(x, y) {
            return None;
        }
        let (x, y) = self.inward(x, y);
        let (a, b) = self.laid.link_at(x, y)?;
        Some(String::from_utf16_lossy(&self.edit.units()[a..b]))
    }

    /// The unit some lines up or down from the caret, `column` DIPs across; and that column,
    /// if there was none.
    pub fn lines_away(&self, lines: f32, column: Option<f32>) -> (usize, f32) {
        let at = self.laid.caret(self.edit.caret());
        let x = column.unwrap_or(at.x);
        let y = at.y + at.h * (0.5 + lines);
        let to = if y < 0.0 {
            0
        } else if y > self.laid.height() {
            self.edit.units().len()
        } else {
            self.laid.at(x, y)
        };
        (to, x)
    }

    /// Where the line the caret is on begins and ends.
    pub fn line_ends(&self) -> (usize, usize) {
        self.laid.ends(self.edit.caret())
    }

    /// How many lines are in view.
    pub fn page(&self) -> f32 {
        let line = self.laid.caret(self.edit.caret()).h.max(8.0);
        (self.text_rect().h / line - 1.0).max(1.0)
    }

    pub fn resize(&mut self, kit: &Kit, (w, h): (f32, f32)) {
        self.note.size = (w.clamp(MIN.0, MAX.0), h.clamp(MIN.1, MAX.1));
        self.lay(kit, false);
    }

    pub fn set_text_size(&mut self, kit: &Kit, size: f32) {
        self.note.text_size = size.clamp(TEXT_SIZES.0, TEXT_SIZES.1);
        self.lay(kit, true);
    }

    pub fn set_bar(&mut self, kit: &Kit, bar: Bar) {
        self.bar = bar;
        self.lay(kit, true);
    }

    fn buttons(&self) -> [(Part, Rect); 2] {
        let w = self.note.size.0;
        [
            (Part::Another, Rect::new(2.0, 1.0, 26.0, STRIP - 2.0)),
            (Part::Away, Rect::new(w - 28.0, 1.0, 26.0, STRIP - 2.0)),
        ]
    }

    /// The question's buttons.
    fn answers(&self) -> Vec<(Part, &'static str, Rect)> {
        let (w, h) = self.size();
        let y = h - 34.0;
        let each = ((w - 2.0 * PAD - 8.0) / 2.0).min(104.0);
        let first = Rect::new(PAD, y, each, 26.0);
        let second = Rect::new(PAD + each + 8.0, y, each, 26.0);
        match self.bar {
            Bar::None => Vec::new(),
            Bar::Delete => vec![(Part::Yes, "Delete", first), (Part::No, "Keep", second)],
            Bar::Time(..) => vec![(Part::Yes, "Remind me", second)],
            Bar::Reminder => vec![(Part::Yes, "Done", first), (Part::No, "In 10 min", second)],
            Bar::Gone => vec![(Part::Undo, "Undo", Rect::new(w - 74.0, 8.0, 66.0, h - 16.0))],
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Part> {
        let on = self.answers().into_iter().find(|a| a.2.contains(x, y));
        if let Some((p, ..)) = on {
            return Some(p);
        }
        if self.bar == Bar::Gone {
            return None;
        }
        let on = self.buttons().into_iter().find(|b| b.1.contains(x, y));
        if let Some((p, _)) = on {
            return Some(p);
        }
        if let Some(t) = self.thumb()
            && t.inset(-3.0, 0.0).contains(x, y)
        {
            return Some(Part::Scroll);
        }
        if !self.text_rect().inset(-4.0, 0.0).contains(x, y) {
            return None;
        }
        let (x, y) = self.inward(x, y);
        self.laid.tick_at(x, y).map(Part::Tick)
    }

    /// Whether a place is the strip's.
    pub fn on_strip(&self, y: f32) -> bool {
        y < STRIP || self.bar == Bar::Gone
    }

    fn plate(&self, c: &mut Canvas<'_>, kit: &Kit, label: &str, r: Rect, hot: bool, red: bool) {
        let ink = self.paper().ink();
        let (back, color) = if red {
            (
                Color::rgba(196, 43, 28, if hot { 1.0 } else { 0.88 }),
                Color::rgba(255, 255, 255, 1.0),
            )
        } else {
            (
                ink.with_alpha(if hot { 0.18 } else { 0.10 }),
                ink.with_alpha(0.9),
            )
        };
        c.fill_round_rect(r, 5.0, back);
        kit.button(c, label, 12.0, r, color);
    }

    pub fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look, px: Pixels) {
        let p = self.paper();
        let ink = p.ink();
        let (w, h) = self.size();
        let (w, h) = (px.at(w), px.at(h));
        let whole = Rect::new(0.0, 0.0, w, h);
        if self.bar == Bar::Gone {
            p.sheet(c, whole, 0.0, false, px);
            let r = Rect::new(PAD + 2.0, 0.0, w - 90.0, h);
            kit.label(c, "Note deleted", 12.5, r, ink.with_alpha(0.8));
            for (part, label, r) in self.answers() {
                self.plate(c, kit, label, r, look.hot == Some(part), false);
            }
            return;
        }
        let active = look.over || look.focus;
        p.sheet(c, whole, STRIP, active, px);
        if active {
            let [(_, plus), (_, cross)] = self.buttons();
            p.plus(c, plus, look.hot == Some(Part::Another), px);
            p.cross(c, cross, look.hot == Some(Part::Away), px);
        }
        self.draw_strip(c, kit, look, w);

        let area = self.text_rect();
        let top = area.y - self.scroll;
        let clip = Rect::new(area.x - 3.0, area.y, area.w + 6.0, area.h);
        c.clip(clip, |c| {
            let (from, to) = self.edit.selection();
            if from < to && (look.focus || look.marked) {
                for r in self.laid.range(from, to) {
                    let r = r.offset(area.x, top);
                    let (x, y) = (px.at(r.x), px.at(r.y));
                    let (r, b) = (px.at(r.right()), px.at(r.bottom()));
                    c.fill_rect(Rect::new(x, y, r - x, b - y), p.marked());
                }
            }
            let ticked = match look.hot {
                Some(Part::Tick(i)) => Some(i),
                _ => None,
            };
            let seen = (area.y, area.bottom());
            self.laid.draw(c, p, (area.x, top), seen, ticked, px);
            if look.focus && look.caret && from == to && matches!(self.bar, Bar::None) {
                c.fill_rect(self.caret_rect(px), ink);
            }
        });

        if look.over
            && let Some(t) = self.thumb()
        {
            let hot = look.hot == Some(Part::Scroll);
            let t = if hot { t } else { t.inset(1.0, 0.0) };
            let a = if hot { 0.42 } else { 0.26 };
            c.fill_round_rect(t, t.w / 2.0, ink.with_alpha(a));
        }
        if self.bar != Bar::None {
            self.draw_bar(c, kit, look, whole, px);
        } else if active {
            p.grip(c, whole, px);
        }
    }

    /// The caret, as it is drawn.
    pub fn caret_rect(&self, px: Pixels) -> Rect {
        let r = self.caret();
        let wide = px.len(1.2);
        Rect::new(px.at(r.x), px.at(r.y + 1.0), wide, px.at(r.h - 2.0))
    }

    /// What the strip says: when it reminds, or that it is not saved.
    fn draw_strip(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look, w: f32) {
        let ink = self.paper().ink();
        let (glyph, words, color) = if look.failed {
            let red = if self.paper().dark {
                Color::rgba(255, 130, 120, 1.0)
            } else {
                Color::rgba(180, 20, 10, 1.0)
            };
            ('\u{E783}', "Not saved".to_string(), red)
        } else if let Some(t) = self.note.remind {
            ('\u{EA8F}', when::words(t), ink.with_alpha(0.55))
        } else {
            return;
        };
        let wide = kit.width(&words, 11.0);
        let x = ((w - wide - 18.0) / 2.0).max(30.0);
        kit.glyph(c, glyph, 11.0, Rect::new(x, 0.0, 14.0, STRIP), color);
        let room = Rect::new(x + 18.0, 0.0, (w - 28.0 - x - 18.0).max(0.0), STRIP);
        kit.label(c, &words, 11.0, room, color);
    }

    fn draw_bar(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look, whole: Rect, px: Pixels) {
        let p = self.paper();
        let ink = p.ink();
        let y = px.at(whole.h - BAR);
        c.fill_rect(Rect::new(0.0, y, whole.w, whole.h - y), p.band());
        let hair = px.len(1.0);
        c.fill_rect(Rect::new(0.0, y, whole.w, hair), ink.with_alpha(0.12));
        let label = match &self.bar {
            Bar::Delete => "Delete this note?",
            Bar::Time(..) => "Remind me at",
            Bar::Reminder => "You wanted to be reminded.",
            Bar::None | Bar::Gone => "",
        };
        let r = Rect::new(PAD, y + 5.0, whole.w - 2.0 * PAD, 24.0);
        kit.label(c, label, 12.5, r, ink.with_alpha(0.85));
        if let Bar::Time(typed, all) = &self.bar {
            let next = self.answers()[0].2;
            let r = Rect::new(PAD, next.y, next.x - 8.0 - PAD, next.h);
            c.fill_round_rect(r, 5.0, ink.with_alpha(0.06));
            let edge = r.inset(hair / 2.0, hair / 2.0);
            c.stroke_round_rect(edge, 4.5, ink.with_alpha(0.45), hair);
            let wide = kit.width(typed, 13.0);
            let x = r.x + 8.0;
            if *all {
                let m = Rect::new(x - 1.0, r.y + 5.0, wide + 2.0, r.h - 10.0);
                c.fill_rect(m, p.marked());
            }
            let t = Rect::new(x, r.y, r.w - 12.0, r.h);
            kit.label(c, typed, 13.0, t, ink);
            if look.focus && look.caret && !*all {
                let x = px.at(x + wide + 1.0);
                c.fill_rect(Rect::new(x, r.y + 5.0, hair, r.h - 10.0), ink);
            }
        }
        for (part, label, r) in self.answers() {
            let red = self.bar == Bar::Delete && part == Part::Yes;
            self.plate(c, kit, label, r, look.hot == Some(part), red);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_stays_in_view() {
        let kit = Kit::new().unwrap();
        let mut s = Sheet::new(&kit, Note::new());
        assert!(s.thumb().is_none());
        s.edit.insert(&"line\n".repeat(60));
        s.lay(&kit, true);
        let (a, c) = (s.text_rect(), s.caret());
        assert!(
            c.y >= a.y - 0.5 && c.bottom() <= a.bottom() + 0.5,
            "{c:?} in {a:?}"
        );
        assert!(s.thumb().is_some());
        // Back to the start.
        s.edit.go(0, false);
        s.lay(&kit, true);
        assert!((s.caret().y - a.y).abs() < 0.5);
        // The thumb goes all the way.
        s.drag_thumb(1.0e4);
        assert!((s.scroll - s.most()).abs() < 0.01);
        s.drag_thumb(-1.0e4);
        assert_eq!(s.scroll, 0.0);
        let (to, column) = s.lines_away(1.0, None);
        assert_eq!((to, column), (5, 0.0));
    }

    #[test]
    fn parts_are_where_they_are_drawn() {
        let kit = Kit::new().unwrap();
        let mut s = Sheet::new(&kit, Note::new());
        let (w, h) = s.size();
        assert_eq!(s.hit(10.0, 10.0), Some(Part::Another));
        assert_eq!(s.hit(w - 10.0, 10.0), Some(Part::Away));
        assert_eq!(s.hit(w / 2.0, 10.0), None);
        assert!(s.on_strip(10.0) && !s.on_strip(40.0));
        s.set_bar(&kit, Bar::Delete);
        assert_eq!(s.hit(30.0, h - 20.0), Some(Part::Yes));
        assert_eq!(s.hit(150.0, h - 20.0), Some(Part::No));
        s.set_bar(&kit, Bar::Gone);
        assert_eq!(s.hit(s.size().0 - 30.0, 20.0), Some(Part::Undo));
        assert_eq!(s.hit(10.0, 10.0), None);
    }
}
