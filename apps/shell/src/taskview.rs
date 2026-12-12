//! Task View (replaces Windows' Win+Tab): every open window as a large tile with a live DWM
//! thumbnail, its icon and title, over the dimmed monitor the cursor is on. Unlike the Alt+Tab
//! switcher it takes the focus and stays until dismissed: typing filters by title or app,
//! arrows move, Enter or a click switches, the tile's close button (or Delete) asks the window
//! to close, Esc or a click on the backdrop dismisses. Where there are desktops
//! ([`crate::multitask`]) they are along the top: a click goes to one, a tile dropped on one
//! puts the window there, a click on its name changes the name.
//!
//! Its own window and handler: the dock posts [`SHOW`] with the windows in the [`Mailbox`];
//! the panel posts [`CLOSED`] back.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::Thumbnail;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::multitask;
use crate::theme::*;

pub const SHOW: u32 = WM_APP + 110;
pub const CLOSED: u32 = WM_APP + 111;
pub const HIDE: u32 = WM_APP + 112;
const FRAME: u32 = WM_APP + 113;

const TOP: f32 = 96.0;
/// The desktops: where their cards are, and their size (a picture and the name under it).
const STRIP_Y: f32 = 84.0;
const CARD_W: f32 = 176.0;
const CARD_H: f32 = 126.0;
const CARD_NAME: f32 = 28.0;
const CARD_GAP: f32 = 14.0;
/// So far a press on a tile moves before it is a drag.
const PULL: f32 = 8.0;
const SIDE: f32 = 48.0;
const GAP: f32 = 22.0;
const HEAD: f32 = 40.0;
const MAX_TILE: f32 = 420.0;
const LEAST_TILE: f32 = 120.0;
const ASPECT: f32 = 0.6;
/// The least room a tile's title is drawn in (DIPs): a letter and the ellipsis.
const LEAST_TITLE: f32 = 24.0;

/// A desktop in the strip.
pub struct Card {
    pub name: String,
    pub current: bool,
    /// Its windows and where they are, the last ones behind.
    pub windows: Vec<(Hwnd, PxRect)>,
}

pub struct Request {
    pub windows: Vec<Hwnd>,
    /// The desktops; none: no strip.
    pub desktops: Vec<Card>,
    /// Windows that are on every one.
    pub everywhere: std::collections::HashSet<Hwnd>,
    /// The whole of the monitor.
    pub display: PxRect,
    /// Work area of the monitor to cover.
    pub work: PxRect,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Tile {
    hwnd: Hwnd,
    title: String,
    app: String,
    icon: Option<Image>,
    thumb: Option<Thumbnail>,
    /// On every desktop.
    everywhere: bool,
}

/// A desktop of the strip, and its windows: where they are in its picture (0 to 1), and
/// their app's icon.
struct Desk {
    name: String,
    current: bool,
    windows: Vec<(Hwnd, Rect, Option<Image>, Option<Thumbnail>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Tile(usize),
    Close(usize),
    /// On all desktops, or not.
    Pin(usize),
    Desk(usize),
    DeskName(usize),
    DeskClose(usize),
    NewDesk,
}

/// A tile that is dragged.
struct Pull {
    /// Its window.
    hwnd: Hwnd,
    from: (f32, f32),
    at: (f32, f32),
    /// Far enough not to be a click.
    on: bool,
}

pub struct TaskView {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    heading: TextStyle,
    hint: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
    surface: Option<LayeredSurface>,
    tiles: Vec<Tile>,
    /// Indexes into `tiles` that match the filter.
    view: Vec<usize>,
    query: String,
    selected: usize,
    hover: Option<Hit>,
    /// Where the pointer was when it opened: it selects nothing before it is moved.
    pointer: Option<(i32, i32)>,
    rect: Option<PxRect>,
    size: (f32, f32),
    reply_to: Option<Win>,
    visible: bool,
    frame_pending: bool,
    desks: Vec<Desk>,
    pull: Option<Pull>,
    /// The desktop whose name is being typed.
    naming: Option<(usize, String)>,
    name: TextStyle,
    plus: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl TaskView {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            halves: Halves::default(),
            title: r.text_style(FONT, 12.5, S, Align::Leading)?,
            heading: r.text_style(FONT_DISPLAY, 20.0, S, Align::Leading)?,
            hint: r.text_style(FONT, 12.5, N, Align::Leading)?,
            empty: r.text_style(FONT, 14.0, N, Align::Center)?,
            name: r.text_style(FONT, 12.0, N, Align::Center)?,
            plus: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            desks: Vec::new(),
            pull: None,
            naming: None,
            glyph: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            tiles: Vec::new(),
            view: Vec::new(),
            query: String::new(),
            selected: 0,
            hover: None,
            pointer: None,
            rect: None,
            size: (1280.0, 720.0),
            reply_to: None,
            visible: false,
            frame_pending: false,
        })
    }

