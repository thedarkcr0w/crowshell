//! A small glass context menu (dock apps and clock, Files items).
//!
//! Its own window and handler. The dock puts a [`Request`] into the shared [`Mailbox`] and
//! posts [`SHOW`]; the menu posts [`PICKED`] back to the dock with the item id in `wparam`,
//! or [`GONE`] when it closed without a pick. Neither side calls into the other, so neither
//! handler can be re-entered. The menu takes focus while open and closes on a pick, Esc, or a
//! click anywhere else.
//!
//! Submenus open beside their entry, in the same window (it grows to hold them): resting on
//! the entry, a click, or the right arrow key.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crow_theme::*;

pub const SHOW: u32 = WM_APP + 30;
/// Posted to the requesting window: `wparam` = the picked item's id.
pub const PICKED: u32 = WM_APP + 31;
const FRAME: u32 = WM_APP + 32;
/// Posted to the requesting window when the menu closed without a pick (Esc, a click
/// elsewhere, another window taking the keyboard, Alt+F4): once for each [`SHOW`] that
/// showed it, and never after a [`PICKED`].
pub const GONE: u32 = WM_APP + 33;
/// Resting on an entry opens its submenu, or closes another one's.
const T_SUB: usize = 1;
const SUB_MS: u32 = 170;

const WIDTH: f32 = 236.0;
const MAX_WIDTH: f32 = 380.0;
const PAD: f32 = 6.0;
const ITEM_H: f32 = 34.0;
const HEADER_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
const RADIUS: f32 = 14.0;
const MARGIN: f32 = 20.0;
/// The pin at the end of a file.
const PIN_W: f32 = 34.0;

/// A small picture in an entry.
#[derive(Clone)]
pub struct Picture(pub Rc<Image>);

impl core::fmt::Debug for Picture {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Picture")
    }
}

/// Makes the entries of an [`Entry::Folder`].
#[derive(Clone)]
pub struct Fill(pub Rc<dyn Fn(usize) -> Vec<Entry>>);

impl core::fmt::Debug for Fill {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Fill")
    }
}

#[derive(Clone, Debug)]
pub enum Entry {
    Header(String),
    Item {
        id: usize,
        glyph: char,
        label: String,
        danger: bool,
    },
    /// An item with a picture of its own, a mark, or that cannot be picked now.
    Rich {
        id: usize,
        glyph: char,
        picture: Option<Picture>,
        label: String,
        checked: bool,
        enabled: bool,
    },
    /// A file, with a pin at its end that can be clicked by itself.
    Pinnable {
        id: usize,
        /// What is picked by the pin.
        pin: usize,
        pinned: bool,
        picture: Option<Picture>,
        label: String,
    },
    /// Opens a menu of its own, of entries made when it opens, from its key.
    Folder {
        key: usize,
        fill: Fill,
        picture: Option<Picture>,
        label: String,
    },
    /// Opens a menu of its own.
    Sub {
        glyph: char,
        picture: Option<Picture>,
        label: String,
        entries: Vec<Entry>,
    },
    Separator,
    /// Nothing that is seen: letters that pick an entry when they are typed one after the
    /// other ("uu"), for a menu whose letters people know by heart.
    Letters(&'static [(&'static str, usize)]),
}

/// Where the menu goes relative to `Request::at` (virtual-screen pixels).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// Centered above the point (for the dock).
    Above,
    /// Centered below, to the right or to the left of the point (for a dock on another edge).
    Below,
    RightOf,
    LeftOf,
    /// Top-left corner at the point, flipped to stay on its display (context menus).
    AtCursor,
}

/// What to show, where, and who gets the pick.
pub struct Request {
    pub entries: Vec<Entry>,
    pub at: (i32, i32),
    pub placement: Placement,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

impl Entry {
    fn height(&self) -> f32 {
        match self {
            Entry::Header(_) => HEADER_H,
            Entry::Item { .. }
            | Entry::Rich { .. }
            | Entry::Pinnable { .. }
            | Entry::Folder { .. }
            | Entry::Sub { .. } => ITEM_H,
            Entry::Separator => SEP_H,
            Entry::Letters(_) => 0.0,
        }
    }

