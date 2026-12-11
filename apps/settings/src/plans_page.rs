//! Settings > Power > Power plan maker: every setting of every power plan in one table, the
//! hidden ones too, plans beside each other, plans of one's own and when they are used by
//! themselves. [`Maker`] does it ([`crate::plan_maker`]); here it is drawn.
//!
//! The table is drawn rather than made of rows ([`ListPage`]), so that many settings are seen
//! at once; making a plan and the rules are rows. What is drawn is a list of [`Shape`]s, which
//! clicks look things up in too.

use std::cell::{Cell, RefCell};

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::msg::{VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP};
use crow_win32::powerplan::{self, GUID, Item, Kind, Section};

use crate::page::{ListPage, Note, Page, Source, Stop, Tone};
use crate::plan_maker::*;
use crate::plan_model::{self as model, Key, PROCESSOR, key};
use crate::power_more::value_text;

const TABS_H: f32 = 32.0;
const CHIP_H: f32 = 28.0;
const LINE_H: f32 = 27.0;
const HEAD_H: f32 = 32.0;
/// The titles of the columns.
const TITLES_H: f32 = 26.0;
const GROUPS_W: f32 = 168.0;
const PANE_W: f32 = 280.0;
const GAP: f32 = 12.0;
/// How the processor does: its title, and five lines.
const READOUT_H: f32 = 28.0 + 5.0 * 18.0;

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Small,
    SmallR,
    Body,
    BodyR,
    Strong,
    StrongC,
    Wrap,
    Head,
    Title,
    Glyph,
}

enum Shape {
    Fill(Rect, f32, Color),
    Edge(Rect, f32, Color),
    Text(Rect, String, Face, Color),
    /// Can be clicked.
    Hit(Rect, usize),
    /// Nothing of these shows outside.
    Clip(Rect, Vec<Shape>),
}

struct Styles {
    small: TextStyle,
    small_r: TextStyle,
    body: TextStyle,
    body_r: TextStyle,
    strong: TextStyle,
    strong_c: TextStyle,
    wrap: TextStyle,
    head: TextStyle,
    title: TextStyle,
    glyph: TextStyle,
}

impl Styles {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            small: r.text_style(FONT, 11.0, N, Align::Leading)?,
            small_r: r.text_style(FONT, 11.0, N, Align::Trailing)?,
            body: r.text_style(FONT, 12.0, N, Align::Leading)?,
            body_r: r.text_style(FONT, 12.0, N, Align::Trailing)?,
            strong: r.text_style(FONT, 12.0, B, Align::Leading)?,
            strong_c: r.text_style(FONT, 12.0, B, Align::Center)?,
            wrap: r
                .text_style(FONT, 11.5, N, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            head: r.text_style(FONT, 11.5, B, Align::Leading)?,
            title: r
                .text_style(FONT_DISPLAY, 15.0, B, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            glyph: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
        })
    }

    fn of(&self, f: Face) -> &TextStyle {
        match f {
            Face::Small => &self.small,
            Face::SmallR => &self.small_r,
            Face::Body => &self.body,
            Face::BodyR => &self.body_r,
            Face::Strong => &self.strong,
            Face::StrongC => &self.strong_c,
            Face::Wrap => &self.wrap,
            Face::Head => &self.head,
            Face::Title => &self.title,
            Face::Glyph => &self.glyph,
        }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// What is drawn, one thing after the other.
struct Scene<'a> {
    out: Vec<Shape>,
    st: &'a Styles,
    r: &'a Renderer,
    hover: Option<usize>,
}

impl Scene<'_> {
    fn text(&mut self, r: Rect, s: impl Into<String>, f: Face, c: Color) {
        self.out.push(Shape::Text(r, s.into(), f, c));
    }

    fn fill(&mut self, r: Rect, radius: f32, c: Color) {
        self.out.push(Shape::Fill(r, radius, c));
    }

    fn hit(&mut self, r: Rect, id: usize) {
        self.out.push(Shape::Hit(r, id));
    }

    fn hot(&self, id: usize) -> bool {
        self.hover == Some(id)
    }

    fn width(&self, s: &str, f: Face) -> f32 {
        self.r.measure(&utf16(s), self.st.of(f))
    }

    /// Text over as many lines as it takes; returns its height.
    fn wrap(&mut self, x: f32, y: f32, w: f32, s: &str, f: Face, c: Color) -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        let h = self.r.measure_height(&utf16(s), self.st.of(f), w).ceil();
        self.text(Rect::new(x, y, w, h), s, f, c);
        h
    }

    fn button_w(&self, label: &str) -> f32 {
        (self.width(label, Face::StrongC) + 24.0).ceil()
    }

    fn button(&mut self, r: Rect, label: &str, id: usize, on: bool, tone: Tone) {
        let over = self.hot(id);
        let fill = match (tone, on) {
            (_, true) => SELECTED,
            (Tone::Good, _) if over => ACCENT,
            (Tone::Good, _) => ACCENT.with_alpha(0.75),
            (Tone::Danger, _) => RED.with_alpha(0.35),
            _ if over => CARD_HOVER,
            _ => CARD,
        };
        self.fill(r, 8.0, fill);
        let t = Rect::new(r.x + 6.0, r.y, r.w - 12.0, r.h);
        self.text(t, label, Face::StrongC, TEXT);
        self.hit(r, id);
    }

    /// Text being typed; `hint` while there is none.
    fn field(&mut self, r: Rect, s: &str, hint: &str, focus: bool, fresh: bool) {
        self.fill(r, 7.0, Color::rgba(0, 0, 0, 0.25));
        if focus {
            self.out.push(Shape::Edge(r.inset(0.5, 0.5), 6.5, ACCENT));
        }
        let t = Rect::new(r.x + 10.0, r.y, (r.w - 16.0).max(1.0), r.h);
        let w = match s.is_empty() {
            true => 0.0,
            false => self.width(s, Face::Body),
        };
        let mut inner = Vec::new();
        // The end of a long text is what is being typed.
        let x = t.x - (w + 3.0 - t.w).max(0.0);
        if focus && fresh && w > 0.0 {
            let behind = Rect::new(x - 2.0, t.y + 5.0, w + 4.0, t.h - 10.0);
            inner.push(Shape::Fill(behind, 3.0, SELECTED));
        }
        let (shown, color) = match s.is_empty() {
            true => (hint, FAINT),
            false => (s, TEXT),
        };
        let line = Rect::new(x, t.y, t.w.max(w + 4.0), t.h);
        inner.push(Shape::Text(line, shown.into(), Face::Body, color));
        if focus {
            let caret = Rect::new(x + w + 1.0, t.y + 6.0, 1.5, t.h - 12.0);
            inner.push(Shape::Fill(caret, 0.0, ACCENT));
        }
        self.out.push(Shape::Clip(t, inner));
    }
}