    /// Where the tiles begin.
    fn top(&self) -> f32 {
        match self.desks.is_empty() {
            true => TOP,
            false => STRIP_Y + CARD_H + 24.0,
        }
    }

    /// The card of desktop `i`; past the last one, that of a new one. They get narrower when
    /// there are many.
    fn desk_card(&self, i: usize) -> Rect {
        let n = self.desks.len() as f32 + 1.0;
        let room = self.size.0 - 2.0 * SIDE;
        let w = ((room - (n - 1.0) * CARD_GAP) / n).clamp(48.0, CARD_W);
        let all = n * w + (n - 1.0) * CARD_GAP;
        let x = (self.size.0 - all) / 2.0 + i as f32 * (w + CARD_GAP);
        Rect::new(x, STRIP_Y, w, CARD_H)
    }

    /// The picture on a desktop's card: shaped like the display.
    fn desk_picture(&self, i: usize) -> Rect {
        let r = self.desk_card(i);
        Rect::new(r.x + 6.0, r.y + 6.0, r.w - 12.0, r.h - CARD_NAME - 6.0)
    }

    fn desk_name(&self, i: usize) -> Rect {
        let r = self.desk_card(i);
        Rect::new(r.x + 6.0, r.bottom() - CARD_NAME, r.w - 12.0, CARD_NAME)
    }

    fn desk_close(&self, i: usize) -> Rect {
        let r = self.desk_card(i);
        Rect::new(r.right() - 26.0, r.y + 4.0, 22.0, 22.0)
    }

