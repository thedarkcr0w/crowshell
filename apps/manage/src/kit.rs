//! What the tools are drawn with: text styles, buttons, text fields, the detail pane, a tree
//! list, "click again to confirm", and worker threads.
//!
//! Drawing is also what decides where things are: [`Ui::hit`] notes a place and what a click
//! on it means, and the window looks points up in the notes of the last frame.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_ui::doing::Doing;
use crow_ui::table;
use crow_win32::Win;
use crow_win32::inputprefs::rest_of_double_click;
use crow_win32::msg::{VK_BACK, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, WM_APP};

/// Posted to the window when a worker has something for a tool.
pub const READY: u32 = WM_APP + 60;
pub const VK_DELETE: u16 = 0x2E;

/// The parts of the tools that are trees ([`Id::Ctl`]); the next number is their chevrons.
pub const TREES: [u16; 4] = [1, 20, 40, 50];

pub const ROW_H: f32 = 30.0;
pub const PANE_W: f32 = 360.0;
pub const GAP: f32 = 12.0;

/// What a place in the window is, for clicks and hovering.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Nav(usize),
    /// "Open as administrator" in the footer.
    Elevate,
    /// Part `.0` of the tool, number `.1` of its kind.
    Ctl(u16, usize),
    Table(table::Hit),
    /// Copies line `.0` of the detail pane.
    Fact(usize),
}

pub struct Styles {
    pub nav: TextStyle,
    pub glyph: TextStyle,
    pub glyph_small: TextStyle,
    pub glyph_big: TextStyle,
    pub title: TextStyle,
    pub heading: TextStyle,
    pub strong: TextStyle,
    pub body: TextStyle,
    pub body_r: TextStyle,
    pub body_c: TextStyle,
    pub small: TextStyle,
    pub small_r: TextStyle,
    pub small_c: TextStyle,
    pub wrap: TextStyle,
    pub wrap_small: TextStyle,
    pub button: TextStyle,
    pub big: TextStyle,
}

impl Styles {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            nav: r.text_style(FONT, 13.0, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 15.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 9.0, N, Align::Center)?,
            glyph_big: r.text_style(FONT_ICONS, 28.0, N, Align::Center)?,
            title: r.text_style(FONT_DISPLAY, 26.0, S, Align::Leading)?,
            heading: r.text_style(FONT, 15.0, S, Align::Leading)?,
            strong: r.text_style(FONT, 13.0, S, Align::Leading)?,
            body: r.text_style(FONT, 12.5, N, Align::Leading)?,
            body_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            body_c: r.text_style(FONT, 12.5, N, Align::Center)?,
            small: r.text_style(FONT, 11.5, N, Align::Leading)?,
            small_r: r.text_style(FONT, 11.5, N, Align::Trailing)?,
            small_c: r.text_style(FONT, 11.5, N, Align::Center)?,
            wrap: r
                .text_style(FONT, 12.5, N, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            wrap_small: r
                .text_style(FONT, 12.0, N, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            button: r.text_style(FONT, 12.0, S, Align::Center)?,
            big: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
        })
    }
}

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// What the footer says.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Note {
    Info(String),
    Bad(String),
    /// What failed for want of administrator rights; the footer offers them.
    Admin(String),
}

impl Note {
    /// A failure, told as one that administrator rights would mend if it is.
    pub fn failed(what: &str, e: &crow_win32::Error) -> Self {
        if crow_win32::elevation::denied(e) && !crow_win32::elevation::elevated() {
            Note::Admin(format!("{what}: that needs administrator rights."))
        } else if crow_win32::elevation::denied(e) {
            Note::Bad(format!("{what}: Windows does not allow it."))
        } else {
            Note::Bad(format!("{what}: {}", e.message().trim_end()))
        }
    }
}

/// What a tool works with when something happens.
pub struct Cx<'a> {
    pub win: Option<Win>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    /// Where the mouse is (DIPs).
    pub at: (f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
    /// A choice, and whether it is on.
    Toggle(bool),
    /// Cannot be clicked now.
    Off,
}

#[derive(Clone, Debug)]
pub struct Button {
    pub glyph: Option<char>,
    pub label: String,
    pub id: Id,
    pub kind: Kind,
}

pub fn button(glyph: Option<char>, label: impl Into<String>, id: Id, kind: Kind) -> Button {
    Button {
        glyph,
        label: label.into(),
        id,
        kind,
    }
}

pub struct Ui<'a, 'c> {
    pub c: &'a mut Canvas<'c>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    pub hover: Option<Id>,
    pub hits: &'a mut Vec<(Rect, Id)>,
    clip: Option<Rect>,
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0),
    )
}