fn paint(c: &mut Canvas<'_>, st: &Styles, shapes: &[Shape]) {
    for s in shapes {
        match s {
            Shape::Fill(r, radius, color) if *radius > 0.0 => {
                c.fill_round_rect(*r, *radius, *color)
            }
            Shape::Fill(r, _, color) => c.fill_rect(*r, *color),
            Shape::Edge(r, radius, color) => c.stroke_round_rect(*r, *radius, *color, 1.0),
            Shape::Text(r, s, f, color) => c.text(&utf16(s), st.of(*f), *r, *color),
            Shape::Hit(..) => {}
            Shape::Clip(r, inner) => c.clip(*r, |c| paint(c, st, inner)),
        }
    }
}

/// What is on top at a point.
fn at(shapes: &[Shape], x: f32, y: f32) -> Option<usize> {
    shapes.iter().rev().find_map(|s| match s {
        Shape::Hit(r, id) if r.contains(x, y) => Some(*id),
        Shape::Clip(r, inner) if r.contains(x, y) => at(inner, x, y),
        _ => None,
    })
}

pub struct PlansPage {
    list: ListPage<Maker>,
    st: Styles,
    r: Renderer,
    /// How far the table is scrolled.
    scroll: f32,
    /// The same of the pane, and how far it can be.
    pane_scroll: f32,
    pane_far: Cell<f32>,
    /// Where the mouse was last.
    mouse: Cell<(f32, f32)>,
    /// The last frame and where it was: what is clicked is what was seen.
    seen: RefCell<Option<(Rect, Vec<Shape>)>>,
}

/// Where things are.
struct Places {
    groups: Option<Rect>,
    filter: Rect,
    titles: Rect,
    body: Rect,
    pane: Rect,
}

