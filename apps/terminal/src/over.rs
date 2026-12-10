//! What lies over the window while it is needed: finding text, the command palette, a tab's
//! new name, and the question before many lines are pasted.

use crow_render::{Canvas, Color, Rect};
use crow_theme::{ACCENT, FAINT, MENU, MUTED, TEXT, window as wt};
use crow_ui::field::Field;
use crow_ui::kit::{Kind, Ui, button};

use crate::cmds::{self, Cmd};
use crate::find::{self, At};
use crate::model::Model;

#[derive(Default)]
pub enum Over {
    #[default]
    None,
    Find(Find),
    Palette(Palette),
    /// A tab's name.
    Name(usize, Field),
    /// Text to be pasted, and how many lines of it would run.
    Ask(String, usize),
}

pub struct Find {
    pub field: Field,
    /// Typing goes into the field, not to the program.
    pub typing: bool,
    pub case: bool,
    /// The pane it looks in.
    pub pane: usize,
    pub found: Vec<(At, At)>,
    /// The one that is shown.
    pub at: usize,
    /// The lines there were when it looked.
    pub seen: (usize, usize),
}

pub struct Palette {
    pub field: Field,
    pub all: Vec<(Cmd, String, String)>,
    pub shown: Vec<usize>,
    pub picked: usize,
    pub first: usize,
}

/// So many lines the palette shows.
pub const LINES: usize = 10;
const LINE_H: f32 = 34.0;

impl Palette {
    pub fn new(all: Vec<(Cmd, String, String)>) -> Self {
        Self {
            field: Field::default(),
            shown: (0..all.len()).collect(),
            all,
            picked: 0,
            first: 0,
        }
    }

    pub fn search(&mut self) {
        self.shown = cmds::matching(&self.all, &self.field.text);
        (self.picked, self.first) = (0, 0);
    }

    pub fn pick(&mut self, by: isize) {
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        self.picked = (self.picked as isize + by).rem_euclid(n as isize) as usize;
        self.first = self
            .first
            .clamp((self.picked + 1).saturating_sub(LINES), self.picked);
    }

    pub fn wheel(&mut self, down: bool) {
        let most = self.shown.len().saturating_sub(LINES);
        self.first = match down {
            true => (self.first + 3).min(most),
            false => self.first.saturating_sub(3),
        };
    }