impl<'a, 'c> Ui<'a, 'c> {
    pub fn new(
        c: &'a mut Canvas<'c>,
        r: &'a Renderer,
        st: &'a Styles,
        hover: Option<Id>,
        hits: &'a mut Vec<(Rect, Id)>,
    ) -> Self {
        Self {
            c,
            r,
            st,
            hover,
            hits,
            clip: None,
        }
    }

    /// Notes that `id` is at `r`; what is noted later lies on top.
    pub fn hit(&mut self, r: Rect, id: Id) {
        let r = self.clip.map_or(r, |c| intersect(c, r));
        if r.w > 0.0 && r.h > 0.0 {
            self.hits.push((r, id));
        }
    }

    pub fn hot(&self, id: Id) -> bool {
        self.hover == Some(id)
    }

    /// Draws with everything clipped to `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Ui<'_, 'c>)) {
        let inner = self.clip.map_or(r, |c| intersect(c, r));
        let Ui {
            c,
            r: rend,
            st,
            hover,
            hits,
            ..
        } = self;
        c.clip(r, |c| {
            f(&mut Ui {
                c,
                r: rend,
                st,
                hover: *hover,
                hits,
                clip: Some(inner),
            })
        });
    }

    pub fn text(&mut self, s: &str, style: &TextStyle, r: Rect, color: Color) {
        self.c.text(&utf16(s), style, r, color);
    }

    pub fn glyph(&mut self, g: char, style: &TextStyle, r: Rect, color: Color) {
        let mut b = [0u16; 2];
        self.c.text(g.encode_utf16(&mut b), style, r, color);
    }

    pub fn width(&self, s: &str, style: &TextStyle) -> f32 {
        self.r.measure(&utf16(s), style)
    }

    /// How wide a button is.
    pub fn button_w(&self, b: &Button) -> f32 {
        let text = if b.label.is_empty() {
            0.0
        } else {
            self.width(&b.label, &self.st.button)
        };
        let glyph = match (b.glyph, b.label.is_empty()) {
            (Some(_), true) => 14.0,
            (Some(_), false) => 22.0,
            (None, _) => 0.0,
        };
        (text + glyph + 24.0).ceil()
    }

    pub fn button(&mut self, r: Rect, b: &Button) {
        let hot = self.hot(b.id) && b.kind != Kind::Off;
        let bg = match (b.kind, hot) {
            (Kind::Primary | Kind::Toggle(true), false) => ACCENT.with_alpha(0.75),
            (Kind::Primary | Kind::Toggle(true), true) => ACCENT,
            (Kind::Danger, false) => RED.with_alpha(0.75),
            (Kind::Danger, true) => RED,
            (Kind::Normal | Kind::Toggle(false), true) => Color::rgba(255, 255, 255, 0.14),
            (Kind::Normal | Kind::Toggle(false), false) => Color::rgba(255, 255, 255, 0.08),
            (Kind::Off, _) => Color::rgba(255, 255, 255, 0.04),
        };
        let color = if b.kind == Kind::Off { FAINT } else { TEXT };
        self.c.fill_round_rect(r, 8.0, bg);
        let label = utf16(&b.label);
        match b.glyph {
            None => self.c.text(&label, &self.st.button, r, color),
            Some(g) if b.label.is_empty() => self.glyph(g, &self.st.glyph, r, color),
            Some(g) => {
                let w = self.r.measure(&label, &self.st.button);
                let x = r.x + (r.w - w - 22.0) / 2.0;
                self.glyph(g, &self.st.glyph, Rect::new(x, r.y, 16.0, r.h), color);
                let at = Rect::new(x + 22.0, r.y, w + 2.0, r.h);
                self.c.text(&label, &self.st.button, at, color);
            }
        }
        if b.kind != Kind::Off {
            self.hit(r, b.id);
        }
    }

    /// Buttons in a row ending at `right`; returns where the row starts.
    pub fn buttons_right(&mut self, right: f32, y: f32, h: f32, list: &[Button]) -> f32 {
        let mut x = right;
        for b in list.iter().rev() {
            let w = self.button_w(b);
            self.button(Rect::new(x - w, y, w, h), b);
            x -= w + 8.0;
        }
        x
    }

    /// Buttons in a row starting at `left`; returns where the row ends.
    pub fn buttons_left(&mut self, left: f32, y: f32, h: f32, list: &[Button]) -> f32 {
        let mut x = left;
        for b in list {
            let w = self.button_w(b);
            self.button(Rect::new(x, y, w, h), b);
            x += w + 8.0;
        }
        x
    }

    /// The bar along a scrolled list.
    pub fn scrollbar(&mut self, area: Rect, scroll: f32, content: f32) {
        if content <= area.h + 1.0 {
            return;
        }
        let h = (area.h * area.h / content).max(28.0);
        let y = area.y + (area.h - h) * (scroll / (content - area.h)).clamp(0.0, 1.0);
        let r = Rect::new(area.right() - 5.0, y, 3.0, h);
        self.c
            .fill_round_rect(r, 1.5, Color::rgba(255, 255, 255, 0.22));
    }

    /// Text in the middle of an empty area.
    pub fn empty(&mut self, area: Rect, text: &str) {
        let st = &self.st.body_c;
        self.c.text(&utf16(text), st, area, MUTED);
    }

    pub fn table(&mut self, t: &mut table::Table, area: Rect) {
        t.hover = match self.hover {
            Some(Id::Table(h)) => Some(h),
            _ => None,
        };
        t.draw(self.c, self.r, area, None, &|_| None);
    }
}