impl PlansPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        Self::of(r, Maker::new(win))
    }

    fn of(r: &Renderer, m: Maker) -> crow_render::Result<Self> {
        Ok(Self {
            list: ListPage::new(r, m)?,
            st: Styles::new(r)?,
            r: r.clone(),
            scroll: 0.0,
            pane_scroll: 0.0,
            pane_far: Cell::new(0.0),
            mouse: Cell::new((0.0, 0.0)),
            seen: RefCell::new(None),
        })
    }

    /// For a picture of it: what is there, read and not changed.
    pub fn picture(r: &Renderer, what: &str) -> crow_render::Result<Self> {
        let mut p = Self::new(r, None)?;
        let m = &mut p.list.source;
        m.settle();
        let choose = |m: &mut Maker, name: &str| {
            let all = m.sections().unwrap_or_default().iter();
            let found = all
                .flat_map(|s| &s.items)
                .find(|i| i.name.contains(name))
                .map(key);
            m.selected = found;
        };
        match what {
            "processor" | "edit" | "choose" => {
                m.filter.group = Some(PROCESSOR);
                let name = match what {
                    "edit" => "Minimum processor state",
                    "choose" => "boost mode",
                    _ => "core parking min cores",
                };
                choose(m, name);
                if what != "processor" {
                    m.open(0);
                    m.nudge(-1);
                }
                m.look_at_the_processor();
            }
            "search" => {
                m.find.0 = "idle".into();
                choose(m, "Turn off hard disk");
            }
            "battery" => m.battery = true,
            "rename" => {
                m.naming = Some(Naming::Rename);
                m.form.text[0].0 = "My plan".into();
                m.form.focus = Some(0);
            }
            "compare" => {
                m.tab = Tab::Compare;
                let all = m.plans.iter().map(|p| p.guid).take(3);
                m.compared = all.collect();
                m.refresh();
                m.settle();
                choose(m, "Minimum processor state");
            }
            "new" => {
                m.tab = Tab::New;
                m.refresh();
                m.settle();
            }
            "auto" => m.tab = Tab::Auto,
            _ => {}
        }
        p.list.reload();
        Ok(p)
    }

    fn drawn(&self) -> bool {
        matches!(self.list.source.tab, Tab::Settings | Tab::Compare)
    }

    /// The tabs, and the plans under them; returns its height.
    fn head(&self, s: &mut Scene<'_>, area: Rect) -> f32 {
        let m = &self.list.source;
        let mut x = area.x;
        for (i, (tab, label)) in Tab::ALL.iter().enumerate() {
            let w = s.button_w(label);
            let r = Rect::new(x, area.y, w, TABS_H);
            s.button(r, label, TAB + i, m.tab == *tab, Tone::Plain);
            x += w + 8.0;
        }
        if let Some(c) = m.undo.last() {
            let label = format!("Undo: {}", c.what);
            let w = s.button_w(&label).min((area.right() - x).max(80.0));
            let r = Rect::new(area.right() - w, area.y, w, TABS_H);
            s.button(r, &label, UNDO, false, Tone::Plain);
        }
        let mut y = area.y + TABS_H + 10.0;
        if !self.drawn() {
            return y - area.y;
        }
        let mut x = area.x;
        for (i, p) in m.plans.iter().enumerate() {
            let (on, id) = match m.tab {
                Tab::Compare => (m.compared.contains(&p.guid), COMPARE + i),
                _ => (m.plan == Some(p.guid), PLAN + i),
            };
            // A dot: the one in use.
            let room = if p.active { 36.0 } else { 24.0 };
            let w = (s.width(&p.name, Face::Body) + room).ceil().min(240.0);
            if x + w > area.right() && x > area.x {
                x = area.x;
                y += CHIP_H + 6.0;
            }
            let r = Rect::new(x, y, w, CHIP_H);
            let fill = match (on, s.hot(id)) {
                (true, _) => SELECTED,
                (_, true) => CARD_HOVER,
                _ => CARD,
            };
            s.fill(r, CHIP_H / 2.0, fill);
            let mut left = r.x + 12.0;
            if p.active {
                let dot = Rect::new(left, r.y + CHIP_H / 2.0 - 3.0, 6.0, 6.0);
                s.fill(dot, 3.0, ACCENT);
                left += 12.0;
            }
            let t = Rect::new(left, r.y, r.right() - left - 8.0, r.h);
            s.text(t, &p.name, Face::Body, if on { TEXT } else { MUTED });
            s.hit(r, id);
            x += w + 6.0;
        }
        y + CHIP_H + 12.0 - area.y
    }

    /// The head of the page's height, without drawing it.
    fn top(&self, area: Rect) -> f32 {
        let mut s = self.scene(None);
        self.head(&mut s, area)
    }

    fn scene(&self, hover: Option<usize>) -> Scene<'_> {
        Scene {
            out: Vec::new(),
            st: &self.st,
            r: &self.r,
            hover,
        }
    }

    fn places(&self, area: Rect) -> Places {
        let top = self.top(area);
        let (y, h) = (area.y + top, (area.h - top).max(120.0));
        let compare = self.list.source.tab == Tab::Compare;
        let pane_w = PANE_W.min(area.w * 0.4);
        let pane = Rect::new(area.right() - pane_w, y, pane_w, h);
        let has_groups = !compare && area.w > 740.0;
        let groups = has_groups.then(|| Rect::new(area.x, y, GROUPS_W, h));
        let x = groups.map_or(area.x, |g| g.right() + GAP);
        let w = (pane.x - GAP - x).max(120.0);
        let titles = Rect::new(x, y + 40.0, w, TITLES_H);
        Places {
            groups,
            filter: Rect::new(x, y, w, 32.0),
            titles,
            body: Rect::new(x, titles.bottom(), w, (h - 40.0 - TITLES_H).max(LINE_H)),
            pane,
        }
    }

    /// The columns right of the names: what is written over them, and where.
    fn columns(&self, body: Rect) -> Vec<(String, Rect)> {
        let m = &self.list.source;
        let names: Vec<String> = match m.tab {
            Tab::Compare => m
                .compared
                .iter()
                .map(|p| m.name_of(p).to_string())
                .collect(),
            _ if m.battery => vec!["Plugged in".into(), "On battery".into()],
            _ => vec!["Value".into(), "Windows has".into()],
        };
        let most: f32 = if m.tab == Tab::Compare { 160.0 } else { 104.0 };
        let w = most.min(body.w * 0.6 / names.len().max(1) as f32);
        let left = body.right() - 10.0 - w * names.len() as f32;
        let each = names.into_iter().enumerate();
        each.map(|(i, n)| (n, Rect::new(left + w * i as f32, body.y, w, body.h)))
            .collect()
    }

    fn line_h(l: &Line) -> f32 {
        match l {
            Line::Head(_) => HEAD_H,
            Line::Item(..) => LINE_H,
        }
    }

    /// How far the table may be scrolled.
    fn far(&self, area: Rect) -> f32 {
        let h: f32 = self.list.source.lines().iter().map(Self::line_h).sum();
        (h + 8.0 - self.places(area).body.h).max(0.0)
    }

    fn draw_groups(&self, s: &mut Scene<'_>, r: Rect) {
        let m = &self.list.source;
        let sections = m.sections().unwrap_or_default();
        let counts: Vec<(usize, usize)> = sections.iter().map(|s| m.count(s)).collect();
        let all = counts.iter().map(|c| c.0).sum::<usize>();
        let h = (r.h / (sections.len() + 1) as f32).clamp(18.0, 27.0);
        let mut y = r.y;
        let mut line = |s: &mut Scene<'_>, name: &str, n: usize, changed: usize, on, id| {
            let at = Rect::new(r.x, y, r.w, h);
            y += h;
            match (on, s.hot(id)) {
                (true, _) => s.fill(at.inset(0.0, 1.0), 7.0, SELECTED),
                (_, true) => s.fill(at.inset(0.0, 1.0), 7.0, CARD_HOVER),
                _ => {}
            }
            let color = match (on, n) {
                (true, _) => TEXT,
                (_, 0) => FAINT,
                _ => MUTED,
            };
            let t = Rect::new(at.x + 10.0, at.y, at.w - 52.0, at.h);
            s.text(t, name, Face::Body, color);
            let c = Rect::new(at.right() - 44.0, at.y, 34.0, at.h);
            let color = if changed > 0 { ACCENT } else { FAINT };
            s.text(c, n.to_string(), Face::SmallR, color);
            s.hit(at, id);
        };
        let every = m.filter.group.is_none();
        let changed = counts.iter().map(|c| c.1).sum();
        line(s, "All settings", all, changed, every, GROUP_ALL);
        for (i, (section, c)) in sections.iter().zip(&counts).enumerate() {
            let on = m.filter.group == section.items.first().map(|i| i.group);
            let short = [" power management", " settings", " Settings"];
            let end = short.iter().find_map(|e| section.name.strip_suffix(e));
            let name = end.unwrap_or(&section.name);
            line(s, name, c.0, c.1, on, GROUP + i);
        }
    }

    fn draw_filter(&self, s: &mut Scene<'_>, r: Rect) {
        let m = &self.list.source;
        let mut right = r.right();
        let choices: &[(&str, bool, usize)] = match m.tab {
            Tab::Compare => &[
                ("Hidden too", m.filter.hidden, HIDDEN),
                ("Only what differs", m.only_different, ONLY_DIFFERENT),
            ],
            _ => &[
                ("Hidden too", m.filter.hidden, HIDDEN),
                ("Changed", m.filter.changed, CHANGED),
            ],
        };
        for (label, on, id) in choices {
            let w = s.button_w(label);
            right -= w;
            s.button(Rect::new(right, r.y, w, r.h), label, *id, *on, Tone::Plain);
            right -= 6.0;
        }
        let f = Rect::new(r.x, r.y, (right - r.x - 2.0).max(40.0), r.h);
        let typing = m.edit.is_none() && m.naming.is_none();
        let focus = typing && !m.find.0.is_empty();
        s.field(f, &m.find.0, "Search: type a name or a GUID", focus, false);
        s.hit(f, FIND);
    }

    fn draw_table(&self, s: &mut Scene<'_>, p: &Places) {
        let m = &self.list.source;
        let columns = self.columns(p.body);
        let body = p.body;
        let t = Rect::new(body.x + 22.0, p.titles.y, 200.0, TITLES_H);
        s.text(t, "Setting", Face::Head, FAINT);
        for (name, c) in &columns {
            let t = Rect::new(c.x + 4.0, p.titles.y, c.w - 8.0, TITLES_H);
            s.text(t, name, Face::SmallR, FAINT);
        }
        s.fill(Rect::new(body.x, body.y - 1.0, body.w, 1.0), 0.0, BORDER);
        let lines = m.lines();
        if lines.is_empty() {
            let reading = match m.tab {
                Tab::Compare => m.comparison().is_none(),
                _ => m.sections().is_none(),
            };
            let what = match (reading, m.tab) {
                (true, _) => "Reading\u{2026}",
                (_, Tab::Compare) => "These plans are the same.",
                _ => "Nothing is like that.",
            };
            let t = Rect::new(body.x + 22.0, body.y + 10.0, body.w - 40.0, 24.0);
            s.text(t, what, Face::Body, MUTED);
            return;
        }
        let compared = match m.tab {
            Tab::Compare => m.comparison(),
            _ => None,
        };
        let mut inner = self.scene(s.hover);
        let mut y = body.y + 2.0 - self.scroll;
        for (n, l) in lines.iter().enumerate() {
            let r = Rect::new(body.x, y, body.w, Self::line_h(l));
            y += r.h;
            if r.bottom() < body.y || r.y > body.bottom() {
                continue;
            }
            match l {
                Line::Head(g) => {
                    let name = m.sections().and_then(|s| s.get(*g)).map(|s| &s.name);
                    let t = Rect::new(r.x + 10.0, r.y + 6.0, r.w - 20.0, r.h - 6.0);
                    inner.text(t, name.map_or("", |n| n), Face::Head, MUTED);
                }
                Line::Item(..) => {
                    if let Some((_, i)) = m.at(*l) {
                        match &compared {
                            Some(plans) => self.draw_compared(&mut inner, n, i, r, &columns, plans),
                            None => self.draw_item(&mut inner, n, i, r, &columns),
                        }
                    }
                }
            }
        }
        // How far it goes on.
        let far = self.far_of(&lines, body);
        if far > 0.0 {
            let h = (body.h * body.h / (body.h + far)).max(28.0);
            let y = body.y + (body.h - h) * (self.scroll / far).clamp(0.0, 1.0);
            let thumb = Rect::new(body.right() - 4.0, y, 3.0, h);
            inner.fill(thumb, 1.5, Color::rgba(255, 255, 255, 0.24));
        }
        s.out.push(Shape::Clip(body, inner.out));
    }

    fn far_of(&self, lines: &[Line], body: Rect) -> f32 {
        let h: f32 = lines.iter().map(Self::line_h).sum();
        (h + 8.0 - body.h).max(0.0)
    }

    /// The plate of line `n`, and its name.
    fn draw_name(&self, s: &mut Scene<'_>, n: usize, i: &Item, r: Rect, right: f32) {
        let m = &self.list.source;
        let plate = r.inset(0.0, 1.0);
        let over = s
            .hover
            .is_some_and(|h| h == ROW + n || (CELL + n..CELL + n + 1).contains(&h));
        if m.selected == Some(key(i)) {
            s.fill(plate, 7.0, SELECTED);
        } else if over {
            s.fill(plate, 7.0, CARD_HOVER);
        }
        s.hit(r, ROW + n);
        if model::changed(i, m.battery) && m.tab == Tab::Settings {
            let dot = Rect::new(r.x + 9.0, r.y + r.h / 2.0 - 3.0, 6.0, 6.0);
            s.fill(dot, 3.0, ACCENT);
        }
        let t = Rect::new(r.x + 22.0, r.y, (right - r.x - 26.0).max(0.0), r.h);
        s.text(
            t,
            model::short(i),
            Face::Body,
            if i.hidden { MUTED } else { TEXT },
        );
    }

    fn draw_item(
        &self,
        s: &mut Scene<'_>,
        n: usize,
        i: &Item,
        r: Rect,
        columns: &[(String, Rect)],
    ) {
        let m = &self.list.source;
        let first = columns.first().map_or(r.right(), |c| c.1.x);
        self.draw_name(s, n, i, r, first);
        for (c, (_, at)) in columns.iter().enumerate() {
            let cell = Rect::new(at.x + 4.0, r.y, at.w - 8.0, r.h);
            let editing = match &m.edit {
                Some(Edit::Range { side, text, fresh })
                    if *side == c && m.selected == Some(key(i)) =>
                {
                    Some((text, *fresh))
                }
                _ => None,
            };
            if let Some((text, fresh)) = editing {
                s.field(cell.inset(0.0, 1.0), &text.0, "", true, fresh);
                continue;
            }
            // Without a battery, the second one is what Windows has.
            let (text, color) = match (c, m.battery) {
                (0, _) | (_, true) => {
                    let (v, usual) = match c {
                        0 => (i.ac, i.usual.map(|u| u.0)),
                        _ => (i.dc, i.usual.map(|u| u.1)),
                    };
                    let other = usual.is_some_and(|u| u != v);
                    (value_text(i, v), if other { ACCENT } else { TEXT })
                }
                _ => match i.usual {
                    Some((u, _)) => (value_text(i, u), FAINT),
                    None => (String::new(), FAINT),
                },
            };
            s.text(cell, text, Face::BodyR, color);
            if c == 0 {
                s.hit(cell, CELL + n);
            }
        }
    }

    fn draw_compared(
        &self,
        s: &mut Scene<'_>,
        n: usize,
        i: &Item,
        r: Rect,
        columns: &[(String, Rect)],
        plans: &[&[Section]],
    ) {
        let m = &self.list.source;
        let first = columns.first().map_or(r.right(), |c| c.1.x);
        self.draw_name(s, n, i, r, first);
        let of = |p: &[Section]| {
            model::find(p, key(i)).map(|i| match m.battery && i.ac != i.dc {
                true => format!("{} / {}", value_text(i, i.ac), value_text(i, i.dc)),
                false => value_text(i, i.ac),
            })
        };
        let start = plans.first().and_then(|p| of(p));
        for ((_, at), p) in columns.iter().zip(plans) {
            let cell = Rect::new(at.x + 4.0, r.y + 2.0, at.w - 8.0, r.h - 4.0);
            let v = of(p);
            if v != start {
                s.fill(cell.inset(-4.0, 0.0), 5.0, ACCENT.with_alpha(0.16));
            }
            let text = v.unwrap_or_else(|| "\u{2014}".into());
            s.text(cell, text, Face::BodyR, TEXT);
        }
    }

    // --- The pane at the right ---

    fn draw_pane(&self, s: &mut Scene<'_>, r: Rect) {
        let m = &self.list.source;
        s.fill(r, 12.0, CARD);
        let mut inner = self.scene(s.hover);
        let still = r.inset(16.0, 14.0);
        let inside = Rect::new(still.x, still.y - self.pane_scroll, still.w, still.h);
        let item = m.item().or_else(|| {
            // The plan that is shown may not be one of those compared.
            let plans = m.comparison().filter(|_| m.tab == Tab::Compare)?;
            model::find(plans.first()?, m.selected?)
        });
        let mut y = match (item, m.tab) {
            (Some(i), Tab::Compare) => self.draw_difference(&mut inner, inside, i),
            (Some(i), _) => self.draw_setting(&mut inner, inside, i),
            (None, Tab::Compare) => {
                let says = "Choose two or three plans above. What differs from the first one is \
                            marked. Click a setting to copy it from one plan to another.";
                inside.y + inner.wrap(inside.x, inside.y, inside.w, says, Face::Wrap, MUTED)
            }
            (None, _) => self.draw_plan(&mut inner, inside),
        };
        if m.processor() {
            let h = READOUT_H + 10.0;
            y = (y + 14.0).max(still.bottom() - h);
            self.draw_readout(&mut inner, Rect::new(inside.x, y, inside.w, h));
            y += h;
        }
        let far = (y + self.pane_scroll - still.bottom()).max(0.0);
        self.pane_far.set(far);
        if far > 0.0 {
            let h = r.h * still.h / (still.h + far);
            let top = r.y + (r.h - h) * (self.pane_scroll / far).clamp(0.0, 1.0);
            let thumb = Rect::new(r.right() - 5.0, top + 6.0, 3.0, h - 12.0);
            inner.fill(thumb, 1.5, Color::rgba(255, 255, 255, 0.24));
        }
        s.out.push(Shape::Clip(r, inner.out));
    }

    /// Buttons beside each other, over as many lines as they take; returns where they end.
    fn buttons(
        &self,
        s: &mut Scene<'_>,
        r: Rect,
        y: f32,
        all: &[(String, usize, bool, Tone)],
    ) -> f32 {
        let (mut x, mut y) = (r.x, y);
        for (label, id, on, tone) in all {
            let w = s.button_w(label).min(r.w);
            if x + w > r.right() + 0.5 && x > r.x {
                x = r.x;
                y += 36.0;
            }
            s.button(Rect::new(x, y, w, 30.0), label, *id, *on, *tone);
            x += w + 6.0;
        }
        y + 30.0
    }

    fn draw_plan(&self, s: &mut Scene<'_>, r: Rect) -> f32 {
        let m = &self.list.source;
        let Some(p) = m.shown() else {
            let says = "Windows doesn't say which plan is used.";
            return r.y + s.wrap(r.x, r.y, r.w, says, Face::Wrap, MUTED);
        };
        let mut y = r.y;
        if m.naming.is_some() {
            let what = match m.naming {
                Some(Naming::Copy) => "The copy's name",
                _ => "Its name",
            };
            for (i, (label, id)) in [(what, NAME), ("What it is for", ABOUT)].iter().enumerate() {
                s.text(Rect::new(r.x, y, r.w, 18.0), *label, Face::Small, MUTED);
                let f = Rect::new(r.x, y + 20.0, r.w, 32.0);
                s.field(f, m.form.get(i), "", m.form.focus == Some(i), false);
                s.hit(f, *id);
                y += 62.0;
            }
            let all = [
                ("Save".to_string(), SAVE_NAME, false, Tone::Good),
                ("Cancel".to_string(), CANCEL, false, Tone::Plain),
            ];
            return self.buttons(s, r, y + 4.0, &all);
        }
        y += s.wrap(r.x, y, r.w, &p.name, Face::Title, TEXT) + 4.0;
        let used = match p.active {
            true => "The plan in use: what is changed counts at once",
            false => "Not in use: what is changed counts when it is",
        };
        let color = if p.active { ACCENT } else { MUTED };
        y += s.wrap(r.x, y, r.w, used, Face::Wrap, color) + 8.0;
        y += s.wrap(r.x, y, r.w, m.about(), Face::Wrap, MUTED) + 12.0;
        let mut all = Vec::new();
        let plain = |l: &str, id| (l.to_string(), id, false, Tone::Plain);
        if !p.active {
            all.push(("Use this plan".to_string(), USE, false, Tone::Good));
        }
        all.push(plain("Rename", RENAME));
        all.push(plain("Duplicate", DUPLICATE));
        all.push(plain("Save as a file", EXPORT));
        let armed = |label: &str, id| match m.armed.is(id) {
            true => ("Click again".to_string(), id, false, Tone::Danger),
            false => plain(label, id),
        };
        if powerplan::of_windows(&p.guid) {
            all.push(armed("As Windows made it", RESET));
        }
        if m.back {
            all.push(plain("Put back", PUT_BACK));
        }
        if !p.active {
            all.push(armed("Delete", DELETE));
        }
        y = self.buttons(s, r, y, &all) + 14.0;
        if m.back {
            let says = "Put back: as it was before you first changed it here.";
            y += s.wrap(r.x, y, r.w, says, Face::Wrap, FAINT) + 10.0;
        }
        let changed: usize = m
            .sections()
            .unwrap_or_default()
            .iter()
            .flat_map(|s| &s.items)
            .filter(|i| model::changed(i, m.battery))
            .count();
        let says = match changed {
            0 => "Every setting is as Windows has it for a plan of this kind.".to_string(),
            n => format!(
                "{n} settings aren't as Windows has them for a plan of this kind: the ones with \
                 a dot."
            ),
        };
        y += s.wrap(r.x, y, r.w, &says, Face::Wrap, MUTED) + 10.0;
        let keys = "Up and Down choose a setting, Enter changes it, Ctrl+Z takes it back. Click \
                    a plan's name to come back here.";
        y + s.wrap(r.x, y, r.w, keys, Face::Wrap, FAINT)
    }

    /// A setting's name and what Windows says about it; returns where it ends.
    fn draw_about(&self, s: &mut Scene<'_>, r: Rect, i: &Item) -> f32 {
        let m = &self.list.source;
        let mut y = r.y;
        y += s.wrap(r.x, y, r.w, &i.name, Face::Title, TEXT) + 3.0;
        let of = |s: &&Section| s.items.first().is_some_and(|f| f.group == i.group);
        let section = m.sections().and_then(|s| s.iter().find(of));
        let group = section.map_or("", |s| &s.name);
        s.text(Rect::new(r.x, y, r.w, 16.0), group, Face::Small, FAINT);
        y += 22.0;
        if !i.about.eq_ignore_ascii_case(&i.name) {
            y += s.wrap(r.x, y, r.w, &i.about, Face::Wrap, MUTED) + 10.0;
        }
        y
    }

    /// The values a side of a setting can have; returns where they end.
    fn draw_value(&self, s: &mut Scene<'_>, r: Rect, mut y: f32, i: &Item, side: usize) -> f32 {
        let m = &self.list.source;
        let now = if side == 1 { i.dc } else { i.ac };
        if m.battery {
            let label = if side == 1 {
                "On battery"
            } else {
                "Plugged in"
            };
            s.text(Rect::new(r.x, y, r.w, 18.0), label, Face::Head, MUTED);
            y += 21.0;
        }
        match &i.kind {
            Kind::Choices(all) => {
                let at = match m.edit {
                    Some(Edit::Choice { side: of, at }) if of == side => Some(at),
                    _ => None,
                };
                // Beside each other where they are short: "Off", "On".
                let wide = all
                    .iter()
                    .map(|c| s.width(c, Face::Body))
                    .fold(0.0, f32::max);
                let across = if wide + 24.0 < r.w / 2.0 - 4.0 { 2 } else { 1 };
                let w = (r.w - 6.0 * (across - 1) as f32) / across as f32;
                for (c, name) in all.iter().enumerate() {
                    let id = PICK + 100 * side + c;
                    let x = r.x + (c % across) as f32 * (w + 6.0);
                    let at_y = y + (c / across) as f32 * 29.0;
                    let plate = Rect::new(x, at_y, w, 27.0);
                    let fill = match (c as u32 == now, s.hot(id)) {
                        (true, _) => SELECTED,
                        (_, true) => CARD_HOVER,
                        _ => CARD,
                    };
                    s.fill(plate, 7.0, fill);
                    if at == Some(c) {
                        s.out.push(Shape::Edge(plate.inset(0.5, 0.5), 6.5, ACCENT));
                    }
                    let t = Rect::new(x + 10.0, at_y, w - 14.0, 27.0);
                    let color = if c as u32 == now { TEXT } else { MUTED };
                    s.text(t, name, Face::Body, color);
                    s.hit(plate, id);
                }
                y + all.len().div_ceil(across) as f32 * 29.0 + 6.0
            }
            Kind::Range {
                least, most, unit, ..
            } => {
                let f = Rect::new(r.x, y, r.w - 80.0, 32.0);
                let (text, focus, fresh) = match &m.edit {
                    Some(Edit::Range {
                        side: of,
                        text,
                        fresh,
                    }) if *of == side => (text.0.clone(), true, *fresh),
                    _ => (value_text(i, now), false, false),
                };
                s.field(f, &text, "", focus, fresh);
                s.hit(f, WRITE + side);
                for (n, (glyph, id)) in [("\u{2212}", DOWN), ("+", UP)].iter().enumerate() {
                    let b = Rect::new(f.right() + 8.0 + n as f32 * 38.0, y, 34.0, 32.0);
                    s.button(b, glyph, id + side, false, Tone::Plain);
                }
                y += 36.0;
                let text = match (*most, unit.as_str()) {
                    (u32::MAX, "Seconds") => "Such as 90 s, 10 min, 2 h, or never".to_string(),
                    (u32::MAX, u) => u.to_string(),
                    (most, "%") => format!("{least} to {most}%"),
                    (most, u) => format!("{least} to {most} {u}"),
                };
                s.text(Rect::new(r.x, y, r.w, 16.0), text, Face::Small, FAINT);
                y + 22.0
            }
        }
    }

    fn draw_setting(&self, s: &mut Scene<'_>, r: Rect, i: &Item) -> f32 {
        let m = &self.list.source;
        let mut y = self.draw_about(s, r, i);
        let sides = if m.battery { 2 } else { 1 };
        for side in 0..sides {
            y = self.draw_value(s, r, y, i, side);
        }
        for side in 0..sides {
            let v = if side == 1 { i.dc } else { i.ac };
            if let Some(w) = model::warning(key(i), side == 1, v) {
                y += s.wrap(r.x, y, r.w, w, Face::Wrap, AMBER) + 8.0;
                break;
            }
        }
        if let Some((ac, dc)) = i.usual {
            let text = match m.battery && ac != dc {
                true => format!(
                    "Windows has {}, on battery {}",
                    value_text(i, ac),
                    value_text(i, dc)
                ),
                false => format!("Windows has {}", value_text(i, ac)),
            };
            let other = model::changed(i, m.battery);
            let label = "Back to that";
            let w = if other { s.button_w(label) } else { 0.0 };
            let t = Rect::new(r.x, y, (r.w - w - 6.0).max(0.0), 28.0);
            s.text(t, text, Face::Small, MUTED);
            if other {
                let b = Rect::new(r.right() - w, y, w, 28.0);
                s.button(b, label, USUAL, false, Tone::Plain);
            }
            y += 34.0;
        }
        if let Some((first, p)) = model::plain(i) {
            let says = format!("{first}{}", p.what);
            y += s.wrap(r.x, y, r.w, &says, Face::Wrap, TEXT) + 6.0;
            for (label, text) in [("For games", p.gaming), ("For quiet", p.quiet)] {
                let says = format!("{label}: {text}.");
                y += s.wrap(r.x, y, r.w, &says, Face::Wrap, MUTED) + 3.0;
            }
            if !p.note.is_empty() {
                y += 3.0 + s.wrap(r.x, y + 3.0, r.w, p.note, Face::Wrap, AMBER);
            }
            y += 10.0;
        }
        // What it is called, and whether Windows shows it.
        let id = powerplan::id_text(&i.id);
        s.text(Rect::new(r.x, y, r.w - 34.0, 22.0), id, Face::Small, FAINT);
        let b = Rect::new(r.right() - 28.0, y - 2.0, 28.0, 26.0);
        if s.hot(COPY_ID) {
            s.fill(b, 7.0, CARD_HOVER);
        }
        s.text(b, "\u{E8C8}", Face::Glyph, MUTED);
        s.hit(b, COPY_ID);
        y += 28.0;
        let (text, label) = match i.hidden {
            true => ("Hidden in Windows' own window", "Show it"),
            false => ("Shown in Windows' own window", "Hide it"),
        };
        let w = s.button_w(label) + 18.0;
        let t = Rect::new(r.x, y, (r.w - w - 6.0).max(0.0), 28.0);
        s.text(t, text, Face::Small, MUTED);
        let b = Rect::new(r.right() - w, y, w, 28.0);
        s.button(b, "", HIDE, false, Tone::Plain);
        s.text(
            Rect::new(b.x + 6.0, b.y, 20.0, b.h),
            "\u{E7EF}",
            Face::Glyph,
            MUTED,
        );
        s.text(
            Rect::new(b.x + 26.0, b.y, b.w - 30.0, b.h),
            label,
            Face::Strong,
            TEXT,
        );
        y + 28.0
    }

    fn draw_difference(&self, s: &mut Scene<'_>, r: Rect, i: &Item) -> f32 {
        let m = &self.list.source;
        let Some(plans) = m.comparison() else {
            return r.y;
        };
        let mut y = self.draw_about(s, r, i);
        let value =
            |p: &[Section]| -> Option<(u32, u32)> { model::find(p, key(i)).map(|i| (i.ac, i.dc)) };
        for (g, p) in m.compared.iter().zip(&plans) {
            let t = Rect::new(r.x, y, r.w * 0.5, 22.0);
            s.text(t, m.name_of(g), Face::Body, MUTED);
            let text = value(p).map_or("\u{2014}".into(), |(ac, dc)| match m.battery {
                true => format!("{} / {}", value_text(i, ac), value_text(i, dc)),
                false => value_text(i, ac),
            });
            let t = Rect::new(r.x + r.w * 0.5, y, r.w * 0.5, 22.0);
            s.text(t, text, Face::BodyR, TEXT);
            y += 22.0;
        }
        y += 10.0;
        let of_group = |k: Key| k.0 == i.group;
        let pairs = |differ: &dyn Fn(usize, usize) -> bool| -> Vec<(usize, usize)> {
            let n = plans.len();
            let all = (0..n).flat_map(|a| (0..n).map(move |b| (a, b)));
            all.filter(|&(a, b)| a != b && differ(a, b)).collect()
        };
        let one = pairs(&|a, b| value(plans[a]) != value(plans[b]));
        let group = pairs(&|a, b| {
            let all = model::copying(plans[a], plans[b], |i| of_group(key(i)));
            all.iter().any(|v| m.battery || !v.battery)
        });
        for (title, all, base) in [
            ("Copy this setting", &one, COPY_ONE),
            ("Copy the whole group", &group, COPY_GROUP),
        ] {
            if all.is_empty() {
                continue;
            }
            s.text(Rect::new(r.x, y, r.w, 18.0), title, Face::Head, MUTED);
            y += 22.0;
            for (a, b) in all {
                let name = |n: usize| m.name_of(&m.compared[n]);
                let label = format!("{} \u{2192} {}", name(*a), name(*b));
                let at = Rect::new(r.x, y, r.w, 28.0);
                s.button(at, &label, base + 3 * a + b, false, Tone::Plain);
                y += 32.0;
            }
            y += 6.0;
        }
        let says = "Copied into the second one; it can be taken back.";
        y + s.wrap(r.x, y, r.w, says, Face::Wrap, FAINT)
    }

    /// How the processor does now.
    fn draw_readout(&self, s: &mut Scene<'_>, r: Rect) {
        let o = self.list.source.readout.unwrap_or_default();
        let ghz = |v: Option<f64>| v.map(|v| format!("{:.2} GHz", v / 1000.0));
        let parked = o.parked.map(|(n, of)| match n {
            0 => "none".to_string(),
            n => format!("{n} of {of}"),
        });
        let lines = [
            ("Average clock", ghz(o.clock)),
            ("Fastest core", ghz(o.fastest)),
            ("Of its base speed", o.speed.map(|v| format!("{v:.0}%"))),
            ("Parked cores", parked),
            ("Package power", o.watts.map(|w| format!("{w:.0} W"))),
        ];
        s.fill(Rect::new(r.x, r.y, r.w, 1.0), 0.0, BORDER);
        let mut y = r.y + 8.0;
        s.text(
            Rect::new(r.x, y, r.w, 18.0),
            "The processor now",
            Face::Head,
            MUTED,
        );
        y += 20.0;
        for (label, value) in lines {
            s.text(Rect::new(r.x, y, r.w, 18.0), label, Face::Small, FAINT);
            let said = value.unwrap_or_else(|| "not said".into());
            s.text(Rect::new(r.x, y, r.w, 18.0), said, Face::SmallR, TEXT);
            y += 18.0;
        }
    }

    /// All of it; for the lists, only what is above them.
    fn all(&self, area: Rect, hover: Option<usize>) -> Vec<Shape> {
        let mut s = self.scene(hover);
        self.head(&mut s, area);
        if self.drawn() {
            let p = self.places(area);
            if let Some(g) = p.groups {
                self.draw_groups(&mut s, g);
            }
            self.draw_filter(&mut s, p.filter);
            self.draw_table(&mut s, &p);
            self.draw_pane(&mut s, p.pane);
        }
        s.out
    }

    /// Where the list is, of the tabs that are one.
    fn list_area(&self, area: Rect) -> Rect {
        let top = self.top(area) + 4.0;
        Rect::new(area.x, area.y + top, area.w, area.h - top)
    }

    /// Chooses another line and brings it into view.
    fn step(&mut self, by: isize, area: Rect) {
        let m = &mut self.list.source;
        let lines = m.lines();
        let keys: Vec<(usize, Key)> = lines
            .iter()
            .enumerate()
            .filter_map(|(n, l)| Some((n, m.at(*l).map(|(_, i)| key(i))?)))
            .collect();
        if keys.is_empty() {
            return;
        }
        let now = keys.iter().position(|(_, k)| Some(*k) == m.selected);
        let last = keys.len() as isize - 1;
        let to = match now {
            Some(n) => (n as isize).saturating_add(by).clamp(0, last),
            None if by > 0 => 0,
            None => last,
        };
        let (n, k) = keys[to as usize];
        m.selected = Some(k);
        m.edit = None;
        m.naming = None;
        m.attend();
        self.pane_scroll = 0.0;
        let tops: f32 = lines[..n].iter().map(Self::line_h).sum();
        let h = self.places(area).body.h;
        // With the group's name over it.
        let least = tops + LINE_H + 8.0 - h;
        let most = if n == 1 { 0.0 } else { tops };
        self.scroll = self.scroll.clamp(least.max(0.0).min(most), most);
    }

    fn clamp(&mut self, area: Rect) {
        self.scroll = self.scroll.clamp(0.0, self.far(area));
    }

    /// What the table shows: when it is something else, it starts from its top.
    fn shows(&self) -> (Tab, Option<GUID>, Option<GUID>, String, bool, bool, bool) {
        let m = &self.list.source;
        (
            m.tab,
            m.plan,
            m.filter.group,
            m.find.0.clone(),
            m.filter.changed,
            m.filter.hidden,
            m.only_different,
        )
    }

    fn keep_place<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.shows();
        let chosen = (self.list.source.selected, self.list.source.plan);
        let t = f(self);
        let after = self.shows();
        // Another plan: the same place, to look at both in turn.
        let same = |s: &(Tab, Option<GUID>, Option<GUID>, String, bool, bool, bool)| {
            (s.0, s.2, s.3.clone(), s.4, s.5, s.6)
        };
        if same(&before) != same(&after) {
            self.scroll = 0.0;
        }
        if chosen != (self.list.source.selected, self.list.source.plan) {
            self.pane_scroll = 0.0;
        }
        // There may be less of it now.
        self.pane_scroll = self.pane_scroll.min(self.pane_far.get());
        t
    }
}

