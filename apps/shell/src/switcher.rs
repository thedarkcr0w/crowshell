//! The window switcher (replaces Windows' Alt+Tab): open windows, most recent first, as tiles
//! with a live DWM thumbnail, the app's icon and the title, centered on the monitor under the
//! cursor. It never takes the focus: the keyboard hook drives it (`crow_win32::winkey`), and
//! the dock forwards [`SHOW`], [`STEP`], [`COMMIT`] and [`HIDE`]. Hovering a tile selects it; a
//! click switches to it.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::Thumbnail;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 90;
/// `wparam` 1: next, 0: previous, 2: the row above, 3: the one below.
pub const STEP: u32 = WM_APP + 91;
pub const COMMIT: u32 = WM_APP + 92;
pub const HIDE: u32 = WM_APP + 93;
/// Closes the selected window.
pub const CLOSE: u32 = WM_APP + 95;
const FRAME: u32 = WM_APP + 94;

const TILE_W: f32 = 236.0;
const TILE_H: f32 = 184.0;
const THUMB_H: f32 = 136.0;
const GAP: f32 = 10.0;
const PAD: f32 = 16.0;
const RADIUS: f32 = 20.0;
const MARGIN: f32 = 24.0;
const COLS: usize = 6;
const MAX: usize = 18;

pub struct Request {
    pub windows: Vec<Hwnd>,
    /// Which tile starts selected (1: the window before the current one).
    pub selected: usize,
    /// Work area of the monitor to center on.
    pub work: PxRect,
    /// It stays, with the keyboard, until a window is chosen (Ctrl+Alt+Tab).
    pub stay: bool,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Tile {
    hwnd: Hwnd,
    title: Vec<u16>,
    icon: Option<Image>,
    thumb: Option<Thumbnail>,
}

pub struct Switcher {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    empty: TextStyle,
    surface: Option<LayeredSurface>,
    tiles: Vec<Tile>,
    selected: usize,
    rect: Option<PxRect>,
    /// What it is in the middle of.
    work: PxRect,
    /// Where the pointer was when it opened: it selects nothing before it is moved.
    pointer: Option<(i32, i32)>,
    visible: bool,
    stay: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Switcher {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            title: r.text_style(FONT, 12.0, S, Align::Leading)?,
            empty: r.text_style(FONT, 13.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            tiles: Vec::new(),
            selected: 0,
            rect: None,
            work: PxRect::default(),
            pointer: None,
            visible: false,
            stay: false,
            frame_pending: false,
        })
    }

    fn grid(&self) -> (usize, usize) {
        let n = self.tiles.len().max(1);
        let cols = n.min(COLS);
        (cols, n.div_ceil(cols))
    }

    fn panel(&self) -> Rect {
        let (cols, rows) = self.grid();
        Rect::new(
            MARGIN,
            MARGIN,
            2.0 * PAD + cols as f32 * TILE_W + (cols - 1) as f32 * GAP,
            2.0 * PAD + rows as f32 * TILE_H + (rows - 1) as f32 * GAP,
        )
    }

    fn tile(&self, i: usize) -> Rect {
        let (row, col) = (i / COLS, i % COLS);
        Rect::new(
            MARGIN + PAD + col as f32 * (TILE_W + GAP),
            MARGIN + PAD + row as f32 * (TILE_H + GAP),
            TILE_W,
            TILE_H,
        )
    }

    fn thumb_area(&self, i: usize) -> Rect {
        let t = self.tile(i);
        Rect::new(t.x + 10.0, t.y + 40.0, t.w - 20.0, THUMB_H)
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
        self.tiles.clear(); // unregisters old thumbnails
        self.work = req.work;
        win.go_to_display((req.work.left, req.work.top));
        let d = win.dpi();
        let px = dpi::to_px(20.0, d).max(16) as u32;
        self.tiles = req
            .windows
            .into_iter()
            .take(MAX)
            .map(|h| Tile {
                hwnd: h,
                title: utf16(&h.title()),
                icon: crow_win32::icon::window_icon(h, 30)
                    .and_then(|i| self.renderer.image_from_icon(&i).ok())
                    .or_else(|| {
                        let exe = h
                            .process_id()
                            .and_then(|p| crow_win32::process::image_path(p).ok())?;
                        crow_win32::icon::file_icon_sized(&exe, px)
                            .and_then(|i| self.renderer.image_from_icon(&i).ok())
                    }),
                thumb: Thumbnail::register(win.hwnd(), h).ok(),
            })
            .collect();
        self.selected = req.selected.min(self.tiles.len().saturating_sub(1));
        self.pointer = monitor::cursor();
        self.visible = true;
        self.fit(win);
        self.stay = req.stay && win.show_and_activate();
        if !self.stay {
            win.set_visible(true);
        }
    }

    /// The keyboard, while it stays.
    /// As large as the windows need, in the middle of the screen.
    fn fit(&mut self, win: Win) {
        let d = win.dpi();
        let p = self.panel();
        let w = dpi::to_px(p.w + 2.0 * MARGIN, d);
        let h = dpi::to_px(p.h + 2.0 * MARGIN, d);
        let cx = (self.work.left + self.work.right) / 2;
        let cy = (self.work.top + self.work.bottom) / 2;
        self.rect = Some(PxRect {
            left: cx - w / 2,
            top: cy - h / 2,
            right: cx - w / 2 + w,
            bottom: cy - h / 2 + h,
        });
        self.render(win);
        self.place_thumbnails(d);
    }