// --- Detail pane ----------------------------------------------------------------------------

/// What is selected, in full.
#[derive(Clone, Default, Debug)]
pub struct Pane {
    pub title: String,
    pub sub: String,
    /// A line that stands out, and its color.
    pub status: Option<(Color, String)>,
    pub facts: Vec<(String, String)>,
    /// Plain text above the facts.
    pub body: String,
    pub buttons: Vec<Button>,
    scroll: f32,
    content: f32,
    area: Rect,
}

impl Pane {
    pub fn new(title: impl Into<String>, sub: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            sub: sub.into(),
            ..Self::default()
        }
    }

    /// Puts everything it says on the clipboard.
    pub fn copy(&self, cx: &Cx<'_>) -> Option<Note> {
        let r = crow_win32::clipboard::set_text(cx.win?, &self.as_text());
        Some(match r {
            Ok(()) => Note::Info("Copied".into()),
            Err(e) => Note::failed("Can't copy", &e),
        })
    }

    /// The pane while nothing is selected.
    pub fn draw_empty(ui: &mut Ui<'_, '_>, area: Rect, hint: &str) {
        ui.c.fill_round_rect(area, 12.0, CARD);
        ui.c.stroke_round_rect(area.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        ui.empty(area, hint);
    }

    /// Shows `p` in place of this one, keeping the scroll when it is the same thing.
    pub fn show(&mut self, mut p: Pane) {
        if self.title == p.title && self.sub == p.sub {
            p.scroll = self.scroll;
        }
        (p.area, p.content) = (self.area, self.content);
        *self = p;
    }

    pub fn fact(&mut self, label: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.trim().is_empty() {
            self.facts.push((label.into(), value));
        }
    }

    pub fn wheel(&mut self, notches: f32, x: f32, y: f32) -> bool {
        if !self.area.contains(x, y) {
            return false;
        }
        let max = (self.content - self.area.h).max(0.0);
        self.scroll =
            (self.scroll - crow_win32::wheel::by(notches, 60.0, self.area.h)).clamp(0.0, max);
        true
    }

    /// Everything it says, for the clipboard.
    pub fn as_text(&self) -> String {
        let mut t = format!("{}\r\n{}\r\n", self.title, self.sub);
        if let Some((_, s)) = &self.status {
            t.push_str(&format!("{s}\r\n"));
        }
        for (l, v) in &self.facts {
            t.push_str(&format!("{l}: {v}\r\n"));
        }
        if !self.body.is_empty() {
            t.push_str(&format!("\r\n{}\r\n", self.body));
        }
        t
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        ui.c.fill_round_rect(area, 12.0, CARD);
        ui.c.stroke_round_rect(area.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let (x, w) = (area.x + 16.0, area.w - 32.0);
        // Buttons at the bottom, two to a row when they fit.
        let mut rows: Vec<Vec<&Button>> = Vec::new();
        for b in &self.buttons {
            let narrow = |b: &Button| ui.button_w(b) <= (w - 8.0) / 2.0;
            match rows.last_mut() {
                Some(r) if r.len() == 1 && narrow(r[0]) && narrow(b) => r.push(b),
                _ => rows.push(vec![b]),
            }
        }
        let mut by = area.bottom() - 16.0 - rows.len() as f32 * 40.0 + 8.0;
        let limit = if rows.is_empty() {
            area.bottom() - 12.0
        } else {
            by - 10.0
        };
        for row in &rows {
            let bw = (w - 8.0 * (row.len() as f32 - 1.0)) / row.len() as f32;
            for (i, b) in row.iter().enumerate() {
                ui.button(Rect::new(x + i as f32 * (bw + 8.0), by, bw, 32.0), b);
            }
            by += 40.0;
        }

        let view = Rect::new(
            area.x,
            area.y + 8.0,
            area.w,
            (limit - area.y - 8.0).max(0.0),
        );
        self.area = view;
        self.scroll = self.scroll.min((self.content - view.h).max(0.0));
        let mut y = view.y + 6.0 - self.scroll;
        let top = y;
        ui.clip(view, |ui| {
            let st = ui.st;
            let heading = &st.heading;
            // The title may wrap: long device and task names.
            let t = utf16(&self.title);
            let lines = (ui.r.measure(&t, heading) / w).ceil().clamp(1.0, 3.0);
            if lines <= 1.0 {
                ui.c.text(&t, heading, Rect::new(x, y, w, 24.0), TEXT);
            } else {
                let style = &st.wrap;
                let h = ui.r.measure_height(&t, style, w).ceil();
                ui.c.text(&t, style, Rect::new(x, y, w, h + 2.0), TEXT);
                y += h - 22.0;
            }
            y += 24.0;
            ui.c.text(
                &utf16(&self.sub),
                &st.small,
                Rect::new(x, y, w, 18.0),
                MUTED,
            );
            y += 28.0;
            let mut para = |ui: &mut Ui<'_, '_>, s: &str, style: &TextStyle, color, gap: f32| {
                let t = utf16(s);
                let h = ui.r.measure_height(&t, style, w).ceil();
                ui.c.text(&t, style, Rect::new(x, y, w, h + 2.0), color);
                let at = Rect::new(x, y, w, h);
                y += h + gap;
                at
            };
            if let Some((color, s)) = &self.status {
                para(ui, s, &st.wrap, *color, 12.0);
            }
            if !self.body.is_empty() {
                let body = para(ui, &self.body, &st.wrap, TEXT, 13.0);
                if !self.facts.is_empty() {
                    let line = Rect::new(x, body.bottom() + 4.0, w, 1.0);
                    ui.c.fill_rect(line, BORDER);
                }
            }
            for (i, (label, value)) in self.facts.iter().enumerate() {
                let a = para(ui, label, &st.wrap_small, FAINT, 1.0);
                let id = Id::Fact(i);
                let color = if ui.hot(id) { ACCENT } else { TEXT };
                let b = para(ui, value, &st.wrap, color, 10.0);
                ui.hit(Rect::new(x, a.y, w, b.bottom() - a.y), id);
            }
        });
        self.content = y - top + 12.0;
        ui.scrollbar(view, self.scroll, self.content);
    }
}

// --- Tree -----------------------------------------------------------------------------------

/// A glyph that is a round dot.
pub const DOT: char = '.';

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub key: String,
    pub depth: u16,
    /// Can be opened, and is.
    pub open: Option<bool>,
    pub glyph: Option<(char, Color)>,
    pub label: String,
    /// At the right end, and its color.
    pub right: String,
    pub right_color: Color,
    pub dim: bool,
}

