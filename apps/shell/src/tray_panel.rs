//! The "Background apps" panel behind the dock's chevron: running apps that live in the
//! notification area (see `crow_win32::tray`), as a grid of icons with names.
//!
//! Its own window and handler, like the menu: the dock fills the [`Mailbox`] and posts [`SHOW`];
//! the panel posts [`PICKED`] back with the app's index in `wparam` and `lparam` = 1 for a
//! right-click, or [`TOGGLE_HOST`] in `wparam` for the "Real tray icons" switch in its footer
//! (ADR-0004). It takes focus while open and closes on a pick, Esc, or a click elsewhere.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

pub const SHOW: u32 = WM_APP + 50;
pub const PICKED: u32 = WM_APP + 51;
const FRAME: u32 = WM_APP + 52;
/// `wparam` of [`PICKED`] for the footer switch.
pub const TOGGLE_HOST: usize = usize::MAX;

const COLS: usize = 4;
const TILE: f32 = 78.0;
const GAP: f32 = 4.0;
const PAD: f32 = 10.0;
const HEADER: f32 = 34.0;
const FOOTER: f32 = 44.0;
const ICON: f32 = 32.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;

pub struct App {
    pub name: Vec<u16>,
    pub icon: Option<Image>,
}

pub struct Request {
    pub apps: Vec<App>,
    /// Bottom center of the panel, virtual-screen pixels.
    pub bottom_center: (i32, i32),
    pub reply_to: Win,
    /// The tray host is on (footer switch state).
    pub host_on: bool,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    name: TextStyle,
    header: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
    small: TextStyle,
    surface: Option<LayeredSurface>,
    host_on: bool,
    footer_hover: bool,
    apps: Vec<App>,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    hover: Option<usize>,
    visible: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Panel {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            name: renderer.text_style(FONT, 11.0, N, Align::Center)?,
            header: renderer.text_style(FONT, 12.0, S, Align::Leading)?,
            empty: renderer.text_style(FONT, 12.0, N, Align::Center)?,
            glyph: renderer.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            small: renderer.text_style(FONT, 11.5, N, Align::Leading)?,
            host_on: false,
            footer_hover: false,
            renderer,
            mailbox,
            surface: None,
            apps: Vec::new(),
            reply_to: None,
            rect: None,
            hover: None,
            visible: false,
            frame_pending: false,
        })
    }

    fn panel_size(&self) -> (f32, f32) {
        let cols = COLS.min(self.apps.len().max(1)) as f32;
        let rows = self.apps.len().div_ceil(COLS).max(1) as f32;
        (
            2.0 * PAD + cols * TILE + (cols - 1.0) * GAP,
            HEADER + PAD + rows * TILE + (rows - 1.0) * GAP + FOOTER,
        )
    }

    /// The footer switch row, in window DIPs.
    fn footer(&self) -> Rect {
        let (pw, ph) = self.panel_size();
        Rect::new(
            MARGIN + 6.0,
            MARGIN + ph - FOOTER + 4.0,
            pw - 12.0,
            FOOTER - 10.0,
        )
    }

    fn tile(&self, i: usize) -> Rect {
        let (row, col) = (i / COLS, i % COLS);
        Rect::new(
            MARGIN + PAD + col as f32 * (TILE + GAP),
            MARGIN + HEADER + row as f32 * (TILE + GAP),
            TILE,
            TILE,
        )
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.apps.len()).find(|&i| self.tile(i).contains(x, y))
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
        self.apps = req.apps;
        self.host_on = req.host_on;
        self.footer_hover = false;
        self.reply_to = Some(req.reply_to);
        self.hover = None;
        let d = win.dpi();
        let (pw, ph) = self.panel_size();
        let w = dpi::to_px(pw + 2.0 * MARGIN, d);
        let h = dpi::to_px(ph + 2.0 * MARGIN, d);
        let (cx, bottom) = req.bottom_center;
        let bottom = bottom + dpi::to_px(MARGIN, d);
        self.rect = Some(PxRect {
            left: cx - w / 2,
            top: bottom - h,
            right: cx - w / 2 + w,
            bottom,
        });
        self.visible = true;
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("background apps panel: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.set_visible(false);
        }
    }

    fn pick(&mut self, win: Win, i: usize, right: bool) {
        self.hide(win);
        if let Some(to) = self.reply_to {
            to.post(PICKED, i, right as isize);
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
            eprintln!("background apps panel draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let (pw, ph) = self.panel_size();
        let p = Rect::new(MARGIN, MARGIN, pw, ph);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        c.text(
            &utf16("Background apps"),
            &self.header,
            Rect::new(p.x + PAD + 4.0, p.y, p.w - 2.0 * PAD, HEADER),
            MUTED,
        );
        if self.apps.is_empty() {
            c.text(
                &utf16("None running"),
                &self.empty,
                Rect::new(p.x, p.y + HEADER, p.w, TILE),
                FAINT,
            );
        }
        for (i, app) in self.apps.iter().enumerate() {
            let t = self.tile(i);
            if self.hover == Some(i) {
                c.fill_round_rect(t, 12.0, CARD_HOVER);
            }
            let ir = Rect::new(t.x + (t.w - ICON) / 2.0, t.y + 10.0, ICON, ICON);
            match &app.icon {
                Some(img) => c.image(img, ir, 1.0),
                None => c.text(&utf16("\u{E7C4}"), &self.glyph, ir, MUTED),
            }
            c.text(
                &app.name,
                &self.name,
                Rect::new(t.x + 4.0, ir.bottom() + 6.0, t.w - 8.0, 20.0),
                TEXT,
            );
        }
        let f = self.footer();
        c.fill_rect(Rect::new(f.x + 4.0, f.y - 4.0, f.w - 8.0, 1.0), BORDER);
        if self.footer_hover {
            c.fill_round_rect(f, 10.0, CARD_HOVER);
        }
        c.text(
            &utf16("Real tray icons and menus"),
            &self.small,
            Rect::new(f.x + 10.0, f.y, f.w - 70.0, f.h),
            TEXT,
        );
        let sw = Rect::new(
            f.right() - 10.0 - 34.0,
            f.y + (f.h - 18.0) / 2.0,
            34.0,
            18.0,
        );
        c.fill_round_rect(
            sw,
            9.0,
            if self.host_on {
                ACCENT
            } else {
                Color::rgba(255, 255, 255, 0.16)
            },
        );
        let kx = if self.host_on {
            sw.right() - 9.0
        } else {
            sw.x + 9.0
        };
        c.fill_ellipse(kx, sw.y + 9.0, 6.5, 6.5, TEXT);
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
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
            WM_KEYDOWN if m.vkey() == VK_ESCAPE.0 => {
                self.hide(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.tile_at(x, y);
                let fh = self.footer().contains(x, y);
                if h != self.hover || fh != self.footer_hover {
                    self.hover = h;
                    self.footer_hover = fh;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.tile_at(x, y) {
                    Some(i) => self.pick(win, i, m.id == WM_RBUTTONUP),
                    None if self.footer().contains(x, y) => self.pick(win, TOGGLE_HOST, false),
                    None => {
                        let (pw, ph) = self.panel_size();
                        if !Rect::new(MARGIN, MARGIN, pw, ph).contains(x, y) {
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

/// Renders the panel with the given apps to a PNG, for design review.
pub fn snapshot(path: &str, apps: Vec<App>) -> crow_win32::Result<i32> {
    let mut p = Panel::new(Default::default())?;
    p.apps = apps;
    p.host_on = std::env::var_os("CROWSHELL_SNAPSHOT_TRAY_HOST").is_some();
    p.hover = (p.apps.len() > 1).then_some(1);
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (pw, ph) = p.panel_size();
    let (w, h) = (
        dpi::to_px(pw + 2.0 * MARGIN, d) as u32,
        dpi::to_px(ph + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("background apps snapshot {path}: {} apps", p.apps.len());
    Ok(0)
}