    /// To the row above or below.
    fn step_row(&mut self, win: Win, down: bool) {
        let to = match down {
            true => Some(self.selected + COLS),
            false => self.selected.checked_sub(COLS),
        };
        if let Some(to) = to.filter(|t| *t < self.tiles.len()) {
            self.selected = to;
            self.request_frame(win);
        }
    }

    /// Asks the selected window to close.
    fn close_selected(&mut self, win: Win) {
        if self.selected < self.tiles.len() {
            self.tiles.remove(self.selected).hwnd.request_close();
            self.selected = self.selected.min(self.tiles.len().saturating_sub(1));
            self.fit(win);
        }
    }

    fn key(&mut self, win: Win, k: u16) {
        match k {
            k if k == VK_TAB.0 => self.step(win, !key_down(VK_SHIFT)),
            k if k == VK_RIGHT.0 => self.step(win, true),
            k if k == VK_LEFT.0 => self.step(win, false),
            k if k == VK_DOWN.0 || k == VK_UP.0 => self.step_row(win, k == VK_DOWN.0),
            k if k == VK_DELETE.0 => self.close_selected(win),
            k if k == VK_RETURN.0 || k == 0x20 => self.commit(win),
            k if k == VK_ESCAPE.0 => self.hide(win),
            _ => {}
        }
    }

    fn place_thumbnails(&self, d: u32) {
        for (i, t) in self.tiles.iter().enumerate() {
            let Some(th) = &t.thumb else { continue };
            let area = self.thumb_area(i);
            let (sw, sh) = th.source_size().unwrap_or((16, 9));
            let (sw, sh) = (sw.max(1) as f32, sh.max(1) as f32);
            let s = (area.w / sw).min(area.h / sh);
            let (tw, tht) = (sw * s, sh * s);
            let x = area.x + (area.w - tw) / 2.0;
            let y = area.y + (area.h - tht) / 2.0;
            let r = PxRect {
                left: dpi::to_px(x, d),
                top: dpi::to_px(y, d),
                right: dpi::to_px(x + tw, d),
                bottom: dpi::to_px(y + tht, d),
            };
            let _ = th.place(r);
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            self.stay = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.tiles.clear();
        }
    }

    /// Switches to the selected window and closes.
    fn commit(&mut self, win: Win) {
        if let Some(t) = self.tiles.get(self.selected) {
            let h = t.hwnd;
            if h.is_minimized() && h.is_visible() {
                h.show_restored();
            }
            crate::multitask::bring(h);
        }
        self.hide(win);
    }

    fn step(&mut self, win: Win, forward: bool) {
        let n = self.tiles.len();
        if n == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
        self.request_frame(win);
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
            eprintln!("switcher draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let p = self.panel();
        c.shadow(p, RADIUS, 8.0, 28.0, Color::rgba(0, 0, 0, 0.5));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 48.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        if self.tiles.is_empty() {
            c.text(&utf16("No open windows"), &self.empty, p, FAINT);
            return;
        }
        for (i, t) in self.tiles.iter().enumerate() {
            let r = self.tile(i);
            let sel = i == self.selected;
            if sel {
                c.fill_round_rect(r, 14.0, Color::rgba(255, 255, 255, 0.14));
                c.stroke_round_rect(r.inset(1.0, 1.0), 13.0, ACCENT, 2.0);
            }
            let ir = Rect::new(r.x + 12.0, r.y + 10.0, 20.0, 20.0);
            if let Some(img) = &t.icon {
                c.image(img, ir, 1.0);
            }
            c.text(
                &t.title,
                &self.title,
                Rect::new(r.x + 40.0, r.y + 6.0, r.w - 50.0, 28.0),
                if sel { TEXT } else { MUTED },
            );
            if t.thumb.is_none() {
                c.fill_round_rect(self.thumb_area(i), 8.0, Color::rgba(0, 0, 0, 0.25));
            }
        }
    }

    fn tile_at(&self, win: Win, m: &Msg) -> Option<usize> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        (0..self.tiles.len()).find(|&i| self.tile(i).contains(x, y))
    }
}

impl WindowHandler for Switcher {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            SHOW => {
                self.show(win);
                Some(0)
            }
            STEP => {
                match m.wparam {
                    0 | 1 => self.step(win, m.wparam == 1),
                    row => self.step_row(win, row == 3),
                }
                Some(0)
            }
            CLOSE => {
                self.close_selected(win);
                Some(0)
            }
            COMMIT => {
                if self.visible {
                    self.commit(win);
                }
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
            WM_KEYDOWN if self.stay => {
                self.key(win, m.vkey());
                Some(0)
            }
            WM_ACTIVATE => {
                if self.stay && (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_MOUSEMOVE => {
                // Windows tells of the pointer too when a window opens under it.
                let moved = monitor::cursor() != self.pointer;
                if moved {
                    self.pointer = None;
                }
                if let Some(i) = self.tile_at(win, &m).filter(|_| moved)
                    && i != self.selected
                {
                    self.selected = i;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                if let Some(i) = self.tile_at(win, &m) {
                    self.selected = i;
                    self.commit(win);
                }
                Some(0)
            }
            _ => None,
        }
    }
}