    /// What is written on it, where it can be chosen.
    fn name(&self) -> Option<&str> {
        match self {
            _ if !self.live() => None,
            Entry::Item { label, .. }
            | Entry::Rich { label, .. }
            | Entry::Pinnable { label, .. }
            | Entry::Folder { label, .. }
            | Entry::Sub { label, .. } => Some(label),
            _ => None,
        }
    }

    /// Can be hovered and chosen.
    fn live(&self) -> bool {
        match self {
            Entry::Item { .. }
            | Entry::Sub { .. }
            | Entry::Pinnable { .. }
            | Entry::Folder { .. } => true,
            Entry::Rich { enabled, .. } => *enabled,
            Entry::Header(_) | Entry::Separator | Entry::Letters(_) => false,
        }
    }
}

/// One open menu: the first, or a submenu. Lengths are DIPs from the first one's top left.
struct Level {
    entries: Vec<Entry>,
    at: (f32, f32),
    w: f32,
    hover: Option<usize>,
    /// The entry whose submenu is the next level.
    open: Option<usize>,
}

/// What typing a letter does.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    Nothing,
    Hover(usize),
    Pick(usize),
}

/// What a letter does in a menu where `typed` was typed before (which is what counts next
/// time): the letters known by heart, or else the entries that begin with it, as in Windows'
/// menus. What can't be undone is only shown, for Enter.
fn type_letter(entries: &[Entry], hover: Option<usize>, typed: &mut String, c: char) -> Typed {
    let c = c.to_lowercase().next().unwrap_or(c);
    let letters = entries.iter().find_map(|e| match e {
        Entry::Letters(l) => Some(*l),
        _ => None,
    });
    let with = |id: usize| {
        entries
            .iter()
            .position(|e| matches!(e, Entry::Item { id: i, .. } if *i == id))
    };
    typed.push(c);
    let all = letters.unwrap_or_default();
    if let Some(i) = all.iter().find(|l| l.0 == typed).and_then(|l| with(l.1)) {
        return Typed::Pick(i);
    }
    let begun = all.iter().find(|l| l.0.starts_with(typed.as_str()));
    if let Some(i) = begun.and_then(|l| with(l.1)) {
        return Typed::Hover(i);
    }
    typed.clear();
    let begins = |e: &Entry| {
        let name = e.name().and_then(|n| n.chars().next());
        name.is_some_and(|n| n.to_lowercase().eq(std::iter::once(c)))
    };
    let found: Vec<usize> = (0..entries.len())
        .filter(|i| begins(&entries[*i]))
        .collect();
    match found[..] {
        [] => Typed::Nothing,
        [one] if !matches!(entries[one], Entry::Item { danger: true, .. }) => Typed::Pick(one),
        [first, ..] => {
            let next = found.iter().find(|i| hover.is_some_and(|h| **i > h));
            Typed::Hover(next.copied().unwrap_or(first))
        }
    }
}

impl Level {
    fn h(&self) -> f32 {
        2.0 * PAD + self.entries.iter().map(Entry::height).sum::<f32>()
    }

    fn rect(&self) -> Rect {
        Rect::new(self.at.0, self.at.1, self.w, self.h())
    }

    fn rows(&self) -> Vec<Rect> {
        let mut y = self.at.1 + PAD;
        self.entries
            .iter()
            .map(|e| {
                let r = Rect::new(self.at.0 + PAD, y, self.w - 2.0 * PAD, e.height());
                y += e.height();
                r
            })
            .collect()
    }

    fn at_point(&self, x: f32, y: f32) -> Option<usize> {
        self.rows()
            .iter()
            .zip(&self.entries)
            .position(|(r, e)| e.live() && r.contains(x, y))
    }
}