pub struct Tree {
    pub rows: Vec<TreeRow>,
    pub selected: Option<String>,
    /// Rows are `Id::Ctl(kind, i)`, their chevrons `Id::Ctl(kind + 1, i)`.
    kind: u16,
    scroll: f32,
    area: Rect,
}

impl Tree {
    pub fn new(kind: u16) -> Self {
        Self {
            rows: Vec::new(),
            selected: None,
            kind,
            scroll: 0.0,
            area: Rect::default(),
        }
    }

    fn max_scroll(&self) -> f32 {
        (self.rows.len() as f32 * ROW_H - self.area.h).max(0.0)
    }

    /// The selected row and a place in it, when it is seen whole: where the menu key opens
    /// its menu.
    pub fn menu_place(&self) -> Option<(Id, (f32, f32))> {
        let i = self.selected_at()?;
        let y = self.area.y + i as f32 * ROW_H - self.scroll;
        let whole = y >= self.area.y && y + ROW_H <= self.area.bottom();
        let at = (self.area.x + self.area.w / 2.0, y + ROW_H / 2.0);
        whole.then_some((Id::Ctl(self.kind, i), at))
    }

    pub fn wheel(&mut self, notches: f32, x: f32, y: f32) -> bool {
        if !self.area.contains(x, y) {
            return false;
        }
        let by = crow_win32::wheel::by(notches, ROW_H * 3.0, self.area.h);
        self.scroll = (self.scroll - by).clamp(0.0, self.max_scroll());
        true
    }

    pub fn selected_at(&self) -> Option<usize> {
        let k = self.selected.as_ref()?;
        self.rows.iter().position(|r| &r.key == k)
    }

    /// Scrolls the selected row into view.
    pub fn reveal(&mut self) {
        let Some(i) = self.selected_at() else { return };
        let y = i as f32 * ROW_H;
        if self.area.h <= 0.0 {
            // Not drawn yet: about where it will show.
            self.scroll = (y - 200.0).max(0.0);
        } else if y < self.scroll {
            self.scroll = y;
        } else if y + ROW_H > self.scroll + self.area.h {
            self.scroll = y + ROW_H - self.area.h;
        }
    }