    /// Where a window is in the picture of desktop `i`.
    fn in_picture(&self, i: usize, at: Rect) -> Rect {
        let p = self.desk_picture(i);
        let (l, t) = (at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0));
        let (r, b) = (at.right().clamp(0.0, 1.0), at.bottom().clamp(0.0, 1.0));
        Rect::new(
            p.x + l * p.w,
            p.y + t * p.h,
            ((r - l) * p.w).max(2.0),
            ((b - t) * p.h).max(2.0),
        )
    }

    fn pin_rect(&self, k: usize) -> Rect {
        let r = self.close_rect(k);
        Rect::new(r.x - 30.0, r.y, r.w, r.h)
    }

    /// The desktops of a request, with icons and (for this one) live pictures.
    fn take_desks(&mut self, cards: Vec<Card>, display: PxRect, win: Option<Win>) {
        let (dw, dh) = (
            display.width().max(1) as f32,
            display.height().max(1) as f32,
        );
        let on_it = |r: &PxRect| {
            let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            x >= display.left && x < display.right && y >= display.top && y < display.bottom
        };
        self.desks = cards
            .into_iter()
            .map(|c| Desk {
                name: c.name,
                current: c.current,
                windows: c
                    .windows
                    .into_iter()
                    .filter(|(_, r)| on_it(r))
                    .map(|(h, r)| {
                        let at = Rect::new(
                            (r.left - display.left) as f32 / dw,
                            (r.top - display.top) as f32 / dh,
                            r.width() as f32 / dw,
                            r.height() as f32 / dh,
                        );
                        let icon = crate::snap_assist::icon_of(&self.renderer, h);
                        let thumb = win
                            .filter(|_| c.current)
                            .and_then(|w| Thumbnail::register(w.hwnd(), h).ok());
                        (h, at, icon, thumb)
                    })
                    .collect(),
            })
            .collect();
    }

    /// What a desktop is called now.
    fn end_naming(&mut self, win: Win, keep: bool) {
        let Some((i, name)) = self.naming.take() else {
            return;
        };
        if keep && let Some(to) = self.reply_to {
            if let Some(d) = self.desks.get_mut(i) {
                d.name.clone_from(&name);
            }
            multitask::RENAMED.set(name);
            to.post(multitask::DESK_RENAME, i, 0);
        }
        self.render(win);
    }

    /// Columns and tile width that fit the filtered windows in the area, largest first.
    fn grid(&self) -> (usize, f32) {
        let (cols, w) = self.best_grid();
        (cols, w.max(LEAST_TILE))
    }

    fn best_grid(&self) -> (usize, f32) {
        let n = self.view.len().max(1);
        let (aw, ah) = (self.size.0 - 2.0 * SIDE, self.size.1 - self.top() - SIDE);
        let mut best = (1, 0.0f32);
        for cols in 1..=n {
            let rows = n.div_ceil(cols);
            let by_w = (aw - GAP * (cols - 1) as f32) / cols as f32;
            let by_h = ((ah - GAP * (rows - 1) as f32) / rows as f32 - HEAD) / ASPECT;
            let w = by_w.min(by_h).min(MAX_TILE);
            if w > best.1 {
                best = (cols, w);
            }
        }
        best
    }

    /// Covers so many pixels of a display of `dpi`: the dpi it is drawn at, smaller where many
    /// windows have to go on a small one.
    fn cover(&mut self, (w, h): (i32, i32), dpi: u32) -> u32 {
        let mut d = dpi;
        loop {
            self.size = (dpi::to_dips(w, d), dpi::to_dips(h, d));
            if self.best_grid().1 >= LEAST_TILE || d <= dpi / 2 {
                return d;
            }
            d -= 1;
        }
    }

    /// The rectangle of the `k`-th filtered tile, centered row by row.
    fn tile_rect(&self, k: usize) -> Rect {
        let (cols, w) = self.grid();
        let h = HEAD + w * ASPECT;
        let n = self.view.len();
        let rows = n.div_ceil(cols).max(1);
        let total_h = rows as f32 * h + (rows - 1) as f32 * GAP;
        let top = self.top() + ((self.size.1 - self.top() - SIDE) - total_h).max(0.0) / 2.0;
        let (row, col) = (k / cols, k % cols);
        let in_row = (n - row * cols).min(cols);
        let row_w = in_row as f32 * w + (in_row - 1) as f32 * GAP;
        let left = (self.size.0 - row_w) / 2.0;
        Rect::new(
            left + col as f32 * (w + GAP),
            top + row as f32 * (h + GAP),
            w,
            h,
        )
    }

    fn thumb_area(&self, k: usize) -> Rect {
        let t = self.tile_rect(k);
        Rect::new(t.x + 8.0, t.y + HEAD, t.w - 16.0, t.h - HEAD - 8.0)
    }

    fn close_rect(&self, k: usize) -> Rect {
        let t = self.tile_rect(k);
        Rect::new(t.right() - 34.0, t.y + 7.0, 26.0, 26.0)
    }

    fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        self.view = (0..self.tiles.len())
            .filter(|&i| {
                q.is_empty()
                    || self.tiles[i].title.to_lowercase().contains(&q)
                    || self.tiles[i].app.to_lowercase().contains(&q)
            })
            .collect();
        self.selected = self.selected.min(self.view.len().saturating_sub(1));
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
        self.tiles.clear();
        (self.pull, self.naming) = (None, None);
        self.take_desks(req.desktops, req.display, Some(win));
        let middle = (
            (req.work.left + req.work.right) / 2,
            (req.work.top + req.work.bottom) / 2,
        );
        let d = crow_win32::monitor::dpi_at(middle.0, middle.1);
        win.draw_at(d);
        let px = dpi::to_px(22.0, d).max(16) as u32;
        self.tiles = req
            .windows
            .into_iter()
            .map(|h| {
                let exe = crow_win32::toplevel::program_of(h)
                    .and_then(|p| crow_win32::process::image_path(p).ok());
                let app = exe
                    .as_deref()
                    .and_then(crow_win32::process::file_description)
                    .or_else(|| {
                        exe.as_deref()
                            .and_then(|e| e.rsplit('\\').next())
                            .map(|n| n.trim_end_matches(".exe").to_string())
                    })
                    .unwrap_or_default();
                Tile {
                    hwnd: h,
                    title: h.title(),
                    app,
                    icon: crow_win32::icon::window_icon(h, 32)
                        .and_then(|i| self.renderer.image_from_icon(&i).ok())
                        .or_else(|| {
                            crow_win32::icon::file_icon_sized(exe.as_deref()?, px)
                                .and_then(|i| self.renderer.image_from_icon(&i).ok())
                        }),
                    thumb: Thumbnail::register(win.hwnd(), h).ok(),
                    everywhere: req.everywhere.contains(&h),
                }
            })
            .collect();
        self.query.clear();
        self.selected = 0;
        self.hover = None;
        self.pointer = monitor::cursor();
        self.refilter();
        win.draw_at(self.cover((req.work.width(), req.work.height()), d));
        self.rect = Some(req.work);
        self.visible = true;
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("task view: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.tiles.clear(); // unregisters the thumbnails
            self.desks.clear();
            (self.pull, self.naming) = (None, None);
            self.view.clear();
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    fn switch_to(&mut self, win: Win, k: usize) {
        let Some(&i) = self.view.get(k) else { return };
        let h = self.tiles[i].hwnd;
        self.hide(win);
        if h.is_minimized() {
            h.show_restored();
        }
        multitask::bring(h);
    }

    fn close_window(&mut self, win: Win, k: usize) {
        let Some(&i) = self.view.get(k) else { return };
        self.tiles[i].hwnd.request_close();
        self.tiles.remove(i);
        self.refilter();
        if self.tiles.is_empty() && self.desks.len() < 2 {
            self.hide(win);
            return;
        }
        self.render(win);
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
            eprintln!("task view draw failed: {e}");
        }
        self.place_thumbnails(win.dpi());
    }

    /// Places each visible tile's thumbnail (aspect kept, centered); hides filtered ones.
    fn place_thumbnails(&self, d: u32) {
        let px = |r: Rect| PxRect {
            left: dpi::to_px(r.x, d),
            top: dpi::to_px(r.y, d),
            right: dpi::to_px(r.right(), d),
            bottom: dpi::to_px(r.bottom(), d),
        };
        for (i, desk) in self.desks.iter().enumerate() {
            for (_, at, _, thumb) in desk.windows.iter().rev() {
                if let Some(th) = thumb {
                    let _ = th.place(px(self.in_picture(i, *at)));
                }
            }
        }
        for (i, t) in self.tiles.iter().enumerate() {
            let Some(th) = &t.thumb else { continue };
            let Some(k) = self.view.iter().position(|&v| v == i) else {
                let _ = th.place(PxRect::default());
                continue;
            };
            let area = match &self.pull {
                // Small, under the pointer.
                Some(p) if p.on && p.hwnd == t.hwnd => {
                    Rect::new(p.at.0 + 8.0, p.at.1 + 8.0, 180.0, 110.0)
                }
                _ => self.thumb_area(k),
            };
            let (sw, sh) = th.source_size().unwrap_or((16, 9));
            let (sw, sh) = (sw.max(1) as f32, sh.max(1) as f32);
            let s = (area.w / sw).min(area.h / sh);
            let (tw, tht) = (sw * s, sh * s);
            let x = area.x + (area.w - tw) / 2.0;
            let y = area.y + (area.h - tht) / 2.0;
            let _ = th.place(PxRect {
                left: dpi::to_px(x, d),
                top: dpi::to_px(y, d),
                right: dpi::to_px(x + tw, d),
                bottom: dpi::to_px(y + tht, d),
            });
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let (w, h) = self.size;
        c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(8, 8, 12, 0.62));
        c.text(
            &utf16("Open windows"),
            &self.heading,
            Rect::new(SIDE, 28.0, 400.0, 36.0),
            TEXT,
        );
        // The filter line, top right.
        let f = Rect::new(w - SIDE - 320.0, 26.0, 320.0, 40.0);
        c.fill_round_rect(f, 12.0, Color::rgba(28, 28, 32, 0.9));
        c.stroke_round_rect(f.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let tr = Rect::new(f.x + 16.0, f.y, f.w - 28.0, f.h);
        if self.query.is_empty() {
            c.text(&utf16("Type to filter"), &self.hint, tr, FAINT);
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.hint, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.hint).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, f.y + 11.0, 1.5, 18.0), ACCENT);
        }
        self.draw_desks(c);
        if self.view.is_empty() {
            let msg = if self.tiles.is_empty() {
                "No open windows"
            } else {
                "No window matches"
            };
            c.text(
                &utf16(msg),
                &self.empty,
                Rect::new(0.0, h / 2.0 - 20.0, w, 40.0),
                MUTED,
            );
            return;
        }
        for (k, &i) in self.view.iter().enumerate() {
            let t = &self.tiles[i];
            let r = self.tile_rect(k);
            let sel = k == self.selected;
            let hover =
                matches!(self.hover, Some(Hit::Tile(x) | Hit::Close(x) | Hit::Pin(x)) if x == k);
            c.shadow(r, 16.0, 6.0, 18.0, Color::rgba(0, 0, 0, 0.35));
            c.fill_round_rect(
                r,
                16.0,
                if hover || sel {
                    Color::rgba(46, 46, 52, 0.96)
                } else {
                    Color::rgba(32, 32, 38, 0.94)
                },
            );
            if sel {
                c.stroke_round_rect(r.inset(1.0, 1.0), 15.0, ACCENT, 2.0);
            } else {
                c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, BORDER, 1.0);
            }
            let ir = Rect::new(r.x + 14.0, r.y + 10.0, 20.0, 20.0);
            if let Some(img) = &t.icon {
                c.image(img, ir, 1.0);
            }
            let pin = !self.desks.is_empty() && (hover || sel || t.everywhere);
            let close_w = match (hover || sel, pin) {
                (_, true) => 70.0,
                (true, _) => 40.0,
                _ => 12.0,
            };
            // On a small tile beside its buttons there is no room for a word: not a cut letter.
            let room = r.w - 42.0 - close_w;
            if room >= LEAST_TITLE {
                c.text(
                    &utf16(if t.title.is_empty() { &t.app } else { &t.title }),
                    &self.title,
                    Rect::new(r.x + 42.0, r.y + 4.0, room, 32.0),
                    if sel || hover { TEXT } else { MUTED },
                );
            }
            if t.thumb.is_none() {
                c.fill_round_rect(self.thumb_area(k), 10.0, Color::rgba(0, 0, 0, 0.3));
            }
            if pin {
                let pr = self.pin_rect(k);
                if self.hover == Some(Hit::Pin(k)) {
                    c.fill_round_rect(pr, 8.0, CARD_HOVER);
                }
                let color = if t.everywhere { ACCENT } else { TEXT };
                c.text(&utf16("\u{E718}"), &self.glyph, pr, color);
            }
            if hover || sel {
                let cr = self.close_rect(k);
                if self.hover == Some(Hit::Close(k)) {
                    c.fill_round_rect(cr, 8.0, Color::rgba(196, 43, 28, 1.0));
                }
                c.text(&utf16("\u{E8BB}"), &self.glyph, cr, TEXT);
            }
        }
    }

    /// The desktops along the top.
    fn draw_desks(&self, c: &mut Canvas<'_>) {
        if self.desks.is_empty() {
            return;
        }
        // A tile that is dragged lands where it is over.
        let target = self.pull.as_ref().filter(|p| p.on).and_then(|p| {
            let n = self.desks.len();
            (0..=n).find(|i| self.desk_card(*i).contains(p.at.0, p.at.1))
        });
        for (i, d) in self.desks.iter().enumerate() {
            let r = self.desk_card(i);
            let hover = matches!(
                self.hover,
                Some(Hit::Desk(x) | Hit::DeskName(x) | Hit::DeskClose(x)) if x == i
            );
            let lit = hover || target == Some(i);
            let fill = if lit { 0.96 } else { 0.9 };
            c.fill_round_rect(r, 12.0, Color::rgba(32, 32, 38, fill));
            let p = self.desk_picture(i);
            c.fill_round_rect(p, 8.0, Color::rgba(66, 84, 116, 0.55));
            for (_, at, icon, thumb) in d.windows.iter().rev() {
                let w = self.in_picture(i, *at);
                if thumb.is_some() {
                    continue;
                }
                let inner = w.inset(0.5, 0.5);
                c.fill_round_rect(inner, 4.0, Color::rgba(44, 46, 54, 0.96));
                c.stroke_round_rect(inner, 4.0, BORDER, 1.0);
                let size = 18.0f32.min(w.w - 4.0).min(w.h - 4.0);
                if let (Some(img), true) = (icon, size >= 8.0) {
                    let (x, y) = (w.x + (w.w - size) / 2.0, w.y + (w.h - size) / 2.0);
                    c.image(img, Rect::new(x, y, size, size), 1.0);
                }
            }
            if d.current || target == Some(i) {
                c.stroke_round_rect(r.inset(1.0, 1.0), 11.0, ACCENT, 2.0);
            } else {
                c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
            }
            let nr = self.desk_name(i);
            match &self.naming {
                Some((n, text)) if *n == i => {
                    let t = utf16(text);
                    c.text(&t, &self.name, nr, TEXT);
                    let w = self.renderer.measure(&t, &self.name).min(nr.w);
                    let x = nr.x + (nr.w + w) / 2.0 + 1.0;
                    c.fill_rect(Rect::new(x, nr.y + 7.0, 1.5, 14.0), ACCENT);
                }
                _ => {
                    let color = if d.current || hover { TEXT } else { MUTED };
                    c.text(&utf16(&d.name), &self.name, nr, color);
                }
            }
            if hover && self.desks.len() > 1 {
                let cr = self.desk_close(i);
                let red = self.hover == Some(Hit::DeskClose(i));
                let fill = match red {
                    true => Color::rgba(196, 43, 28, 1.0),
                    false => Color::rgba(20, 20, 24, 0.8),
                };
                c.fill_round_rect(cr, 7.0, fill);
                c.text(&utf16("\u{E8BB}"), &self.glyph, cr, TEXT);
            }
        }
        let r = self.desk_card(self.desks.len());
        let lit = self.hover == Some(Hit::NewDesk) || target == Some(self.desks.len());
        let alpha = if lit { 0.96 } else { 0.55 };
        c.fill_round_rect(r, 12.0, Color::rgba(32, 32, 38, alpha));
        c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let color = if lit { TEXT } else { MUTED };
        let p = self.desk_picture(self.desks.len());
        c.text(&utf16("\u{E710}"), &self.plus, p, color);
        let nr = self.desk_name(self.desks.len());
        c.text(&utf16("New desktop"), &self.name, nr, color);
    }

    fn hit_desks(&self, x: f32, y: f32) -> Option<Hit> {
        let n = self.desks.len();
        if n == 0 {
            return None;
        }
        let i = (0..=n).find(|i| self.desk_card(*i).contains(x, y))?;
        Some(if i == n {
            Hit::NewDesk
        } else if n > 1 && self.desk_close(i).contains(x, y) {
            Hit::DeskClose(i)
        } else if self.desk_name(i).contains(x, y) {
            Hit::DeskName(i)
        } else {
            Hit::Desk(i)
        })
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hit_desks(x, y).or_else(|| self.hit_tiles(x, y))
    }

    fn hit_tiles(&self, x: f32, y: f32) -> Option<Hit> {
        (0..self.view.len()).find_map(|k| {
            if self.close_rect(k).contains(x, y) {
                Some(Hit::Close(k))
            } else if !self.desks.is_empty() && self.pin_rect(k).contains(x, y) {
                Some(Hit::Pin(k))
            } else if self.tile_rect(k).contains(x, y) {
                Some(Hit::Tile(k))
            } else {
                None
            }
        })
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// Arrow keys move through the grid.
    fn step(&mut self, dx: isize, dy: isize) {
        let n = self.view.len() as isize;
        if n == 0 {
            return;
        }
        let (cols, _) = self.grid();
        let next = self.selected as isize + dx + dy * cols as isize;
        self.selected = next.clamp(0, n - 1) as usize;
    }
}