pub struct Menu {
    mailbox: Mailbox,
    renderer: Renderer,
    label: TextStyle,
    header: TextStyle,
    key: TextStyle,
    glyph: TextStyle,
    arrow: TextStyle,
    surface: Option<LayeredSurface>,
    levels: Vec<Level>,
    reply_to: Option<Win>,
    /// The pointer is on the pin of the entry it is on.
    on_pin: bool,
    /// The letters typed so far ([`Entry::Letters`]).
    typed: String,
    rect: Option<PxRect>,
    /// The first level's top left, and the part of the display menus stay in, in pixels.
    origin: (i32, i32),
    work: Option<PxRect>,
    visible: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// How high the highest of a menu and its submenus is.
fn longest(entries: &[Entry]) -> f32 {
    let subs = entries.iter().map(|e| match e {
        Entry::Sub { entries, .. } => longest(entries),
        _ => 0.0,
    });
    let own = entries.iter().map(Entry::height).sum::<f32>() + 2.0 * PAD;
    subs.fold(own, f32::max)
}

/// The dpi something so many DIPs high is drawn at in `room` pixels: `dpi`, or as much less as
/// it has to be, but never too small to read.
fn fitting(high: f32, room: i32, dpi: u32) -> u32 {
    let fits = (room.max(0) as f32 * dpi::BASE_DPI as f32 / high.max(1.0)).floor() as u32;
    fits.clamp(dpi / 2, dpi)
}

impl Menu {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            label: renderer.text_style(FONT, 12.5, N, Align::Leading)?,
            header: renderer.text_style(FONT, 11.5, S, Align::Leading)?,
            key: renderer.text_style(FONT, 11.5, N, Align::Trailing)?,
            glyph: renderer.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            arrow: renderer.text_style(FONT_ICONS, 9.0, N, Align::Center)?,
            renderer,
            mailbox,
            surface: None,
            levels: Vec::new(),
            reply_to: None,
            on_pin: false,
            typed: String::new(),
            rect: None,
            origin: (0, 0),
            work: None,
            visible: false,
            frame_pending: false,
        })
    }

    /// A menu of these entries.
    fn level(&self, entries: Vec<Entry>, at: (f32, f32)) -> Level {
        let w = entries
            .iter()
            .map(|e| match e {
                Entry::Item { label, .. } | Entry::Rich { label, .. } => {
                    let keys = if label.contains('\t') { 24.0 } else { 0.0 };
                    self.renderer.measure(&utf16(label), &self.label) + 2.0 * PAD + 56.0 + keys
                }
                Entry::Sub { label, .. }
                | Entry::Pinnable { label, .. }
                | Entry::Folder { label, .. } => {
                    self.renderer.measure(&utf16(label), &self.label) + 2.0 * PAD + 76.0
                }
                _ => 0.0,
            })
            .fold(WIDTH, f32::max)
            .min(MAX_WIDTH)
            .ceil();
        Level {
            entries,
            at,
            w,
            hover: None,
            open: None,
        }
    }

    /// Everything that is open, in DIPs from the first level's top left.
    fn bounds(&self) -> Rect {
        self.levels
            .iter()
            .map(Level::rect)
            .reduce(|a, b| {
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                Rect::new(
                    x,
                    y,
                    a.right().max(b.right()) - x,
                    a.bottom().max(b.bottom()) - y,
                )
            })
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }

    /// Sizes the window to everything that is open.
    fn fit(&mut self, win: Win) {
        let d = win.dpi();
        let b = self.bounds();
        let left = self.origin.0 + dpi::to_px(b.x - MARGIN, d);
        let top = self.origin.1 + dpi::to_px(b.y - MARGIN, d);
        self.rect = Some(PxRect {
            left,
            top,
            right: left + dpi::to_px(b.w + 2.0 * MARGIN, d),
            bottom: top + dpi::to_px(b.h + 2.0 * MARGIN, d),
        });
    }

    /// The level and entry at a point; `None` outside every menu.
    fn find(&self, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        let l = (0..self.levels.len())
            .rev()
            .find(|&l| self.levels[l].rect().contains(x, y))?;
        Some((l, self.levels[l].at_point(x, y)))
    }

    /// Opens the submenu of entry `i` of level `l` (closing others), or closes submenus when
    /// it has none.
    fn open_sub(&mut self, win: Win, l: usize, i: usize) {
        let Some(level) = self.levels.get(l) else {
            return;
        };
        if level.open == Some(i) && self.levels.len() > l + 1 {
            return;
        }
        let sub = match level.entries.get(i) {
            Some(Entry::Sub { entries, .. }) => Some(entries.clone()),
            Some(Entry::Folder { key, fill, .. }) => Some((fill.0)(*key)),
            _ => None,
        };
        let Some(level) = self.levels.get(l) else {
            return;
        };
        let parent = level.rect();
        let row_y = level.rows().get(i).map_or(parent.y, |r| r.y);
        self.levels.truncate(l + 1);
        self.levels[l].open = None;
        if let Some(entries) = sub {
            let d = win.dpi();
            let mut child = self.level(entries, (parent.right() - 5.0, row_y - PAD));
            if let Some(work) = self.work {
                let px = |v: f32| dpi::to_px(v, d);
                if self.origin.0 + px(child.at.0 + child.w) > work.right {
                    child.at.0 = parent.x - child.w + 5.0;
                }
                let over = self.origin.1 + px(child.at.1 + child.h()) - work.bottom;
                if over > 0 {
                    child.at.1 -= dpi::to_dips(over, d);
                }
                let above = work.top - (self.origin.1 + px(child.at.1));
                if above > 0 {
                    child.at.1 += dpi::to_dips(above, d);
                }
            }
            self.levels[l].open = Some(i);
            self.levels.push(child);
        }
        self.fit(win);
        self.render(win);
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        let (x, y) = req.at;
        self.work = crow_win32::monitor::containing(x, y).map(|m| m.work);
        // As its display is drawn, or smaller where the display is too small for it.
        let own = crow_win32::monitor::dpi_at(x, y);
        let room = match (self.work, req.placement) {
            (Some(a), Placement::Above) => y - a.top,
            (Some(a), Placement::Below) => a.bottom - y,
            (Some(a), _) => a.height(),
            (None, _) => i32::MAX,
        };
        win.draw_at(fitting(longest(&req.entries), room, own));
        self.levels = vec![self.level(req.entries, (0.0, 0.0))];
        self.reply_to = Some(req.reply_to);
        self.typed.clear();
        let d = win.dpi();
        let w = dpi::to_px(self.levels[0].w, d);
        let h = dpi::to_px(self.levels[0].h(), d);
        // On the display, where it is smaller than it.
        let keep = |at: i32, len: i32, from: i32, to: i32| {
            if len <= to - from {
                at.clamp(from, to - len)
            } else {
                at
            }
        };
        let across = |at: i32| self.work.map_or(at, |a| keep(at, w, a.left, a.right));
        let down = |at: i32| self.work.map_or(at, |a| keep(at, h, a.top, a.bottom));
        self.origin = match (req.placement, self.work) {
            (Placement::Above, _) => (across(x - w / 2), y - h),
            (Placement::Below, _) => (across(x - w / 2), y),
            (Placement::RightOf, _) => (x, down(y - h / 2)),
            (Placement::LeftOf, _) => (x - w, down(y - h / 2)),
            (Placement::AtCursor, Some(work)) => {
                // Upward and leftward where it would leave the display.
                let up = y + h > work.bottom;
                let left = x + w > work.right;
                let top = if up { (y - h).max(work.top) } else { y };
                (if left { x - w } else { x }, top)
            }
            (Placement::AtCursor, None) => (x, y),
        };
        self.fit(win);
        self.visible = true;
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("menu activation refused (foreground lock)");
        }
    }

    /// Closes it without a pick.
    fn hide(&mut self, win: Win) {
        self.close(win, None);
    }

    /// Closes it, and tells what was picked, or that it went.
    fn close(&mut self, win: Win, picked: Option<usize>) {
        if self.visible {
            self.visible = false;
            win.kill_timer(T_SUB);
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            if let Some(to) = self.reply_to {
                match picked {
                    Some(id) => to.post(PICKED, id, 0),
                    None => to.post(GONE, 0, 0),
                }
            }
        }
    }

    fn pick(&mut self, win: Win, l: usize, i: usize) {
        match self.levels.get(l).and_then(|x| x.entries.get(i)) {
            Some(Entry::Pinnable { id, pin, .. }) => {
                let id = if self.on_pin { *pin } else { *id };
                self.close(win, Some(id));
            }
            Some(Entry::Item { id, .. } | Entry::Rich { id, .. }) => {
                let id = *id;
                self.close(win, Some(id));
            }
            Some(Entry::Sub { .. } | Entry::Folder { .. }) => self.open_sub(win, l, i),
            _ => {}
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("menu draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let b = self.bounds();
        let (dx, dy) = (MARGIN - b.x, MARGIN - b.y);
        for l in &self.levels {
            self.draw_level(c, l, dx, dy);
        }
    }

    fn draw_level(&self, c: &mut Canvas<'_>, l: &Level, dx: f32, dy: f32) {
        let panel = l.rect().offset(dx, dy);
        c.shadow(panel, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(panel, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(panel.x + 1.0, panel.y + 1.0, panel.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(panel.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        for (i, (e, r)) in l.entries.iter().zip(l.rows()).enumerate() {
            let r = r.offset(dx, dy);
            let lit = l.hover == Some(i) || l.open == Some(i);
            match e {
                Entry::Header(t) => {
                    c.text(&utf16(t), &self.header, r.inset(10.0, 0.0), MUTED);
                }
                Entry::Letters(_) => {}
                Entry::Separator => {
                    c.fill_rect(
                        Rect::new(r.x + 8.0, r.y + r.h / 2.0, r.w - 16.0, 1.0),
                        BORDER.with_alpha(0.10),
                    );
                }
                Entry::Item {
                    glyph,
                    label,
                    danger,
                    ..
                } => {
                    if lit {
                        let bg = if *danger {
                            RED.with_alpha(0.85)
                        } else {
                            CARD_HOVER
                        };
                        c.fill_round_rect(r, 9.0, bg);
                    }
                    let color = if *danger && !lit { RED } else { TEXT };
                    self.draw_entry(c, r, *glyph, None, label, color);
                }
                Entry::Rich {
                    glyph,
                    picture,
                    label,
                    checked,
                    enabled,
                    ..
                } => {
                    if lit {
                        c.fill_round_rect(r, 9.0, CARD_HOVER);
                    }
                    let color = if *enabled { TEXT } else { FAINT };
                    let glyph = if *checked { '\u{E73E}' } else { *glyph };
                    self.draw_entry(c, r, glyph, picture.as_ref(), label, color);
                }
                Entry::Pinnable {
                    pinned,
                    picture,
                    label,
                    ..
                } => {
                    if lit {
                        c.fill_round_rect(r, 9.0, CARD_HOVER);
                    }
                    let text = Rect::new(r.x, r.y, r.w - PIN_W + 8.0, r.h);
                    self.draw_entry(c, text, '\u{E8A5}', picture.as_ref(), label, TEXT);
                    if lit || *pinned {
                        let at = Rect::new(r.right() - PIN_W, r.y, PIN_W, r.h);
                        let on = lit && self.on_pin;
                        if on {
                            c.fill_round_rect(at.inset(3.0, 4.0), 7.0, CARD_HOVER);
                        }
                        let glyph = if *pinned { "\u{E77A}" } else { "\u{E718}" };
                        let color = if on { TEXT } else { MUTED };
                        c.text(&utf16(glyph), &self.glyph, at, color);
                    }
                }
                Entry::Folder { picture, label, .. } => {
                    if lit {
                        c.fill_round_rect(r, 9.0, CARD_HOVER);
                    }
                    self.draw_entry(c, r, '\u{E8B7}', picture.as_ref(), label, TEXT);
                    let arrow = Rect::new(r.right() - 24.0, r.y, 18.0, r.h);
                    c.text(&utf16("\u{E76C}"), &self.arrow, arrow, MUTED);
                }
                Entry::Sub {
                    glyph,
                    picture,
                    label,
                    ..
                } => {
                    if lit {
                        c.fill_round_rect(r, 9.0, CARD_HOVER);
                    }
                    self.draw_entry(c, r, *glyph, picture.as_ref(), label, TEXT);
                    let arrow = Rect::new(r.right() - 24.0, r.y, 18.0, r.h);
                    c.text(&utf16("\u{E76C}"), &self.arrow, arrow, MUTED);
                }
            }
        }
    }

    fn draw_entry(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        glyph: char,
        picture: Option<&Picture>,
        label: &str,
        color: Color,
    ) {
        let at = Rect::new(r.x + 6.0, r.y, 24.0, r.h);
        match picture {
            Some(Picture(img)) => {
                let pic = Rect::new(at.x + 4.0, at.y + (at.h - 16.0) / 2.0, 16.0, 16.0);
                c.photo(img, pic, 1.0, false);
            }
            None => c.text(&utf16(&glyph.to_string()), &self.glyph, at, color),
        }
        let at = Rect::new(r.x + 36.0, r.y, r.w - 44.0, r.h);
        // What comes after a tab is the key that does the same.
        let (label, key) = label.split_once('\t').unwrap_or((label, ""));
        c.text(&utf16(label), &self.label, at, color);
        if !key.is_empty() {
            c.text(&utf16(key), &self.key, at, FAINT);
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        let b = self.bounds();
        (
            dpi::to_dips(x, d) - MARGIN + b.x,
            dpi::to_dips(y, d) - MARGIN + b.y,
        )
    }
}

impl WindowHandler for Menu {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.hide(win);
                Some(0)
            }
            SHOW => {
                self.show(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_CHAR => {
                let l = self.levels.len().checked_sub(1)?;
                let c = char::from_u32(m.wparam as u32).filter(|c| c.is_alphanumeric())?;
                let last = &self.levels[l];
                match type_letter(&last.entries, last.hover, &mut self.typed, c) {
                    Typed::Nothing => {}
                    Typed::Hover(i) => {
                        self.levels[l].hover = Some(i);
                        self.on_pin = false;
                        self.request_frame(win);
                    }
                    Typed::Pick(i) => {
                        self.levels[l].hover = Some(i);
                        self.on_pin = false;
                        self.pick(win, l, i);
                        if let Some(sub) = self.levels.get_mut(l + 1) {
                            sub.hover = sub.entries.iter().position(Entry::live);
                            self.request_frame(win);
                        }
                    }
                }
                Some(0)
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                let l = self.levels.len().checked_sub(1)?;
                let last = &self.levels[l];
                let live: Vec<usize> = (0..last.entries.len())
                    .filter(|&i| last.entries[i].live())
                    .collect();
                let hover = last.hover;
                if k == VK_ESCAPE.0 || k == VK_LEFT.0 {
                    if l > 0 {
                        self.levels.truncate(l);
                        self.levels[l - 1].open = None;
                        self.fit(win);
                        self.render(win);
                    } else if k == VK_ESCAPE.0 {
                        self.hide(win);
                    }
                } else if k == VK_RETURN.0 {
                    if let Some(i) = hover {
                        self.pick(win, l, i);
                    }
                } else if k == VK_RIGHT.0 {
                    if let Some(i) = hover
                        && matches!(last.entries[i], Entry::Sub { .. } | Entry::Folder { .. })
                    {
                        self.open_sub(win, l, i);
                        if let Some(sub) = self.levels.get_mut(l + 1) {
                            sub.hover = sub.entries.iter().position(Entry::live);
                        }
                        self.request_frame(win);
                    }
                } else if k == VK_DOWN.0 || k == VK_UP.0 {
                    let pos = hover.and_then(|h| live.iter().position(|&i| i == h));
                    let next = match (pos, k == VK_DOWN.0) {
                        (None, true) => live.first().copied(),
                        (None, false) => live.last().copied(),
                        (Some(p), true) => live.get((p + 1) % live.len()).copied(),
                        (Some(p), false) => live.get((p + live.len() - 1) % live.len()).copied(),
                    };
                    self.levels[l].hover = next;
                    self.on_pin = false;
                    self.request_frame(win);
                } else {
                    return None;
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let Some((l, i)) = self.find(x, y) else {
                    return Some(0);
                };
                let level = &self.levels[l];
                let on_pin = i.is_some_and(|i| {
                    matches!(level.entries[i], Entry::Pinnable { .. })
                        && x >= level.rect().right() - PAD - PIN_W
                });
                if on_pin != self.on_pin {
                    self.on_pin = on_pin;
                    self.request_frame(win);
                }
                if self.levels[l].hover != i {
                    self.levels[l].hover = i;
                    // Resting here opens this entry's submenu or closes another's.
                    win.kill_timer(T_SUB);
                    if i.is_some() {
                        win.set_timer(T_SUB, SUB_MS);
                    }
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == T_SUB => {
                win.kill_timer(T_SUB);
                // The deepest level the pointer is on.
                if let Some((x, y)) = crow_win32::monitor::cursor() {
                    let (cx, cy) = win.screen_to_client(x, y);
                    let d = win.dpi();
                    let b = self.bounds();
                    let at = (
                        dpi::to_dips(cx, d) - MARGIN + b.x,
                        dpi::to_dips(cy, d) - MARGIN + b.y,
                    );
                    if let Some((l, Some(i))) = self.find(at.0, at.1) {
                        self.open_sub(win, l, i);
                    }
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.find(x, y) {
                    Some((l, Some(i))) => self.pick(win, l, i),
                    Some((_, None)) => {}
                    None => self.hide(win),
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders a sample app menu (hover on the second item) to a PNG, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<i32> {
    let entries = vec![
        Entry::Header("Brave Browser".into()),
        Entry::Item {
            id: 1,
            glyph: '\u{E710}',
            label: "New window".into(),
            danger: false,
        },
        Entry::Item {
            id: 2,
            glyph: '\u{E718}',
            label: "Pin to dock".into(),
            danger: false,
        },
        Entry::Sub {
            glyph: '\u{E8FD}',
            picture: None,
            label: "Recent".into(),
            entries: vec![
                Entry::Rich {
                    id: 7,
                    glyph: ' ',
                    picture: None,
                    label: "Checked".into(),
                    checked: true,
                    enabled: true,
                },
                Entry::Rich {
                    id: 8,
                    glyph: '\u{E8A5}',
                    picture: None,
                    label: "Not now".into(),
                    checked: false,
                    enabled: false,
                },
            ],
        },
        Entry::Separator,
        Entry::Item {
            id: 3,
            glyph: '\u{E8BB}',
            label: "Close all 2 windows".into(),
            danger: true,
        },
    ];
    snapshot_of(path, entries, Some(3)).map(|()| 0)
}

/// Renders a menu to a PNG, with the submenu of entry `open` open.
pub fn snapshot_of(path: &str, entries: Vec<Entry>, open: Option<usize>) -> crow_win32::Result<()> {
    let mut m = Menu::new(Default::default())?;
    let mut first = m.level(entries, (0.0, 0.0));
    first.hover = first.entries.iter().position(Entry::live);
    first.open = open;
    let sub = open.and_then(|i| match &first.entries[i] {
        Entry::Sub { entries, .. } => Some((first.rows()[i].y, entries.clone())),
        _ => None,
    });
    let at = first.w - 5.0;
    m.levels = vec![first];
    if let Some((y, entries)) = sub {
        let l = m.level(entries, (at, y - PAD));
        m.levels.push(l);
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let b = m.bounds();
    let w = dpi::to_px(b.w + 2.0 * MARGIN, d) as u32;
    let h = dpi::to_px(b.h + 2.0 * MARGIN, d) as u32;
    m.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        m.draw(c);
    })?;
    println!("menu snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: usize, label: &str) -> Entry {
        Entry::Item {
            id,
            glyph: ' ',
            label: label.into(),
            danger: label == "Delete",
        }
    }

    /// Writes down what the menu tells its owner.
    struct Told(Rc<RefCell<Vec<(u32, usize)>>>);

    impl WindowHandler for Told {
        fn on_message(&mut self, _: Win, m: Msg) -> Option<isize> {
            if m.id != PICKED && m.id != GONE {
                return None;
            }
            self.0.borrow_mut().push((m.id, m.wparam));
            Some(0)
        }
    }

    #[test]
    fn the_menu_tells_when_it_goes() {
        use crow_win32::{Window, WindowClass, WindowKind, WindowOptions};
        crow_win32::window::keep_hidden(); // nothing is seen, nothing takes the keyboard
        let class = WindowClass::register("CrowShell.MenuTest").unwrap();
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let told = Rc::new(RefCell::new(Vec::new()));
        let owner = Window::create(&class, &opts, Box::new(Told(told.clone()))).unwrap();
        let mailbox: Mailbox = Default::default();
        let menu = Menu::new(mailbox.clone()).unwrap();
        let menu = Window::create(&class, &opts, Box::new(menu)).unwrap();
        let send = |id: u32, wparam: usize| {
            menu.win().post(id, wparam, 0);
            assert_eq!(crow_win32::msg::handle_waiting(), None);
        };
        let open = || {
            *mailbox.borrow_mut() = Some(Request {
                entries: vec![item(1, "Open"), item(2, "Copy")],
                at: (0, 0),
                placement: Placement::AtCursor,
                reply_to: owner.win(),
            });
            send(SHOW, 0);
        };
        open();
        send(WM_KEYDOWN, VK_ESCAPE.0.into());
        assert_eq!(*told.borrow(), [(GONE, 0)]);
        send(WM_KEYDOWN, VK_ESCAPE.0.into()); // closed already: nothing more
        open();
        send(WM_CHAR, 'o' as usize);
        assert_eq!(told.borrow()[1..], [(PICKED, 1)]);
        open();
        send(WM_SYSCOMMAND, SC_CLOSE);
        assert_eq!(told.borrow()[2..], [(GONE, 0)]);
        assert!(menu.win().hwnd().is_window());
    }

    #[test]
    fn letters_choose() {
        let all = [
            Entry::Header("Colors".into()),
            item(1, "Open"),
            item(2, "Copy"),
            Entry::Separator,
            item(3, "Close"),
            item(4, "Delete"),
        ];
        let t = &mut String::new();
        assert_eq!(type_letter(&all, None, t, 'O'), Typed::Pick(1));
        // Several: one after the other, and around.
        assert_eq!(type_letter(&all, None, t, 'c'), Typed::Hover(2));
        assert_eq!(type_letter(&all, Some(2), t, 'c'), Typed::Hover(4));
        assert_eq!(type_letter(&all, Some(4), t, 'c'), Typed::Hover(2));
        // Not at once what can't be undone.
        assert_eq!(type_letter(&all, None, t, 'd'), Typed::Hover(5));
        assert_eq!(type_letter(&all, None, t, 'x'), Typed::Nothing);
    }

    #[test]
    fn letters_known_by_heart_come_first() {
        let all = [
            item(1, "Use"),
            item(7, "Shut down"),
            item(8, "Restart"),
            Entry::Letters(&[("uu", 7), ("ur", 8), ("r", 1)]),
        ];
        let t = &mut String::new();
        assert_eq!(type_letter(&all, None, t, 'u'), Typed::Hover(1));
        assert_eq!(type_letter(&all, Some(1), t, 'U'), Typed::Pick(1));
        t.clear();
        assert_eq!(type_letter(&all, None, t, 'u'), Typed::Hover(1));
        assert_eq!(type_letter(&all, Some(1), t, 'r'), Typed::Pick(2));
        t.clear();
        assert_eq!(type_letter(&all, None, t, 'r'), Typed::Pick(0));
        t.clear();
        // "ux" is nothing, and begins anew.
        type_letter(&all, None, t, 'u');
        assert_eq!(type_letter(&all, Some(1), t, 's'), Typed::Pick(1));
    }

    #[test]
    fn a_long_menu_fits_its_display() {
        let sub = Entry::Sub {
            glyph: ' ',
            picture: None,
            label: String::new(),
            entries: (0..20).map(|i| item(i, "")).collect(),
        };
        let few = [item(0, ""), Entry::Separator, sub];
        // Its longest submenu counts.
        assert_eq!(longest(&few), 2.0 * PAD + 20.0 * ITEM_H);
        assert_eq!(longest(&few[..2]), 2.0 * PAD + ITEM_H + SEP_H);
        assert_eq!(fitting(700.0, 1400, 96), 96);
        assert_eq!(fitting(700.0, 1400, 192), 192);
        let d = fitting(700.0, 600, 120);
        assert!(dpi::to_px(700.0, d) <= 600 && d > 70, "{d}");
        assert_eq!(fitting(5000.0, 600, 96), 48);
        assert_eq!(fitting(100.0, -5, 96), 48);
    }
}
