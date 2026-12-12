//! The emoji picker (replaces Windows' Win+. panel): emoji in color, grouped by category with
//! a row of recently used ones first; typing searches by name. Enter or a click puts the emoji
//! into the window the user was typing in (the panel closes, that window comes back to the
//! front, and the emoji is typed as Unicode input a moment later). Recently used emoji are
//! kept in `%LOCALAPPDATA%\CrowShell\emoji-recent.txt`.
//!
//! Its own window and handler: the dock posts [`SHOW`] with the target window in the
//! [`Mailbox`]; the panel posts [`CLOSED`] back.
//!
//! Keys: the arrows, Page Up and Page Down, Home and End go through the emoji; Tab and
//! Shift+Tab from group to group; Enter types the one selected, Esc clears or closes.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi};

use crate::emoji_data::{CATEGORIES, EMOJI};
use crate::emoji_pictures::{self, Drawn, Pictures, Size};

pub const SHOW: u32 = WM_APP + 130;
pub const CLOSED: u32 = WM_APP + 131;
pub const HIDE: u32 = WM_APP + 132;
const FRAME: u32 = WM_APP + 133;
/// Some of the emoji's pictures are there.
const PICTURES: u32 = WM_APP + 134;
const TIMER_TYPE: usize = 1;
const TYPE_DELAY_MS: u32 = 60;

const W: f32 = 392.0;
const H: f32 = 452.0;
const PAD: f32 = 14.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const TABS_Y: f32 = 62.0;
const GRID_Y: f32 = 104.0;
const FOOT_H: f32 = 40.0;
const CELL: f32 = 45.5;
const COLS: usize = 8;
const HEADER: f32 = 26.0;
const RECENT_MAX: usize = 16;

pub struct Request {
    /// Where it opens.
    pub spot: crate::place::Spot,
    /// The window to type into.
    pub target: Option<Hwnd>,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

/// One thing laid out in the scrolling list.
enum Placed {
    Header(String, Rect),
    /// An index into `EMOJI`, and where it is.
    Cell(usize, Rect),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Cell(usize),
    Tab(usize),
}

pub struct Panel {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    mailbox: Mailbox,
    renderer: Renderer,
    emoji: TextStyle,
    search: TextStyle,
    header: TextStyle,
    foot: TextStyle,
    foot_emoji: TextStyle,
    glyph: TextStyle,
    /// The emoji's pictures, from the first opening on.
    pictures: Option<Pictures>,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    reply_to: Option<Win>,
    target: Option<Hwnd>,
    rect: Option<PxRect>,
    visible: bool,
    query: String,
    /// Indexes into `EMOJI`, most recent first.
    recent: Vec<usize>,
    /// The selected cell, as an index into `EMOJI`.
    selected: Option<usize>,
    hover: Option<Hit>,
    scroll: f32,
    /// Typed into the target when the one-shot timer fires.
    pending: Option<String>,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The first words of an emoji's search words, as its name.
fn name(words: &str) -> String {
    words.split(' ').take(2).collect::<Vec<_>>().join(" ")
}

fn recent_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| {
        std::path::PathBuf::from(d)
            .join("CrowShell")
            .join("emoji-recent.txt")
    })
}