    /// Moves the selection; returns whether it changed.
    pub fn step(&mut self, by: isize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let i = match self.selected_at() {
            Some(i) => (i as isize + by).clamp(0, self.rows.len() as isize - 1) as usize,
            None => 0,
        };
        let key = self.rows[i].key.clone();
        let changed = self.selected.as_ref() != Some(&key);
        self.selected = Some(key);
        self.reveal();
        changed
    }

    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        self.area = area;
        self.scroll = self.scroll.min(self.max_scroll());
        let first = (self.scroll / ROW_H) as usize;
        let count = (area.h / ROW_H) as usize + 2;
        ui.clip(area, |ui| {
            for (i, row) in self.rows.iter().enumerate().skip(first).take(count) {
                let y = area.y + i as f32 * ROW_H - self.scroll;
                let r = Rect::new(area.x, y + 1.0, area.w - 8.0, ROW_H - 2.0);
                let (id, chevron) = (Id::Ctl(self.kind, i), Id::Ctl(self.kind + 1, i));
                if self.selected.as_ref() == Some(&row.key) {
                    ui.c.fill_round_rect(r, 8.0, SELECTED);
                } else if ui.hot(id) || ui.hot(chevron) {
                    ui.c.fill_round_rect(r, 8.0, CARD_HOVER);
                }
                ui.hit(r, id);
                let mut x = r.x + 4.0 + row.depth as f32 * 18.0;
                if let Some(open) = row.open {
                    let g = if open { '\u{E70D}' } else { '\u{E76C}' };
                    let at = Rect::new(x, r.y, 22.0, r.h);
                    let color = if ui.hot(chevron) { TEXT } else { MUTED };
                    ui.glyph(g, &ui.st.glyph_small, at, color);
                    ui.hit(at, chevron);
                }
                x += 24.0;
                if let Some((DOT, color)) = row.glyph {
                    ui.c.fill_ellipse(x + 5.0, r.y + r.h / 2.0, 4.0, 4.0, color);
                    x += 18.0;
                } else if let Some((g, color)) = row.glyph {
                    ui.glyph(g, &ui.st.glyph, Rect::new(x, r.y, 20.0, r.h), color);
                    x += 28.0;
                }
                let mut right = r.right() - 10.0;
                if !row.right.is_empty() {
                    let w = ui.width(&row.right, &ui.st.small).min(r.w * 0.45);
                    let at = Rect::new(right - w - 2.0, r.y, w + 2.0, r.h);
                    ui.text(&row.right, &ui.st.small_r, at, row.right_color);
                    right -= w + 12.0;
                }
                let color = if row.dim { MUTED } else { TEXT };
                let at = Rect::new(x, r.y, (right - x).max(0.0), r.h);
                ui.text(&row.label, &ui.st.body, at, color);
            }
        });
        ui.scrollbar(area, self.scroll, self.rows.len() as f32 * ROW_H);
    }
}

// --- Text field -----------------------------------------------------------------------------

/// What a key did to a field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Typed {
    /// Nothing: the key is not the field's.
    No,
    /// The caret moved.
    Yes,
    Changed,
}

/// A line of text that can be edited. The caret and the selection's other end count
/// characters.
#[derive(Clone, Default, Debug)]
pub struct Field {
    pub text: String,
    caret: usize,
    anchor: usize,
    scroll: f32,
    /// Where its text is, after it was drawn.
    area: Rect,
}

impl Field {
    pub fn with(text: &str) -> Self {
        let mut f = Self::default();
        f.set(text);
        f
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.text.chars().count();
        self.anchor = self.caret;
        self.scroll = 0.0;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.chars().count();
    }