impl WindowHandler for TaskView {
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
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                // Its own menu may come in front of it.
                let menu = Hwnd::from_param(m.lparam as usize)
                    .is_some_and(|h| h.class_name() == crate::MENU_CLASS);
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE && !menu {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                if let Some((_, name)) = &mut self.naming {
                    match k {
                        _ if k == VK_ESCAPE.0 => self.end_naming(win, false),
                        _ if k == VK_RETURN.0 => self.end_naming(win, true),
                        _ if k == VK_BACK.0 => {
                            name.pop();
                            self.render(win);
                        }
                        _ => {}
                    }
                    return Some(0);
                }
                if k == VK_ESCAPE.0 {
                    if self.query.is_empty() {
                        self.hide(win);
                    } else {
                        self.query.clear();
                        self.refilter();
                        self.render(win);
                    }
                    return Some(0);
                }
                if k == VK_RETURN.0 {
                    let s = self.selected;
                    self.switch_to(win, s);
                    return Some(0);
                }
                if k == 0x2E {
                    let s = self.selected;
                    self.close_window(win, s);
                    return Some(0);
                }
                let before = self.selected;
                match k {
                    _ if k == VK_LEFT.0 => self.step(-1, 0),
                    _ if k == VK_RIGHT.0 => self.step(1, 0),
                    _ if k == VK_UP.0 => self.step(0, -1),
                    _ if k == VK_DOWN.0 => self.step(0, 1),
                    _ if k == VK_TAB.0 => {
                        let back = key_down(VK_SHIFT);
                        self.step(if back { -1 } else { 1 }, 0);
                    }
                    _ if k == VK_BACK.0 => {
                        if self.query.pop().is_some() {
                            self.refilter();
                            self.render(win);
                        }
                        return Some(0);
                    }
                    _ => return Some(0),
                }
                if self.selected != before {
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_CHAR if self.naming.is_some() => {
                if let (Some((_, name)), Some(c)) =
                    (&mut self.naming, char::from_u32(m.wparam as u32))
                    && !c.is_control()
                    && name.chars().count() < 40
                {
                    name.push(c);
                    self.render(win);
                }
                Some(0)
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(m.wparam as u32)
                    .filter(|&c| c > ' ' || (c == ' ' && !self.query.is_empty()))
                    && c != '\u{7f}'
                {
                    self.query.push(c);
                    self.selected = 0;
                    self.refilter();
                    self.render(win);
                }
                Some(0)
            }
            WM_MOUSEMOVE if self.pointer.is_some() && self.pointer == monitor::cursor() => Some(0),
            WM_MOUSEMOVE => {
                self.pointer = None;
                let (x, y) = self.point(win, &m);
                if let Some(p) = &mut self.pull {
                    if m.wparam & 1 == 0 {
                        self.pull = None; // let go where we did not hear it
                        self.render(win);
                        return Some(0);
                    }
                    p.at = (x, y);
                    p.on |= (x - p.from.0).hypot(y - p.from.1) > PULL;
                    if p.on {
                        self.request_frame(win);
                    }
                    return Some(0);
                }
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    if let Some(Hit::Tile(k) | Hit::Close(k) | Hit::Pin(k)) = h {
                        self.selected = k;
                    }
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.point(win, &m);
                if let Some(Hit::Tile(k)) = self.hit(x, y)
                    && !self.desks.is_empty()
                    && let Some(&i) = self.view.get(k)
                {
                    self.pull = Some(Pull {
                        hwnd: self.tiles[i].hwnd,
                        from: (x, y),
                        at: (x, y),
                        on: false,
                    });
                    win.set_capture();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                let hit = self.hit(x, y);
                let pull = self.pull.take();
                if pull.is_some() {
                    win.release_capture();
                }
                let post = |msg, wparam, lparam| {
                    if let Some(to) = self.reply_to {
                        to.post(msg, wparam, lparam);
                    }
                };
                if let Some(p) = pull.filter(|p| p.on) {
                    match hit {
                        Some(Hit::Desk(i) | Hit::DeskName(i) | Hit::DeskClose(i)) => {
                            post(multitask::DESK_SEND, p.hwnd.to_param(), i as isize);
                        }
                        Some(Hit::NewDesk) => {
                            let i = self.desks.len();
                            post(multitask::DESK_NEW, 0, 0);
                            post(multitask::DESK_SEND, p.hwnd.to_param(), i as isize);
                        }
                        _ => {}
                    }
                    self.render(win);
                    return Some(0);
                }
                if self
                    .naming
                    .as_ref()
                    .is_some_and(|(n, _)| hit != Some(Hit::DeskName(*n)))
                {
                    self.end_naming(win, true);
                    return Some(0);
                }
                match hit {
                    Some(Hit::Tile(k)) => self.switch_to(win, k),
                    Some(Hit::Close(k)) => self.close_window(win, k),
                    Some(Hit::Pin(k)) => {
                        if let Some(&i) = self.view.get(k) {
                            post(multitask::DESK_STICK, self.tiles[i].hwnd.to_param(), 0);
                        }
                    }
                    Some(Hit::Desk(i)) => post(multitask::DESK, i, 0),
                    Some(Hit::DeskClose(i)) => post(multitask::DESK_CLOSE, i, 0),
                    Some(Hit::NewDesk) => post(multitask::DESK_NEW, 0, 0),
                    Some(Hit::DeskName(i)) => {
                        if self.naming.is_none() {
                            self.naming = Some((i, self.desks[i].name.clone()));
                            self.render(win);
                        }
                    }
                    None => self.hide(win),
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = self.point(win, &m);
                if let (Some(Hit::Tile(k)), Some(to)) = (self.hit(x, y), self.reply_to)
                    && let Some(&i) = self.view.get(k)
                {
                    to.post(multitask::DESK_MENU, self.tiles[i].hwnd.to_param(), 0);
                }
                Some(0)
            }
            WM_MBUTTONUP => {
                // Middle click closes, as on a tab.
                let (x, y) = self.point(win, &m);
                if let Some(Hit::Tile(k) | Hit::Close(k)) = self.hit(x, y) {
                    self.close_window(win, k);
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders Task View over the real open windows (titles and icons; live thumbnails exist only
/// on screen, so their places are drawn empty), for design review. `CROWSHELL_SNAPSHOT_WINDOWS`:
/// over so many made-up ones, on a screen of `CROWSHELL_SNAPSHOT_SCREEN`.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut t = TaskView::new(Default::default())?;
    let me = std::process::id();
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let px = dpi::to_px(22.0, d).max(16) as u32;
    t.tiles = crow_win32::toplevel::enumerate()
        .into_iter()
        .filter(|h| {
            crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
                && h.process_id() != Some(me)
        })
        .take(9)
        .map(|h| {
            let exe = h
                .process_id()
                .and_then(|p| crow_win32::process::image_path(p).ok());
            Tile {
                hwnd: h,
                title: h.title(),
                app: String::new(),
                icon: crow_win32::icon::file_icon_sized(exe.as_deref().unwrap_or(""), px)
                    .and_then(|i| t.renderer.image_from_icon(&i).ok()),
                thumb: None,
                everywhere: false,
            }
        })
        .collect();
    let made_up = std::env::var("CROWSHELL_SNAPSHOT_WINDOWS").ok();
    if let Some(n) = made_up.and_then(|n| n.parse::<usize>().ok()) {
        t.tiles = (0..n)
            .map(|i| Tile {
                hwnd: Hwnd::default(),
                title: ["Music", &"A title that goes on and on. ".repeat(9)][i % 2].into(),
                app: String::new(),
                icon: None,
                thumb: None,
                everywhere: i == 2,
            })
            .collect();
    }
    // Made-up desktops: these windows, and others.
    let display = crow_win32::monitor::primary().map_or(PxRect::default(), |m| m.monitor);
    let place = |h: &Hwnd| Some((*h, h.rect().filter(|_| !h.is_minimized())?));
    let shown: Vec<Hwnd> = t.tiles.iter().map(|t| t.hwnd).collect();
    let some = |skip: usize| {
        shown
            .iter()
            .skip(skip)
            .step_by(2)
            .filter_map(place)
            .collect()
    };
    let cards = vec![
        Card {
            name: "Desktop 1".into(),
            current: true,
            windows: some(0),
        },
        Card {
            name: "Games".into(),
            current: false,
            windows: some(1),
        },
        Card {
            name: "Desktop 3".into(),
            current: false,
            windows: Vec::new(),
        },
    ];
    t.take_desks(cards, display, None);
    t.refilter();
    t.selected = 1.min(t.view.len().saturating_sub(1));
    t.hover = Some(Hit::Tile(t.selected));
    let (w, h) = match crate::snapshot_screen() {
        Some(size) => size,
        None => (dpi::to_px(1600.0, d), dpi::to_px(900.0, d)),
    };
    let d = t.cover((w, h), d);
    t.renderer.snapshot(w as u32, h as u32, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        t.draw(c);
    })?;
    println!("task view snapshot {path}");
    Ok(())
}
