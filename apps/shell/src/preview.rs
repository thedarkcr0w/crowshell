//! Live window previews above the dock (spec §5: previews via DWM thumbnails).
//!
//! When the cursor rests on an app with open windows, the dock shows this window above the
//! tile: one card per window with its title and a live DWM thumbnail. Click a card to switch to
//! the window; click its × to ask it to close. The cards are drawn with `UpdateLayeredWindow`;
//! the thumbnails are composed on top by DWM.
//!
//! Like the menu, it has its own handler and talks to the dock only by posted messages: the
//! dock fills the [`Mailbox`] and posts [`SHOW`] or [`HIDE`]; this window posts [`ENTERED`] and
//! [`LEFT`] so the dock knows when the cursor moved between the tile and the previews.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::Thumbnail;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 40;
pub const HIDE: u32 = WM_APP + 41;
/// Posted to the dock when the cursor enters or leaves the previews.
pub const ENTERED: u32 = WM_APP + 42;
pub const LEFT: u32 = WM_APP + 43;
const FRAME: u32 = WM_APP + 44;

const CARD_W: f32 = 220.0;
const CARD_H: f32 = 168.0;
const TITLE_H: f32 = 32.0;
const THUMB_PAD: f32 = 10.0;
const GAP: f32 = 8.0;
const PAD: f32 = 8.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const CLOSE: f32 = 24.0;
/// At most this many cards; more windows than that are listed by count only.
pub const MAX_CARDS: usize = 5;

pub struct Request {
    pub windows: Vec<(Hwnd, Vec<u16>)>,
    pub bottom_center: (i32, i32),
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Card {
    hwnd: Hwnd,
    title: Vec<u16>,
    thumb: Option<Thumbnail>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Over {
    Card(usize),
    Close(usize),
}

pub struct Preview {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    glyph: TextStyle,
    surface: Option<LayeredSurface>,
    cards: Vec<Card>,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    over: Option<Over>,
    visible: bool,
    tracking: bool,
    frame_pending: bool,
}

impl Preview {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::WEIGHT_NORMAL as N;
        Ok(Self {
            title: renderer.text_style(FONT, 12.0, N, Align::Leading)?,
            glyph: renderer.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            renderer,
            mailbox,
            surface: None,
            cards: Vec::new(),
            reply_to: None,
            rect: None,
            over: None,
            visible: false,
            tracking: false,
            frame_pending: false,
        })
    }

    fn panel(&self) -> Rect {
        let n = self.cards.len().max(1) as f32;
        Rect::new(
            MARGIN,
            MARGIN,
            2.0 * PAD + n * CARD_W + (n - 1.0) * GAP,
            2.0 * PAD + CARD_H,
        )
    }

    fn card(&self, i: usize) -> Rect {
        Rect::new(
            MARGIN + PAD + i as f32 * (CARD_W + GAP),
            MARGIN + PAD,
            CARD_W,
            CARD_H,
        )
    }

    fn close_rect(&self, i: usize) -> Rect {
        let c = self.card(i);
        Rect::new(
            c.right() - CLOSE - 6.0,
            c.y + (TITLE_H - CLOSE) / 2.0,
            CLOSE,
            CLOSE,
        )
    }

    /// The area a thumbnail may use inside card `i`.
    fn thumb_area(&self, i: usize) -> Rect {
        let c = self.card(i);
        Rect::new(
            c.x + THUMB_PAD,
            c.y + TITLE_H,
            c.w - 2.0 * THUMB_PAD,
            c.h - TITLE_H - THUMB_PAD,
        )
    }

    fn over_at(&self, x: f32, y: f32) -> Option<Over> {
        (0..self.cards.len()).find_map(|i| {
            if self.close_rect(i).contains(x, y) {
                Some(Over::Close(i))
            } else if self.card(i).contains(x, y) {
                Some(Over::Card(i))
            } else {
                None
            }
        })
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
        self.cards.clear(); // unregisters old thumbnails
        self.cards = req
            .windows
            .into_iter()
            .take(MAX_CARDS)
            .map(|(hwnd, title)| Card {
                hwnd,
                title,
                thumb: Thumbnail::register(win.hwnd(), hwnd).ok(),
            })
            .collect();
        self.reply_to = Some(req.reply_to);
        self.over = None;
        let d = win.dpi();
        let p = self.panel();
        let w = dpi::to_px(p.w + 2.0 * MARGIN, d);
        let h = dpi::to_px(p.h + 2.0 * MARGIN, d);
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
        self.place_thumbnails(d);
        win.set_visible(true);
    }

    /// Fits each thumbnail into its card, keeping the source's aspect ratio.
    fn place_thumbnails(&self, d: u32) {
        for (i, card) in self.cards.iter().enumerate() {
            let Some(t) = &card.thumb else { continue };
            let area = self.thumb_area(i);
            let (sw, sh) = t.source_size().unwrap_or((16, 9));
            let (sw, sh) = (sw.max(1) as f32, sh.max(1) as f32);
            let scale = (area.w / sw).min(area.h / sh);
            let (tw, th) = (sw * scale, sh * scale);
            let x = area.x + (area.w - tw) / 2.0;
            let y = area.y + (area.h - th) / 2.0;
            let r = PxRect {
                left: dpi::to_px(x, d),
                top: dpi::to_px(y, d),
                right: dpi::to_px(x + tw, d),
                bottom: dpi::to_px(y + th, d),
            };
            if let Err(e) = t.place(r) {
                eprintln!("thumbnail: {e}");
            }
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.cards.clear();
            self.tracking = false;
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
            .unwrap_or_else(|| LayeredSurface::popup(win));
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("preview draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let p = self.panel();
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(p, RADIUS, MENU);
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        for (i, card) in self.cards.iter().enumerate() {
            let r = self.card(i);
            let hovered = matches!(self.over, Some(Over::Card(j) | Over::Close(j)) if j == i);
            if hovered {
                c.fill_round_rect(r, 12.0, CARD_HOVER);
            }
            c.text(
                &card.title,
                &self.title,
                Rect::new(r.x + 12.0, r.y, r.w - 12.0 - CLOSE - 12.0, TITLE_H),
                TEXT,
            );
            if card.thumb.is_none() {
                c.fill_round_rect(self.thumb_area(i), 8.0, CARD);
            }
            if hovered {
                let cr = self.close_rect(i);
                if self.over == Some(Over::Close(i)) {
                    c.fill_round_rect(cr, 6.0, RED.with_alpha(0.9));
                }
                c.text(
                    &"\u{E8BB}".encode_utf16().collect::<Vec<_>>(),
                    &self.glyph,
                    cr,
                    TEXT,
                );
            }
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Preview {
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
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                    if let Some(to) = self.reply_to {
                        to.post(ENTERED, 0, 0);
                    }
                }
                let (x, y) = self.point(win, &m);
                let over = self.over_at(x, y);
                if over != self.over {
                    self.over = over;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.over = None;
                self.request_frame(win);
                if let Some(to) = self.reply_to {
                    to.post(LEFT, 0, 0);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.over_at(x, y) {
                    Some(Over::Close(i)) => {
                        if let Some(c) = self.cards.get(i) {
                            c.hwnd.request_close();
                        }
                        self.hide(win);
                    }
                    Some(Over::Card(i)) => {
                        if let Some(c) = self.cards.get(i)
                            && !c.hwnd.activate()
                        {
                            eprintln!("activation refused for {:?}", c.hwnd);
                        }
                        self.hide(win);
                    }
                    None => {}
                }
                Some(0)
            }
            _ => None,
        }
    }
}
