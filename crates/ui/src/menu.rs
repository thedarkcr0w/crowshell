//! A small glass context menu (dock apps and clock, Files items).
//!
//! Its own window and handler. The dock puts a [`Request`] into the shared [`Mailbox`] and
//! posts [`SHOW`]; the menu posts [`PICKED`] back to the dock with the item id in `wparam`.
//! Neither side calls into the other, so neither handler can be re-entered. The menu takes
//! focus while open and closes on a pick, Esc, or a click anywhere else.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crow_theme::*;

pub const SHOW: u32 = WM_APP + 30;
/// Posted to the requesting window: `wparam` = the picked item's id.
pub const PICKED: u32 = WM_APP + 31;
const FRAME: u32 = WM_APP + 32;

const WIDTH: f32 = 236.0;
const PAD: f32 = 6.0;
const ITEM_H: f32 = 34.0;
const HEADER_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
const RADIUS: f32 = 14.0;
const MARGIN: f32 = 20.0;

#[derive(Clone, Debug)]
pub enum Entry {
    Header(String),
    Item {
        id: usize,
        glyph: char,
        label: String,
        danger: bool,
    },
    Separator,
}

/// Where the menu goes relative to `Request::at` (virtual-screen pixels).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// Centered above the point (for the dock).
    Above,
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
            Entry::Item { .. } => ITEM_H,
            Entry::Separator => SEP_H,
        }
    }
}

pub struct Menu {
    mailbox: Mailbox,
    renderer: Renderer,
    label: TextStyle,
    header: TextStyle,
    glyph: TextStyle,
    surface: Option<LayeredSurface>,
    entries: Vec<Entry>,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    hover: Option<usize>,
    visible: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Menu {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            label: renderer.text_style(FONT, 12.5, N, Align::Leading)?,
            header: renderer.text_style(FONT, 11.5, S, Align::Leading)?,
            glyph: renderer.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            renderer,
            mailbox,
            surface: None,
            entries: Vec::new(),
            reply_to: None,
            rect: None,
            hover: None,
            visible: false,
            frame_pending: false,
        })
    }

    fn panel_h(&self) -> f32 {
        2.0 * PAD + self.entries.iter().map(Entry::height).sum::<f32>()
    }

    /// Rectangles of the entries, relative to the panel.
    fn rows(&self) -> Vec<Rect> {
        let mut y = PAD;
        self.entries
            .iter()
            .map(|e| {
                let r = Rect::new(PAD, y, WIDTH - 2.0 * PAD, e.height());
                y += e.height();
                r
            })
            .collect()
    }

    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rows()
            .iter()
            .zip(&self.entries)
            .position(|(r, e)| matches!(e, Entry::Item { .. }) && r.contains(x, y))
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
        self.entries = req.entries;
        self.reply_to = Some(req.reply_to);
        self.hover = None;
        let d = win.dpi();
        let w = dpi::to_px(WIDTH + 2.0 * MARGIN, d);
        let h = dpi::to_px(self.panel_h() + 2.0 * MARGIN, d);
        let m = dpi::to_px(MARGIN, d);
        let (x, y) = req.at;
        let (left, top) = match req.placement {
            Placement::Above => (x - w / 2, y + m - h),
            Placement::AtCursor => {
                // The panel sits `m` inside the window; keep the panel on the display.
                let (mut l, mut t) = (x - m, y - m);
                if let Some(mon) = crow_win32::monitor::containing(x, y) {
                    let work = mon.work;
                    if t + h - m > work.bottom {
                        t = y - h + m; // open upward
                    }
                    if l + w - m > work.right {
                        l = x - w + m; // open leftward
                    }
                }
                (l, t)
            }
        };
        self.rect = Some(PxRect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        });
        self.visible = true;
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("menu activation refused (foreground lock)");
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.set_visible(false);
        }
    }

    fn pick(&mut self, win: Win, index: usize) {
        if let Some(Entry::Item { id, .. }) = self.entries.get(index) {
            let id = *id;
            self.hide(win);
            if let Some(to) = self.reply_to {
                to.post(PICKED, id, 0);
            }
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
        let panel = Rect::new(MARGIN, MARGIN, WIDTH, self.panel_h());
        c.shadow(panel, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(panel, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(panel.x + 1.0, panel.y + 1.0, panel.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(panel.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        for (i, (e, r)) in self.entries.iter().zip(self.rows()).enumerate() {
            let r = r.offset(MARGIN, MARGIN);
            match e {
                Entry::Header(t) => {
                    c.text(&utf16(t), &self.header, r.inset(10.0, 0.0), MUTED);
                }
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
                    let hover = self.hover == Some(i);
                    if hover {
                        let bg = if *danger {
                            RED.with_alpha(0.85)
                        } else {
                            CARD_HOVER
                        };
                        c.fill_round_rect(r, 9.0, bg);
                    }
                    let color = if *danger && !hover { RED } else { TEXT };
                    c.text(
                        &utf16(&glyph.to_string()),
                        &self.glyph,
                        Rect::new(r.x + 6.0, r.y, 24.0, r.h),
                        color,
                    );
                    c.text(
                        &utf16(label),
                        &self.label,
                        Rect::new(r.x + 36.0, r.y, r.w - 44.0, r.h),
                        color,
                    );
                }
            }
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d) - MARGIN, dpi::to_dips(y, d) - MARGIN)
    }
}

impl WindowHandler for Menu {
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
            WM_KEYDOWN => {
                let k = m.vkey();
                let items: Vec<usize> = (0..self.entries.len())
                    .filter(|&i| matches!(self.entries[i], Entry::Item { .. }))
                    .collect();
                if k == VK_ESCAPE.0 {
                    self.hide(win);
                } else if k == VK_RETURN.0 {
                    if let Some(i) = self.hover {
                        self.pick(win, i);
                    }
                } else if k == VK_DOWN.0 || k == VK_UP.0 {
                    let pos = self.hover.and_then(|h| items.iter().position(|&i| i == h));
                    let next = match (pos, k == VK_DOWN.0) {
                        (None, _) => items.first().copied(),
                        (Some(p), true) => items.get((p + 1).min(items.len() - 1)).copied(),
                        (Some(p), false) => items.get(p.saturating_sub(1)).copied(),
                    };
                    self.hover = next;
                    self.request_frame(win);
                } else {
                    return None;
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let hover = self.item_at(x, y);
                if hover != self.hover {
                    self.hover = hover;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.item_at(x, y) {
                    Some(i) => self.pick(win, i),
                    None if !Rect::new(0.0, 0.0, WIDTH, self.panel_h()).contains(x, y) => {
                        self.hide(win)
                    }
                    None => {}
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders a sample app menu (hover on the second item) to a PNG, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<i32> {
    let mut m = Menu::new(Default::default())?;
    m.entries = vec![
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
        Entry::Separator,
        Entry::Item {
            id: 3,
            glyph: '\u{E8BB}',
            label: "Close all 2 windows".into(),
            danger: true,
        },
    ];
    m.hover = Some(2);
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let w = dpi::to_px(WIDTH + 2.0 * MARGIN, d) as u32;
    let h = dpi::to_px(m.panel_h() + 2.0 * MARGIN, d) as u32;
    m.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        m.draw(c);
    })?;
    println!("menu snapshot {path}");
    Ok(0)
}