    fn byte(&self, at: usize) -> usize {
        self.text
            .char_indices()
            .nth(at)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    fn replace(&mut self, with: &str) {
        let (a, b) = self.selection();
        let (ba, bb) = (self.byte(a), self.byte(b));
        self.text.replace_range(ba..bb, with);
        self.caret = a + with.chars().count();
        self.anchor = self.caret;
    }

    /// A character that was typed, control characters included.
    pub fn char(&mut self, ch: char, win: Option<Win>) -> Typed {
        match ch {
            '\u{8}' => {
                if self.caret == self.anchor {
                    self.anchor = self.caret.saturating_sub(1);
                }
                self.replace("");
                Typed::Changed
            }
            '\u{7F}' => {
                // Ctrl+Backspace: the word before the caret.
                let before: Vec<char> = self.text.chars().take(self.caret).collect();
                let word = |c: &char| !matches!(c, ' ' | '\\' | '/' | ';');
                let end = before.iter().rposition(word).map_or(0, |i| i + 1);
                let start = before[..end]
                    .iter()
                    .rposition(|c| !word(c))
                    .map_or(0, |i| i + 1);
                self.anchor = start;
                self.replace("");
                Typed::Changed
            }
            '\u{1}' => {
                self.select_all();
                Typed::Yes
            }
            '\u{3}' | '\u{18}' => {
                let (a, b) = self.selection();
                let (a, b) = if a == b {
                    (0, self.text.len())
                } else {
                    (self.byte(a), self.byte(b))
                };
                if let Some(win) = win {
                    let _ = crow_win32::clipboard::set_text(win, &self.text[a..b]);
                }
                if ch == '\u{18}' {
                    if self.caret == self.anchor {
                        self.select_all();
                    }
                    self.replace("");
                    return Typed::Changed;
                }
                Typed::Yes
            }
            '\u{16}' => {
                let t = win.and_then(crow_win32::clipboard::get_text);
                let t: String = t
                    .unwrap_or_default()
                    .trim_end_matches(['\r', '\n'])
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                self.replace(&t);
                Typed::Changed
            }
            c if c.is_control() => Typed::No,
            c => {
                self.replace(c.encode_utf8(&mut [0; 4]));
                Typed::Changed
            }
        }
    }

    pub fn key(&mut self, vk: u16, shift: bool) -> Typed {
        let n = self.text.chars().count();
        let to = match vk {
            k if k == VK_LEFT.0 => {
                if !shift && self.caret != self.anchor {
                    self.selection().0
                } else {
                    self.caret.saturating_sub(1)
                }
            }
            k if k == VK_RIGHT.0 => {
                if !shift && self.caret != self.anchor {
                    self.selection().1
                } else {
                    (self.caret + 1).min(n)
                }
            }
            k if k == VK_HOME.0 => 0,
            k if k == VK_END.0 => n,
            VK_DELETE => {
                if self.caret == self.anchor {
                    self.anchor = (self.caret + 1).min(n);
                }
                self.replace("");
                return Typed::Changed;
            }
            // Arrives as a character.
            k if k == VK_BACK.0 => return Typed::Yes,
            _ => return Typed::No,
        };
        self.caret = to;
        if !shift {
            self.anchor = to;
        }
        Typed::Yes
    }

    /// Puts the caret where it was clicked; a click on the selected end selects everything.
    pub fn click(&mut self, cx: &Cx<'_>) {
        let x = cx.at.0 - self.area.x + self.scroll;
        let mut best = (f32::MAX, 0);
        let mut prefix = String::new();
        let mut chars = self.text.chars();
        let mut i = 0;
        loop {
            let w = cx.r.measure(&utf16(&prefix), &cx.st.body);
            let d = (w - x).abs();
            if d < best.0 {
                best = (d, i);
            } else if w > x {
                break;
            }
            match chars.next() {
                Some(c) => prefix.push(c),
                None => break,
            }
            i += 1;
        }
        self.caret = best.1;
        self.anchor = best.1;
    }

    /// Draws it in a box. `hint` shows while it is empty.
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_, '_>,
        r: Rect,
        id: Id,
        focused: bool,
        glyph: Option<char>,
        hint: &str,
    ) {
        ui.c.fill_round_rect(r, 8.0, CARD);
        if focused && (glyph.is_none() || !self.text.is_empty()) {
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, ACCENT, 1.0);
        } else if ui.hot(id) {
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, BORDER, 1.0);
        }
        ui.hit(r, id);
        let mut x = r.x + 10.0;
        if let Some(g) = glyph {
            ui.glyph(g, &ui.st.glyph, Rect::new(r.x + 8.0, r.y, 18.0, r.h), MUTED);
            x += 22.0;
        }
        let area = Rect::new(x, r.y, r.right() - x - 10.0, r.h);
        self.area = area;
        let at = |n: usize| {
            let t: String = self.text.chars().take(n).collect();
            ui.r.measure(&utf16(&t), &ui.st.body)
        };
        let caret = at(self.caret);
        if caret - self.scroll > area.w - 2.0 {
            self.scroll = caret - area.w + 2.0;
        } else if caret < self.scroll {
            self.scroll = caret;
        }
        let (a, b) = self.selection();
        let (sel_a, sel_b) = (at(a), at(b));
        let scroll = self.scroll;
        ui.clip(Rect::new(area.x - 1.0, r.y, area.w + 3.0, r.h), |ui| {
            if self.text.is_empty() {
                // Not under the caret.
                let hint_at = Rect::new(area.x + 3.0, area.y, area.w - 3.0, area.h);
                ui.text(hint, &ui.st.body, hint_at, FAINT);
            }
            if focused && a != b {
                let sel = Rect::new(
                    area.x + sel_a - scroll,
                    r.y + (r.h - 20.0) / 2.0,
                    sel_b - sel_a,
                    20.0,
                );
                ui.c.fill_rect(sel, ACCENT.with_alpha(0.45));
            }
            let wide = Rect::new(area.x - scroll, r.y, 8000.0, r.h);
            ui.text(&self.text, &ui.st.body, wide, TEXT);
            if focused {
                let cx = area.x + caret - scroll;
                let line = Rect::new(cx, r.y + (r.h - 16.0) / 2.0, 1.5, 16.0);
                ui.c.fill_rect(line, ACCENT);
            }
        });
    }
}