impl Page for PlansPage {
    fn window(&mut self, win: Win) {
        self.list.window(win);
    }

    fn refresh(&mut self) {
        self.list.refresh();
    }

    fn woke(&mut self) -> Note {
        self.keep_place(|p| p.list.woke())
    }

    fn settle(&mut self) {
        self.list.source.settle();
        self.list.reload();
    }

    fn busy(&self) -> bool {
        self.list.busy()
    }

    fn height(&self, area: Rect) -> f32 {
        match self.drawn() {
            true => 0.0, // the table scrolls by itself
            false => {
                let a = self.list_area(area);
                a.y - area.y + self.list.height(a)
            }
        }
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.mouse.set((x, y));
        let found = match &*self.seen.borrow() {
            Some((of, shapes)) if *of == area => at(shapes, x, y),
            _ => at(&self.all(area, None), x, y),
        };
        match (found, self.drawn()) {
            (None, false) => self.list.hit(self.list_area(area), x, y),
            (found, _) => found,
        }
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let shapes = self.all(area, None);
        let list = self.list_area(area);
        let end = if self.drawn() { area.bottom() } else { list.y };
        let own = Rect::new(area.x, area.y, area.w, end - area.y);
        let mut v = crow_ui::stops::find(own, |x, y| at(&shapes, x, y));
        if !self.drawn() {
            v.extend(self.list.stops(list));
        }
        v
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.keep_place(|p| p.list.click(hit, win))
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.keep_place(|p| p.list.typed(c))
    }