impl Panel {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let recent = recent_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| {
                t.lines()
                    .filter_map(|l| EMOJI.iter().position(|e| e.1 == l))
                    .take(RECENT_MAX)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            halves: Halves::default(),
            emoji: r.text_style(emoji_pictures::FONT, Size::Cell.font(), N, Align::Center)?,
            search: r.text_style(FONT, 12.5, N, Align::Leading)?,
            header: r.text_style(FONT, 11.5, S, Align::Leading)?,
            foot: r.text_style(FONT, 12.0, N, Align::Leading)?,
            foot_emoji: r.text_style(emoji_pictures::FONT, Size::Small.font(), N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            pictures: None,
            surface: None,
            appear: Default::default(),
            reply_to: None,
            target: None,
            rect: None,
            visible: false,
            query: String::new(),
            recent,
            selected: None,
            hover: None,
            scroll: 0.0,
            pending: None,
            frame_pending: false,
        })
    }

    fn grid_area() -> Rect {
        Rect::new(
            MARGIN + PAD,
            MARGIN + GRID_Y,
            W - 2.0 * PAD,
            H - GRID_Y - FOOT_H - 4.0,
        )
    }

    fn tab_rect(i: usize) -> Rect {
        let w = (W - 2.0 * PAD) / CATEGORIES.len() as f32;
        Rect::new(MARGIN + PAD + i as f32 * w, MARGIN + TABS_Y, w, 32.0)
    }

    /// Matches for the query: every word must appear in the emoji's words.
    fn matches(&self) -> Vec<usize> {
        let words: Vec<String> = self
            .query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        (0..EMOJI.len())
            .filter(|&i| words.iter().all(|w| EMOJI[i].2.contains(w.as_str())))
            .collect()
    }

    /// Headers and cells, from the top of the list (before scrolling).
    fn layout(&self) -> Vec<Placed> {
        let area = Self::grid_area();
        let mut out = Vec::new();
        let mut y = area.y;
        let section = |title: String, items: &[usize], out: &mut Vec<Placed>, y: &mut f32| {
            if items.is_empty() {
                return;
            }
            out.push(Placed::Header(title, Rect::new(area.x, *y, area.w, HEADER)));
            *y += HEADER;
            for (k, &i) in items.iter().enumerate() {
                let (row, col) = (k / COLS, k % COLS);
                out.push(Placed::Cell(
                    i,
                    Rect::new(
                        area.x + col as f32 * CELL,
                        *y + row as f32 * CELL,
                        CELL,
                        CELL,
                    ),
                ));
            }
            *y += items.len().div_ceil(COLS) as f32 * CELL + 6.0;
        };
        if self.query.trim().is_empty() {
            section("Recently used".into(), &self.recent, &mut out, &mut y);
            for (c, (title, _)) in CATEGORIES.iter().enumerate() {
                let items: Vec<usize> = (0..EMOJI.len())
                    .filter(|&i| EMOJI[i].0 as usize == c)
                    .collect();
                section((*title).into(), &items, &mut out, &mut y);
            }
        } else {
            section("Results".into(), &self.matches(), &mut out, &mut y);
        }
        out
    }

    fn content_height(&self) -> f32 {
        let area = Self::grid_area();
        self.layout()
            .iter()
            .map(|p| match p {
                Placed::Header(_, r) | Placed::Cell(_, r) => r.bottom(),
            })
            .fold(area.y, f32::max)
            - area.y
    }

    fn clamp_scroll(&mut self) {
        let max = (self.content_height() - Self::grid_area().h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }

    /// The cells in list order (for keyboard movement).
    fn cells(&self) -> Vec<(usize, Rect)> {
        self.layout()
            .into_iter()
            .filter_map(|p| match p {
                Placed::Cell(i, r) => Some((i, r)),
                Placed::Header(..) => None,
            })
            .collect()
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(t) = (0..CATEGORIES.len()).find(|&t| Self::tab_rect(t).contains(x, y)) {
            return Some(Hit::Tab(t));
        }
        let area = Self::grid_area();
        if !area.contains(x, y) {
            return None;
        }
        self.cells()
            .into_iter()
            .find(|(_, r)| r.offset(0.0, -self.scroll).contains(x, y))
            .map(|(i, _)| Hit::Cell(i))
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
        self.reply_to = Some(req.reply_to);
        self.target = req.target;
        self.query.clear();
        self.scroll = 0.0;
        self.hover = None;
        self.selected = self.cells().first().map(|c| c.0);
        let d = req.spot.fit(win, W, H);
        let w = dpi::to_px(W + 2.0 * MARGIN, d);
        let h = dpi::to_px(H + 2.0 * MARGIN, d);
        self.rect = Some(req.spot.window(w, h, dpi::to_px(MARGIN, d)));
        match &mut self.pictures {
            Some(p) if p.dpi() == d => p.open(),
            p => *p = Some(Pictures::start(win, PICTURES, d, &self.recent)),
        }
        self.visible = true;
        self.appear.begin(win, req.spot.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("emoji: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            if let Some(p) = &mut self.pictures {
                p.close();
            }
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    /// Closes, brings the target back, and types the emoji into it shortly after.
    fn pick(&mut self, win: Win, i: usize) {
        self.recent.retain(|&r| r != i);
        self.recent.insert(0, i);
        self.recent.truncate(RECENT_MAX);
        if let Some(p) = recent_path() {
            let text: String = self
                .recent
                .iter()
                .map(|&r| format!("{}\n", EMOJI[r].1))
                .collect();
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, text);
        }
        self.hide(win);
        if let Some(t) = self.target {
            if t.is_minimized() {
                t.show_restored();
            }
            t.activate();
            self.pending = Some(EMOJI[i].1.to_string());
            win.kill_timer(TIMER_TYPE);
            win.set_timer(TIMER_TYPE, TYPE_DELAY_MS);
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
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("emoji draw failed: {e}");
        }
    }

    /// Draws the emoji `i` in the middle of `r`.
    fn draw_emoji(&self, c: &mut Canvas<'_>, i: usize, size: Size, r: Rect) {
        let middle = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let drawn = match &self.pictures {
            Some(p) => p.draw(c, &self.renderer, (i, size), middle),
            None => Drawn::No,
        };
        if drawn == Drawn::No {
            let style = match size {
                Size::Cell => &self.emoji,
                Size::Small => &self.foot_emoji,
            };
            c.text(&utf16(EMOJI[i].1), style, r, TEXT);
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let p = Rect::new(MARGIN, MARGIN, W, H);
        c.shadow(p, RADIUS, 8.0, 24.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 60.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        // Search.
        let s = Rect::new(p.x + PAD, p.y + 16.0, W - 2.0 * PAD, 36.0);
        c.fill_round_rect(s, 10.0, CARD);
        c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        c.text(
            &utf16("\u{E721}"),
            &self.glyph,
            Rect::new(s.x + 6.0, s.y, 26.0, s.h),
            MUTED,
        );
        let tr = Rect::new(s.x + 34.0, s.y, s.w - 44.0, s.h);
        if self.query.is_empty() {
            c.text(&utf16("Search emoji"), &self.search, tr, FAINT);
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, s.y + 10.0, 1.5, 16.0), ACCENT);
        }
        // Category tabs: the section at the top of the list is lit.
        let layout = self.layout();
        let area = Self::grid_area();
        let current = if self.query.trim().is_empty() {
            let top = area.y + self.scroll + 4.0;
            layout
                .iter()
                .filter_map(|pl| match pl {
                    Placed::Header(t, r) if r.y <= top => Some(t.clone()),
                    _ => None,
                })
                .next_back()
                .and_then(|t| CATEGORIES.iter().position(|c| c.0 == t))
        } else {
            None
        };
        for i in 0..CATEGORIES.len() {
            let r = Self::tab_rect(i);
            if self.hover == Some(Hit::Tab(i)) {
                c.fill_round_rect(r.inset(3.0, 0.0), 8.0, CARD_HOVER);
            }
            let on = current == Some(i);
            if on {
                c.fill_round_rect(r.inset(3.0, 0.0), 8.0, ACCENT.with_alpha(0.18));
            }
            if let Some(emoji) = emoji_pictures::of_tab(i) {
                self.draw_emoji(c, emoji, Size::Small, r);
            }
            if on {
                c.fill_round_rect(
                    Rect::new(r.x + r.w / 2.0 - 8.0, r.bottom() - 3.0, 16.0, 3.0),
                    1.5,
                    ACCENT,
                );
            }
        }
        // The list.
        c.clip(area, |c| {
            for pl in &layout {
                match pl {
                    Placed::Header(t, r) => {
                        let r = r.offset(0.0, -self.scroll);
                        if r.bottom() >= area.y && r.y <= area.bottom() {
                            c.text(&utf16(t), &self.header, r.inset(4.0, 0.0), MUTED);
                        }
                    }
                    Placed::Cell(i, r) => {
                        let r = r.offset(0.0, -self.scroll);
                        if r.bottom() < area.y || r.y > area.bottom() {
                            continue;
                        }
                        if self.selected == Some(*i) {
                            c.fill_round_rect(r.inset(2.0, 2.0), 10.0, ACCENT.with_alpha(0.30));
                        } else if self.hover == Some(Hit::Cell(*i)) {
                            c.fill_round_rect(r.inset(2.0, 2.0), 10.0, CARD_HOVER);
                        }
                        self.draw_emoji(c, *i, Size::Cell, r);
                    }
                }
            }
        });
        if !layout.iter().any(|pl| matches!(pl, Placed::Cell(..))) {
            c.text(
                &utf16("No emoji found"),
                &self.foot,
                Rect::new(area.x + area.w / 2.0 - 50.0, area.y + 100.0, 120.0, 24.0),
                FAINT,
            );
        }
        // The selected (or hovered) emoji's name.
        let shown = match self.hover {
            Some(Hit::Cell(i)) => Some(i),
            _ => self.selected,
        };
        if let Some(i) = shown {
            let f = Rect::new(p.x + PAD, p.bottom() - FOOT_H, W - 2.0 * PAD, FOOT_H - 6.0);
            self.draw_emoji(c, i, Size::Small, Rect::new(f.x, f.y, 28.0, f.h));
            c.text(
                &utf16(&name(EMOJI[i].2)),
                &self.foot,
                Rect::new(f.x + 34.0, f.y, f.w - 34.0, f.h),
                MUTED,
            );
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// Moves the selection by `dx` cells, or to the nearest cell in the next row (`dy`).
    fn step(&mut self, dx: isize, dy: isize) {
        let cells = self.cells();
        if cells.is_empty() {
            return;
        }
        let k = self
            .selected
            .and_then(|s| cells.iter().position(|c| c.0 == s))
            .unwrap_or(0);
        let next = if dy == 0 {
            (k as isize + dx).clamp(0, cells.len() as isize - 1) as usize
        } else {
            let cur = cells[k].1;
            let candidates = cells.iter().enumerate().filter(|(_, c)| {
                if dy > 0 {
                    c.1.y > cur.y + 1.0
                } else {
                    c.1.y < cur.y - 1.0
                }
            });
            let row_y = if dy > 0 {
                candidates
                    .clone()
                    .map(|(_, c)| c.1.y)
                    .fold(f32::MAX, f32::min)
            } else {
                candidates
                    .clone()
                    .map(|(_, c)| c.1.y)
                    .fold(f32::MIN, f32::max)
            };
            candidates
                .filter(|(_, c)| (c.1.y - row_y).abs() < 1.0)
                .min_by(|a, b| (a.1.1.x - cur.x).abs().total_cmp(&(b.1.1.x - cur.x).abs()))
                .map_or(k, |(j, _)| j)
        };
        self.selected = Some(cells[next].0);
        // Keep it in view.
        let area = Self::grid_area();
        let r = cells[next].1;
        let top = r.y - area.y;
        if top - HEADER < self.scroll {
            self.scroll = (top - HEADER).max(0.0);
        } else if top + CELL > self.scroll + area.h {
            self.scroll = top + CELL - area.h;
        }
    }

    /// Tab and Shift+Tab: to the first emoji of the next group, or of the one before, with its
    /// title at the top, as the category buttons go there.
    fn jump(&mut self, back: bool) {
        // Each group: where its title is, and its first emoji; and the selected one's group.
        let (mut groups, mut now): (Vec<(f32, usize)>, Option<usize>) = (Vec::new(), None);
        let mut title = None;
        for p in self.layout() {
            match p {
                Placed::Header(_, r) => title = Some(r.y),
                Placed::Cell(i, _) => {
                    if let Some(y) = title.take() {
                        groups.push((y, i));
                    }
                    if now.is_none() && self.selected == Some(i) {
                        now = groups.len().checked_sub(1);
                    }
                }
            }
        }
        let Some(last) = groups.len().checked_sub(1) else {
            return;
        };
        let area = Self::grid_area();
        let now = now.unwrap_or_else(|| {
            let top = area.y + self.scroll + 1.0;
            groups.iter().rposition(|g| g.0 <= top).unwrap_or(0)
        });
        let to = match back {
            true => now.saturating_sub(1),
            false => (now + 1).min(last),
        };
        let (y, first) = groups[to];
        self.selected = Some(first);
        self.scroll = y - area.y;
        self.clamp_scroll();
    }

    fn requery(&mut self, win: Win) {
        self.scroll = 0.0;
        self.selected = self.cells().first().map(|c| c.0);
        self.request_frame(win);
    }
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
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
            HIDE => {
                self.hide(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            PICTURES => {
                if self.pictures.as_mut().is_some_and(Pictures::take) {
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_TYPE => {
                win.kill_timer(TIMER_TYPE);
                if let Some(text) = self.pending.take() {
                    crow_win32::input::send_text(&text);
                }
                Some(0)
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_TYPE);
                None
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                match k {
                    _ if k == VK_ESCAPE.0 => {
                        if self.query.is_empty() {
                            self.hide(win);
                        } else {
                            self.query.clear();
                            self.requery(win);
                        }
                    }
                    _ if k == VK_RETURN.0 => {
                        if let Some(i) = self.selected {
                            self.pick(win, i);
                        }
                    }
                    _ if k == VK_LEFT.0 => self.step(-1, 0),
                    _ if k == VK_RIGHT.0 => self.step(1, 0),
                    _ if k == VK_UP.0 => self.step(0, -1),
                    _ if k == VK_DOWN.0 => self.step(0, 1),
                    _ if k == VK_TAB.0 => self.jump(key_down(VK_SHIFT)),
                    _ if k == VK_HOME.0 => self.step(isize::MIN / 2, 0),
                    _ if k == VK_END.0 => self.step(isize::MAX / 2, 0),
                    _ if k == VK_PRIOR.0 || k == VK_NEXT.0 => {
                        let rows = (Self::grid_area().h / CELL).floor().max(1.0) as usize;
                        for _ in 0..rows {
                            self.step(0, if k == VK_NEXT.0 { 1 } else { -1 });
                        }
                    }
                    _ if k == VK_BACK.0 => {
                        if self.query.pop().is_some() {
                            self.requery(win);
                        }
                    }
                    _ => return Some(0),
                }
                self.request_frame(win);
                Some(0)
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(m.wparam as u32)
                    .filter(|&c| c > ' ' || (c == ' ' && !self.query.is_empty()))
                    && c != '\u{7f}'
                {
                    self.query.push(c);
                    self.requery(win);
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                self.scroll -= crow_win32::wheel::by(
                    m.wheel_delta() as f32 / 120.0,
                    CELL * 1.5,
                    Self::grid_area().h,
                );
                self.clamp_scroll();
                self.request_frame(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.hit(x, y) {
                    Some(Hit::Cell(i)) => self.pick(win, i),
                    Some(Hit::Tab(t)) => {
                        // Scroll so that category's header is at the top.
                        self.query.clear();
                        let area = Self::grid_area();
                        if let Some(y) = self.layout().iter().find_map(|pl| match pl {
                            Placed::Header(title, r) if *title == CATEGORIES[t].0 => Some(r.y),
                            _ => None,
                        }) {
                            self.scroll = y - area.y;
                            self.clamp_scroll();
                        }
                        self.request_frame(win);
                    }
                    None => {
                        if !Rect::new(MARGIN, MARGIN, W, H).contains(x, y) {
                            self.hide(win);
                        }
                    }
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the picker, for design review (`CROWSHELL_SNAPSHOT_QUERY` searches;
/// `CROWSHELL_SNAPSHOT_TEXT` draws the emoji as text, without their pictures).
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut p = Panel::new(Default::default())?;
    if p.recent.is_empty() {
        p.recent = ["😂", "👍", "🔥", "❤️", "🙏", "😭", "🎉", "🤔"]
            .iter()
            .filter_map(|e| EMOJI.iter().position(|x| x.1 == *e))
            .collect();
    }
    if let Ok(q) = std::env::var("CROWSHELL_SNAPSHOT_QUERY") {
        p.query = q;
    }
    p.selected = p.cells().get(2).map(|c| c.0);
    p.hover = Some(Hit::Tab(2));
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (
        dpi::to_px(W + 2.0 * MARGIN, d) as u32,
        dpi::to_px(H + 2.0 * MARGIN, d) as u32,
    );
    if std::env::var_os("CROWSHELL_SNAPSHOT_TEXT").is_none() {
        p.pictures = Some(Pictures::all(d));
    }
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("emoji snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_goes_from_group_to_group() {
        let mut p = Panel::new(Default::default()).unwrap();
        let last = EMOJI.len() - 1;
        p.recent = vec![last];
        let first_of = |c: usize| EMOJI.iter().position(|e| e.0 as usize == c);
        p.jump(false);
        assert_eq!(p.selected, first_of(0));
        assert!(p.scroll > 0.0);
        p.jump(false);
        assert_eq!(p.selected, first_of(1));
        p.jump(true);
        p.jump(true);
        assert_eq!((p.selected, p.scroll), (Some(last), 0.0));
        p.jump(true);
        assert_eq!(p.selected, Some(last));
        // Nothing found: nowhere to go.
        p.query = "no emoji is called this".into();
        p.selected = None;
        p.jump(false);
        assert_eq!(p.selected, None);
    }
}