// --- Click again to confirm -----------------------------------------------------------------

const CONFIRM: Duration = Duration::from_secs(4);

/// Things that only happen when they are clicked again (and again).
#[derive(Default)]
pub struct Armed(Option<(String, u8, Instant)>);

impl Armed {
    /// How often `what` was clicked so far.
    pub fn level(&self, what: &str) -> u8 {
        match &self.0 {
            Some((w, n, t)) if w == what && t.elapsed() < CONFIRM => *n,
            _ => 0,
        }
    }

    /// A click on `what`, which takes `clicks` of them: whether this was the last. Those of a
    /// double click are one.
    pub fn press(&mut self, what: &str, clicks: u8) -> bool {
        let n = match &mut self.0 {
            Some((w, n, t)) if w == what && rest_of_double_click(*t) => {
                *t = Instant::now();
                return *n >= clicks;
            }
            _ => self.level(what) + 1,
        };
        if n >= clicks {
            self.0 = None;
            return true;
        }
        self.0 = Some((what.to_string(), n, Instant::now()));
        false
    }

    /// As if a second and a half passed, which is no double click, whatever the user's speed.
    #[cfg(test)]
    pub fn later(&mut self) {
        if let Some((_, _, t)) = &mut self.0 {
            *t -= Duration::from_millis(1500);
        }
    }

    pub fn waiting(&self) -> bool {
        self.0.is_some()
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// A button for `what`: `label`, or the question while it waits for the next click.
    pub fn button(&self, glyph: char, label: &str, asks: &[&str], what: &str, id: Id) -> Button {
        match self.level(what) {
            0 => button(Some(glyph), label, id, Kind::Normal),
            n => {
                let ask = asks[(n as usize - 1).min(asks.len() - 1)];
                button(Some(glyph), ask, id, Kind::Danger)
            }
        }
    }
}

// --- Workers --------------------------------------------------------------------------------

/// What a [`Worker`]'s thread sends.
enum Sent<T> {
    Found(T),
    /// It is done (and so is what the user asked for, when this was seen).
    End(Option<Doing>),
}

/// Work on other threads whose results come back to the window's.
pub struct Worker<T> {
    tx: Sender<Sent<T>>,
    rx: Receiver<Sent<T>>,
    running: usize,
}

impl<T: Send + 'static> Worker<T> {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, running: 0 }
    }

    /// Runs `f` on a thread of its own, with COM. What it passes to its argument arrives in
    /// [`Worker::poll`]. For reading: it ends with the window.
    pub fn run(&mut self, win: Option<Win>, f: impl FnOnce(&dyn Fn(T)) + Send + 'static) {
        self.start(win, None, f);
    }

    /// As [`Worker::run`], for what the user asked for: it is done to its end, also when the
    /// window is closed meanwhile.
    pub fn act(&mut self, win: Option<Win>, f: impl FnOnce(&dyn Fn(T)) + Send + 'static) {
        if let Some(w) = win {
            w.hold_shutdown(Some("Finishing what you asked for"));
        }
        self.start(win, Some(Doing::begin()), f);
    }

    fn start(
        &mut self,
        win: Option<Win>,
        doing: Option<Doing>,
        f: impl FnOnce(&dyn Fn(T)) + Send + 'static,
    ) {
        self.running += 1;
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("manage-worker".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                f(&|t| {
                    let _ = tx.send(Sent::Found(t));
                    if let Some(w) = win {
                        w.post(READY, 0, 0);
                    }
                });
                let _ = tx.send(Sent::End(doing));
                if let Some(w) = win {
                    w.post(READY, 0, 0);
                }
            });
        if spawned.is_err() {
            self.running -= 1;
        }
    }

    pub fn poll(&mut self) -> Vec<T> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Sent::Found(t) => out.push(t),
                Sent::End(done) => {
                    self.running -= 1;
                    drop(done);
                }
            }
        }
        out
    }

    pub fn busy(&self) -> bool {
        self.running > 0
    }
}

/// Opens a folder in Files. Without Files it stays closed: Windows would start Explorer,
/// which may be meant to be off.
pub fn open_folder(path: &str) -> Result<(), String> {
    let files = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("crowshell-files.exe")))
        .filter(|p| p.is_file())
        .ok_or("CrowShell Files is not next to this app.")?;
    // A trailing backslash ("C:\") would escape the closing quote: double it.
    let end = if path.ends_with('\\') { "\\" } else { "" };
    crow_win32::shell::run(&files.to_string_lossy(), &format!("\"{path}{end}\""))
        .map_err(|e| format!("Can't open Files: {}", e.message()))
}

// --- Words ----------------------------------------------------------------------------------

