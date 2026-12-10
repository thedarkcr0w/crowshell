//! Task View (replaces Windows' Win+Tab): every open window as a large tile with a live DWM
//! thumbnail, its icon and title, over the dimmed monitor the cursor is on. Unlike the Alt+Tab
//! switcher it takes the focus and stays until dismissed: typing filters by title or app,
//! arrows move, Enter or a click switches, the tile's close button (or Delete) asks the window
//! to close, Esc or a click on the backdrop dismisses.
//!
//! Its own window and handler: the dock posts [`SHOW`] with the windows in the [`Mailbox`];
//! the panel posts [`CLOSED`] back.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::Thumbnail;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 110;
pub const CLOSED: u32 = WM_APP + 111;
pub const HIDE: u32 = WM_APP + 112;
const FRAME: u32 = WM_APP + 113;

const TOP: f32 = 96.0;
const SIDE: f32 = 48.0;
const GAP: f32 = 22.0;
const HEAD: f32 = 40.0;
const MAX_TILE: f32 = 420.0;
const ASPECT: f32 = 0.6;

pub struct Request {
    pub windows: Vec<Hwnd>,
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
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Tile(usize),
    Close(usize),
}

pub struct TaskView {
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
    rect: Option<PxRect>,
    size: (f32, f32),
    reply_to: Option<Win>,
    visible: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl TaskView {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            title: r.text_style(FONT, 12.5, S, Align::Leading)?,
            heading: r.text_style(FONT_DISPLAY, 20.0, S, Align::Leading)?,
            hint: r.text_style(FONT, 12.5, N, Align::Leading)?,
            empty: r.text_style(FONT, 14.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            tiles: Vec::new(),
            view: Vec::new(),
            query: String::new(),
            selected: 0,
            hover: None,
            rect: None,
            size: (1280.0, 720.0),
            reply_to: None,
            visible: false,
            frame_pending: false,
        })
    }

    /// Columns and tile width that fit the filtered windows in the area, largest first.
    fn grid(&self) -> (usize, f32) {
        let n = self.view.len().max(1);
        let (aw, ah) = (self.size.0 - 2.0 * SIDE, self.size.1 - TOP - SIDE);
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
        (best.0, best.1.max(120.0))
    }

    /// The rectangle of the `k`-th filtered tile, centered row by row.
    fn tile_rect(&self, k: usize) -> Rect {
        let (cols, w) = self.grid();
        let h = HEAD + w * ASPECT;
        let n = self.view.len();
        let rows = n.div_ceil(cols).max(1);
        let total_h = rows as f32 * h + (rows - 1) as f32 * GAP;
        let top = TOP + ((self.size.1 - TOP - SIDE) - total_h).max(0.0) / 2.0;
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
        let d = win.dpi();
        let px = dpi::to_px(22.0, d).max(16) as u32;
        self.tiles = req
            .windows
            .into_iter()
            .map(|h| {
                let exe = h
                    .process_id()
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
                }
            })
            .collect();
        self.query.clear();
        self.selected = 0;
        self.hover = None;
        self.refilter();
        let w = req.work.width();
        let h = req.work.height();
        self.size = (dpi::to_dips(w, d), dpi::to_dips(h, d));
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
        h.activate();
    }

    fn close_window(&mut self, win: Win, k: usize) {
        let Some(&i) = self.view.get(k) else { return };
        self.tiles[i].hwnd.request_close();
        self.tiles.remove(i);
        self.refilter();
        if self.tiles.is_empty() {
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
            .unwrap_or_else(|| LayeredSurface::popup(win));
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("task view draw failed: {e}");
        }
        self.place_thumbnails(win.dpi());
    }

    /// Places each visible tile's thumbnail (aspect kept, centered); hides filtered ones.
    fn place_thumbnails(&self, d: u32) {
        for (i, t) in self.tiles.iter().enumerate() {
            let Some(th) = &t.thumb else { continue };
            let Some(k) = self.view.iter().position(|&v| v == i) else {
                let _ = th.place(PxRect::default());
                continue;
            };
            let area = self.thumb_area(k);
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
            let hover = matches!(self.hover, Some(Hit::Tile(x) | Hit::Close(x)) if x == k);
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
            let close_w = if hover || sel { 40.0 } else { 12.0 };
            c.text(
                &utf16(if t.title.is_empty() { &t.app } else { &t.title }),
                &self.title,
                Rect::new(r.x + 42.0, r.y + 4.0, r.w - 42.0 - close_w, 32.0),
                if sel || hover { TEXT } else { MUTED },
            );
            if t.thumb.is_none() {
                c.fill_round_rect(self.thumb_area(k), 10.0, Color::rgba(0, 0, 0, 0.3));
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

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        (0..self.view.len()).find_map(|k| {
            if self.close_rect(k).contains(x, y) {
                Some(Hit::Close(k))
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
        match m.id {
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
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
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
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    if let Some(Hit::Tile(k) | Hit::Close(k)) = h {
                        self.selected = k;
                    }
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.hit(x, y) {
                    Some(Hit::Tile(k)) => self.switch_to(win, k),
                    Some(Hit::Close(k)) => self.close_window(win, k),
                    None => self.hide(win),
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
/// on screen, so their places are drawn empty), for design review.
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
            }
        })
        .collect();
    t.refilter();
    t.selected = 1.min(t.view.len().saturating_sub(1));
    t.hover = Some(Hit::Tile(t.selected));
    t.size = (1600.0, 900.0);
    let (w, h) = (
        dpi::to_px(t.size.0, d) as u32,
        dpi::to_px(t.size.1, d) as u32,
    );
    t.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        t.draw(c);
    })?;
    println!("task view snapshot {path}");
    Ok(())
}