    pub fn chosen(&self) -> Option<Cmd> {
        Some(self.all[*self.shown.get(self.picked)?].0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverHit {
    /// Its own background.
    Body,
    Field,
    Before,
    Next,
    Case,
    Close,
    Line(usize),
    Yes,
    No,
}

impl Model {
    /// Looks for what is in the find bar, from what is seen on.
    pub fn search(&mut self) {
        let Over::Find(f) = &mut self.over else {
            return;
        };
        let pane = self
            .tabs
            .iter_mut()
            .flat_map(|t| &mut t.panes)
            .find(|p| p.id == f.pane);
        let Some(p) = pane else { return };
        f.found = find::all(&p.term, &f.field.text, f.case);
        f.seen = (p.term.first_line(), p.term.end_line());
        // The last one up to the end of what is seen: one looks for what was just there.
        let end = p.term.screen_line().saturating_sub(p.offset) + p.term.size().1;
        let before = f.found.partition_point(|m| m.0.0 < end);
        f.at = before.saturating_sub(1);
        if let Some(m) = f.found.get(f.at) {
            p.show_line(m.0.0);
        }
    }

    /// The next find, or the one before (which is further up).
    pub fn find_next(&mut self, down: bool) {
        // What was printed since.
        let lines = match &self.over {
            Over::Find(f) => self
                .pane_of(f.pane)
                .map(|p| (p.term.first_line(), p.term.end_line())),
            _ => return,
        };
        let stale = matches!(&self.over, Over::Find(f) if Some(f.seen) != lines);
        if stale {
            let shown = match &self.over {
                Over::Find(f) => f.found.get(f.at).copied(),
                _ => None,
            };
            self.search();
            if let (Over::Find(f), Some(s)) = (&mut self.over, shown) {
                let same = f.found.iter().position(|m| *m == s);
                f.at = same.unwrap_or(f.at);
            }
        }
        let Over::Find(f) = &mut self.over else {
            return;
        };
        let n = f.found.len();
        if n == 0 {
            return;
        }
        f.at = match down {
            true => (f.at + 1) % n,
            false => (f.at + n - 1) % n,
        };
        let (pane, line) = (f.pane, f.found[f.at].0.0);
        if let Some(p) = self.pane_of_mut(pane) {
            p.show_line(line);
        }
    }

    /// Where the find bar is.
    pub fn find_rect(&self) -> Option<Rect> {
        let Over::Find(f) = &self.over else {
            return None;
        };
        let p = self.place_of(f.pane)?;
        let w = 388.0f32.min(p.w - 16.0);
        Some(Rect::new(p.right() - w - 8.0, p.y + 8.0, w, 44.0))
    }

    fn palette_rect(&self, lines: usize) -> Rect {
        let w = 580.0f32.min(self.size.0 - 40.0);
        let h = 56.0 + lines as f32 * LINE_H + if lines > 0 { 8.0 } else { 0.0 };
        Rect::new((self.size.0 - w) / 2.0, self.top() + 14.0, w, h)
    }

    /// Draws it, and notes where its things are.
    pub fn draw_over(&mut self, c: &mut Canvas<'_>) {
        self.hits.clear();
        if matches!(self.over, Over::None) {
            return;
        }
        let find = self.find_rect();
        let hover = match self.hover {
            Some(crate::model::Hit::Over(h)) => Some(h),
            _ => None,
        };
        let mut over = std::mem::take(&mut self.over);
        let mut hits = std::mem::take(&mut self.hits);
        let panel = self.panel();
        let mut ui = Ui::new(c, &self.renderer, &self.styles, hover, &mut hits);
        match &mut over {
            Over::None => {}
            Over::Find(f) => {
                if let Some(r) = find {
                    draw_find(&mut ui, f, r);
                }
            }
            Over::Palette(p) => {
                let lines = p.shown.len().min(LINES);
                let r = self.palette_rect(lines);
                // A click anywhere else closes it.
                ui.hit(
                    Rect::new(0.0, 0.0, self.size.0, self.size.1),
                    OverHit::Close,
                );
                draw_palette(&mut ui, p, r);
            }
            Over::Name(i, field) => {
                ui.hit(
                    Rect::new(0.0, 0.0, self.size.0, self.size.1),
                    OverHit::Close,
                );
                let r = self.tab_rect((*i).min(self.tabs.len().saturating_sub(1)));
                ui.c.fill_round_rect(r, 10.0, wt::BASE_OPAQUE);
                field.draw(&mut ui, r, OverHit::Field, true, None, "Its name");
            }
            Over::Ask(text, lines) => {
                let w = 460.0f32.min(panel.w - 24.0);
                let r = Rect::new(
                    panel.x + (panel.w - w) / 2.0,
                    panel.bottom() - 138.0,
                    w,
                    122.0,
                );
                ui.hit(Rect::new(0.0, 0.0, self.size.0, self.size.1), OverHit::Body);
                plate(&mut ui, r);
                let t = r.inset(18.0, 0.0);
                let at = |y: f32, h: f32| Rect::new(t.x, r.y + y, t.w, h);
                let title = format!("Paste {lines} lines?");
                ui.text(&title, &ui.st.heading, at(12.0, 24.0), TEXT);
                let first: String = text.lines().next().unwrap_or("").chars().take(80).collect();
                let about = format!("Each of them runs at once. The first: {first}");
                ui.text(&about, &ui.st.body, at(40.0, 22.0), MUTED);
                ui.buttons_right(
                    t.right(),
                    r.y + 76.0,
                    32.0,
                    &[
                        button(None, "Cancel", OverHit::No, Kind::Normal),
                        button(None, "Paste", OverHit::Yes, Kind::Primary),
                    ],
                );
            }
        }
        self.over = over;
        self.hits = hits;
    }
}

fn plate(ui: &mut Ui<'_, '_, OverHit>, r: Rect) {
    let solid = MENU.over(wt::BASE_OPAQUE);
    ui.c.fill_round_rect(r, 12.0, solid);
    ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, wt::BORDER, 1.0);
}

fn draw_find(ui: &mut Ui<'_, '_, OverHit>, f: &mut Find, r: Rect) {
    ui.hit(r, OverHit::Body);
    plate(ui, r);
    let field = Rect::new(r.x + 7.0, r.y + 7.0, (r.w - 202.0).max(60.0), 30.0);
    f.field.draw(
        ui,
        field,
        OverHit::Field,
        f.typing,
        Some('\u{E721}'),
        "Find",
    );
    let count = match (f.field.text.is_empty(), f.found.len()) {
        (true, _) => String::new(),
        (_, 0) => "None".into(),
        (_, n) => format!("{} of {n}", f.at + 1),
    };
    let x = field.right() + 4.0;
    ui.text(&count, &ui.st.small_c, Rect::new(x, r.y, 72.0, r.h), MUTED);
    let mut x = x + 74.0;
    let on = if f.case { Kind::On } else { Kind::Quiet };
    for (glyph, label, id, kind) in [
        (None, "Aa", OverHit::Case, on),
        (Some('\u{E70E}'), "", OverHit::Before, Kind::Quiet),
        (Some('\u{E70D}'), "", OverHit::Next, Kind::Quiet),
        (Some('\u{E711}'), "", OverHit::Close, Kind::Quiet),
    ] {
        let b = button(glyph, label, id, kind);
        ui.button(Rect::new(x, r.y + 8.0, 28.0, 28.0), &b);
        x += 29.0;
    }
}

fn draw_palette(ui: &mut Ui<'_, '_, OverHit>, p: &mut Palette, r: Rect) {
    ui.hit(r, OverHit::Body);
    ui.c.shadow(r, 12.0, 8.0, 24.0, Color::rgba(0, 0, 0, 0.4));
    plate(ui, r);
    let field = Rect::new(r.x + 10.0, r.y + 10.0, r.w - 20.0, 36.0);
    let hint = "What do you want to do?";
    p.field
        .draw(ui, field, OverHit::Field, true, Some('\u{E721}'), hint);
    let mut y = field.bottom() + 8.0;
    for (n, i) in p.shown.iter().enumerate().skip(p.first).take(LINES) {
        let (_, name, keys) = &p.all[*i];
        let line = Rect::new(r.x + 8.0, y, r.w - 16.0, LINE_H);
        if n == p.picked {
            ui.c.fill_round_rect(line, 8.0, ACCENT.with_alpha(0.35));
        } else if ui.hot(OverHit::Line(n)) {
            let white = Color::rgba(255, 255, 255, 0.07);
            ui.c.fill_round_rect(line, 8.0, white);
        }
        ui.hit(line, OverHit::Line(n));
        let t = line.inset(12.0, 0.0);
        ui.text(name, &ui.st.body, t, TEXT);
        ui.text(keys, &ui.st.small_r, t, FAINT);
        y += LINE_H;
    }
}
