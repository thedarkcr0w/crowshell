//! The "Background apps" panel behind the dock's chevron: running apps that live in the
//! notification area (see `crow_win32::tray`), as a grid of icons with names.
//!
//! Its own window and handler, like the menu: the dock fills the [`Mailbox`] and posts [`SHOW`];
//! the panel posts [`PICKED`] back with the app's index in `wparam` and how it was clicked in
//! `lparam` ([`click_of`]). It takes focus while open and closes on a pick, Esc, or a click
//! elsewhere; after a click on a hosted icon only when no second one follows, as some apps
//! open on a double click only.
//! A right-click on a hosted icon (ADR-0004) keeps it open while the app shows its own menu;
//! the dock posts [`HIDE`] when that menu closes or another app comes to the front.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::trayhost::Click;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

pub const SHOW: u32 = WM_APP + 50;
pub const PICKED: u32 = WM_APP + 51;
const FRAME: u32 = WM_APP + 52;
/// No second click came.
const T_CLICK: usize = 0x7A01;
/// Closes the panel (the dock, after an app's menu closed).
pub const HIDE: u32 = WM_APP + 53;

const COLS: usize = 4;
const TILE: f32 = 78.0;
const GAP: f32 = 4.0;
const PAD: f32 = 10.0;
const HEADER: f32 = 34.0;
const ICON: f32 = 32.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;

/// How an icon was clicked, as [`PICKED`] tells it.
const CLICKS: [Click; 6] = [
    Click::Left,
    Click::Right,
    Click::Middle,
    Click::Double,
    Click::Enter,
    Click::Menu,
];

pub fn click_of(lparam: isize) -> Click {
    let i = usize::try_from(lparam).unwrap_or(0);
    CLICKS.get(i).copied().unwrap_or(Click::Left)
}

pub struct App {
    pub name: Vec<u16>,
    pub icon: Option<Image>,
}

pub struct Request {
    pub apps: Vec<App>,
    /// Where it opens.
    pub spot: crate::place::Spot,
    pub reply_to: Win,
    /// The first `hosted` apps are icons in the tray host: right-clicks open their own menus.
    pub hosted: usize,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    name: TextStyle,
    header: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    hosted: usize,
    /// An app's own menu is open over the panel: losing focus does not close it.
    menu_open: bool,
    /// The hosted icon clicked a moment ago.
    clicked: Option<usize>,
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
            renderer,
            mailbox,
            surface: None,
            appear: Default::default(),
            hosted: 0,
            menu_open: false,
            clicked: None,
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
            HEADER + PAD + rows * TILE + (rows - 1.0) * GAP,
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
        self.hosted = req.hosted;
        self.menu_open = false;
        self.clicked = None;
        self.reply_to = Some(req.reply_to);
        self.hover = None;
        let (pw, ph) = self.panel_size();
        let d = req.spot.fit(win, pw, ph);
        let w = dpi::to_px(pw + 2.0 * MARGIN, d);
        let h = dpi::to_px(ph + 2.0 * MARGIN, d);
        self.rect = Some(req.spot.window(w, h, dpi::to_px(MARGIN, d)));
        self.visible = true;
        self.appear.begin(win, req.spot.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("background apps panel: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        win.kill_timer(T_CLICK);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
        }
    }

    fn pick(&mut self, win: Win, i: usize, click: Click) {
        let hosted = i < self.hosted;
        let again = self.clicked.take() == Some(i);
        win.kill_timer(T_CLICK);
        let click = match click {
            Click::Left if hosted && again => Click::Double,
            c => c,
        };
        match click {
            // The app shows its own menu now; stay open behind it.
            Click::Right | Click::Menu if hosted => self.menu_open = true,
            // Perhaps the first click of two.
            Click::Left if hosted => {
                self.clicked = Some(i);
                win.set_timer(T_CLICK, crow_win32::inputprefs::double_click_ms());
            }
            _ => self.hide(win),
        }
        if let Some(to) = self.reply_to {
            let how = CLICKS.iter().position(|c| *c == click).unwrap_or(0);
            to.post(PICKED, i, how as isize);
        }
    }

    /// The arrow keys go through the icons, Enter clicks one, the menu key is the right
    /// button. Whether the key was one of these.
    fn key(&mut self, win: Win, k: u16) -> bool {
        let n = self.apps.len();
        let at = self.hover;
        let step = |by: isize| match at {
            None => (n > 0).then_some(0),
            Some(i) => i.checked_add_signed(by).filter(|i| *i < n).or(at),
        };
        self.hover = match k {
            k if k == VK_RIGHT.0 => step(1),
            k if k == VK_LEFT.0 => step(-1),
            k if k == VK_DOWN.0 => step(COLS as isize),
            k if k == VK_UP.0 => step(-(COLS as isize)),
            k if k == VK_TAB.0 && key_down(VK_SHIFT) => step(-1),
            k if k == VK_TAB.0 => step(1),
            k if k == VK_HOME.0 => (n > 0).then_some(0),
            k if k == VK_END.0 => n.checked_sub(1),
            // Return and Space; the menu key and Shift+F10.
            0x0D | 0x20 | 0x5D | 0x79 => {
                let menu = k == 0x5D || k == 0x79;
                if k == 0x79 && !key_down(VK_SHIFT) {
                    return false;
                }
                if let Some(i) = at {
                    self.pick(win, i, if menu { Click::Menu } else { Click::Enter });
                }
                return true;
            }
            _ => return false,
        };
        self.request_frame(win);
        true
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
            eprintln!("background apps panel draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let (pw, ph) = self.panel_size();
        let p = Rect::new(MARGIN, MARGIN, pw, ph);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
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
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    if !self.menu_open {
                        self.hide(win);
                    }
                } else {
                    self.menu_open = false;
                }
                None
            }
            HIDE => {
                self.menu_open = false;
                self.hide(win);
                Some(0)
            }
            WM_KEYDOWN if m.vkey() == VK_ESCAPE.0 => {
                self.hide(win);
                Some(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if self.key(win, m.vkey()) => Some(0),
            WM_TIMER if m.wparam == T_CLICK => {
                win.kill_timer(T_CLICK);
                self.clicked = None;
                self.hide(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.tile_at(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = self.point(win, &m);
                let click = match m.id {
                    WM_RBUTTONUP => Click::Right,
                    WM_MBUTTONUP => Click::Middle,
                    _ => Click::Left,
                };
                match self.tile_at(x, y) {
                    Some(i) => self.pick(win, i, click),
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