/// "Today 14:05", "Yesterday 09:12", or the date and the time, of a `FILETIME`.
pub fn when(t: u64) -> String {
    let Some(l) = crow_win32::clock::from_file_time(t) else {
        return String::new();
    };
    let now = crow_win32::clock::now();
    let time = String::from_utf16_lossy(&l.time_short());
    let day = |l: &crow_win32::clock::LocalTime| (l.year(), l.month(), l.day());
    if day(&l) == day(&now) {
        return format!("Today {time}");
    }
    const DAY: u64 = 864_000_000_000;
    let yesterday = crow_win32::clock::from_file_time(now_file_time().saturating_sub(DAY));
    if yesterday.is_some_and(|y| day(&y) == day(&l)) {
        return format!("Yesterday {time}");
    }
    format!("{} {time}", String::from_utf16_lossy(&l.date_short()))
}

/// Now, as a `FILETIME`.
pub fn now_file_time() -> u64 {
    const UNIX_EPOCH_AS_FILE_TIME: u64 = 116_444_736_000_000_000;
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| UNIX_EPOCH_AS_FILE_TIME + (d.as_nanos() / 100) as u64)
}

/// "1.8 TB", "476 GB", "12.5 MB".
pub fn size(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < units.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 {
        format!("{v:.0} {}", units[i])
    } else {
        format!("{v:.1} {}", units[i])
    }
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub const WARN: Color = AMBER;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_key_finds_the_selected_row() {
        let mut t = Tree::new(TREES[0]);
        let row = |i: usize| TreeRow {
            key: i.to_string(),
            depth: 0,
            open: None,
            glyph: None,
            label: String::new(),
            right: String::new(),
            right_color: TEXT,
            dim: false,
        };
        t.rows = (0..50).map(row).collect();
        t.area = Rect::new(10.0, 100.0, 300.0, 200.0);
        assert_eq!(t.menu_place(), None);
        t.selected = Some("2".into());
        let (id, (x, y)) = t.menu_place().unwrap();
        assert_eq!(id, Id::Ctl(TREES[0], 2));
        assert!(t.area.contains(x, y) && (y - 100.0 - 2.5 * ROW_H).abs() < 0.1);
        // Out of sight, below or scrolled away above.
        t.selected = Some("30".into());
        assert_eq!(t.menu_place(), None);
        t.reveal();
        assert!(t.menu_place().is_some());
        t.selected = Some("2".into());
        assert_eq!(t.menu_place(), None);
    }

    #[test]
    fn field_edits_text() {
        let mut f = Field::with("abc");
        assert_eq!(f.char('d', None), Typed::Changed);
        assert_eq!(f.text, "abcd");
        f.key(VK_LEFT.0, false);
        f.key(VK_LEFT.0, true);
        assert_eq!(f.char('X', None), Typed::Changed);
        assert_eq!(f.text, "abXd");
        f.char('\u{8}', None);
        assert_eq!(f.text, "abd");
        f.key(VK_HOME.0, false);
        f.key(VK_DELETE, false);
        assert_eq!(f.text, "bd");
        f.char('\u{1}', None);
        f.char('ü', None);
        assert_eq!(f.text, "ü");
        f.set(r"C:\one\two words");
        f.char('\u{7F}', None);
        assert_eq!(f.text, r"C:\one\two ");
    }

    #[test]
    fn confirming_takes_the_clicks() {
        let mut a = Armed::default();
        let later = Armed::later;
        assert!(!a.press("x", 2));
        assert_eq!(a.level("x"), 1);
        assert_eq!(a.level("y"), 0);
        later(&mut a);
        assert!(a.press("x", 2));
        for last in [false, false, true] {
            assert_eq!(a.press("x", 3), last);
            later(&mut a);
        }
        assert!(!a.press("x", 2));
        later(&mut a);
        assert!(!a.press("y", 2)); // another thing starts over
        later(&mut a);
        assert!(!a.press("x", 2));
    }

    #[test]
    fn what_was_asked_for_lasts_until_its_end_is_seen() {
        use crow_ui::doing;
        let mut w = Worker::<u32>::new();
        let (go, wait) = channel::<()>();
        doing::at(77);
        w.act(None, move |send| {
            let _ = wait.recv();
            send(1);
        });
        doing::at(0);
        assert!(w.busy() && doing::on(77));
        drop(go);
        let end = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while w.busy() && Instant::now() < end {
            got.extend(w.poll());
        }
        assert_eq!(got, [1]);
        assert!(!doing::on(77));
    }

    #[test]
    fn a_double_click_is_one() {
        let mut a = Armed::default();
        for _ in 0..5 {
            assert!(!a.press("x", 2));
            assert_eq!(a.level("x"), 1);
        }
        // What takes one click takes it.
        assert!(a.press("y", 1));
        assert!(a.press("y", 1));
    }

    #[test]
    fn sizes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(500_107_862_016), "466 GB");
    }
}