    fn pasted(&mut self, text: &str) {
        self.keep_place(|p| p.list.pasted(text));
    }

    fn key(&mut self, vk: u16, area: Rect) -> bool {
        if !self.drawn() || self.list.source.naming.is_some() {
            return false;
        }
        let page = (self.places(area).body.h / LINE_H) as isize - 1;
        let by = match vk {
            v if v == VK_DOWN.0 => 1,
            v if v == VK_UP.0 => -1,
            v if v == VK_NEXT.0 => page,
            v if v == VK_PRIOR.0 => -page,
            v if v == VK_HOME.0 => -9999,
            v if v == VK_END.0 => 9999,
            _ => return false,
        };
        // While a value is being set, the arrows go through what it can be.
        if by.abs() == 1 && self.list.source.nudge(by as i32) {
            return true;
        }
        self.step(by, area);
        true
    }

    fn wheel(&mut self, notches: f32, area: Rect) -> bool {
        if !self.drawn() {
            return false;
        }
        let (x, y) = self.mouse.get();
        let by = crow_win32::wheel::by(notches, LINE_H * 3.0, self.places(area).pane.h);
        if self.places(area).pane.contains(x, y) {
            self.pane_scroll = (self.pane_scroll - by).clamp(0.0, self.pane_far.get());
        } else {
            self.scroll -= by;
            self.clamp(area);
        }
        true
    }

    fn tick(&mut self) -> Note {
        self.list.tick()
    }

    fn ticking(&self) -> bool {
        self.list.ticking()
    }

    fn minimized(&self) {
        self.list.minimized();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        let shapes = self.all(area, hover);
        paint(c, &self.st, &shapes);
        *self.seen.borrow_mut() = Some((area, shapes));
        if !self.drawn() {
            ListPage::draw(&self.list, c, r, self.list_area(area), view, hover);
        }
    }
}
