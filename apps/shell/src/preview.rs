//! Live window previews above the dock (spec §5: previews via DWM thumbnails).
//!
//! When the cursor rests on an app with open windows, the dock shows this window above the
//! tile: one card per window with its title and a live DWM thumbnail. Click a card to switch to
//! the window; click its × (or the card with the middle button) to ask it to close. Resting on a
//! card shows the window in its place ([`crate::peek`]). Under the app that plays something are
//! its media buttons. The cards are drawn with `UpdateLayeredWindow`;
//! the thumbnails are composed on top by DWM.
//!
//! Like the menu, it has its own handler and talks to the dock only by posted messages: the
//! dock fills the [`Mailbox`] and posts [`SHOW`] or [`HIDE`]; this window posts [`ENTERED`] and
//! [`LEFT`] so the dock knows when the cursor moved between the tile and the previews.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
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
/// Posted to the dock: the window to peek at (its handle in `wparam`), or 0 to stop.
pub const PEEK: u32 = WM_APP + 45;
/// Posted to the dock: a media button, an index into [`MEDIA`].
pub const MEDIA_BUTTON: u32 = WM_APP + 46;
/// Posted to the dock: a card was clicked with the right button (its window in `wparam`).
pub const CONTEXT: u32 = WM_APP + 47;
/// Posted to the dock: an app's own button was clicked (its window in `wparam`, the button's
/// id in `lparam`).
pub const THUMB_BUTTON: u32 = WM_APP + 48;

/// Resting on a card this long peeks at its window.
const T_PEEK: usize = 1;
const PEEK_MS: u32 = 600;

/// The media buttons, in order.
pub const MEDIA: [&str; 3] = ["previous", "play", "next"];
const MEDIA_H: f32 = 40.0;
const MEDIA_BTN: (f32, f32) = (44.0, 32.0);

/// The apps' own buttons, under the pictures.
const BUTTONS_H: f32 = 34.0;
const BUTTON: f32 = 30.0;
const BUTTON_ICON: f32 = 16.0;

const CARD_W: f32 = 220.0;
const CARD_H: f32 = 168.0;
const TITLE_H: f32 = 32.0;
const THUMB_PAD: f32 = 10.0;
const GAP: f32 = 8.0;
const PAD: f32 = 8.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const CLOSE: f32 = 24.0;
/// At most so many cards beside each other, and so many rows of them; fewer where the display
/// has no room for them.
const COLUMNS: usize = 5;
const ROWS: usize = 3;

/// How many fit on a display so large, in DIPs: in a row, and how many rows.
fn room((w, h): (f32, f32)) -> (usize, usize) {
    let columns = (w - 2.0 * (MARGIN + PAD) + GAP) / (CARD_W + GAP);
    let rows = (h - 2.0 * (MARGIN + PAD) - MEDIA_H + GAP) / (CARD_H + BUTTONS_H + GAP);
    let fit = |n: f32, most: usize| (n.max(1.0) as usize).min(most);
    (fit(columns, COLUMNS), fit(rows, ROWS))
}

/// A button an app put in the preview of its window.
pub struct ThumbButton {
    pub id: u32,
    pub enabled: bool,
    /// Drawn as one that cannot be clicked now.
    pub dim: bool,
    /// The preview goes when it is clicked.
    pub dismisses: bool,
    pub image: Option<Image>,
}

pub struct Request {
    pub windows: Vec<(Hwnd, Vec<u16>, Vec<ThumbButton>)>,
    /// Where it opens.
    pub spot: crate::place::Spot,
    /// The app plays something: whether it is playing now (and not paused).
    pub media: Option<bool>,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Card {
    hwnd: Hwnd,
    title: Vec<u16>,
    thumb: Option<Thumbnail>,
    buttons: Vec<ThumbButton>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Over {
    Card(usize),
    Close(usize),
    Media(usize),
    /// Of a card, the app's own button.
    Button(usize, usize),
}

pub struct Preview {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    glyph: TextStyle,
    media_glyph: TextStyle,
    media: Option<bool>,
    /// The window peeked at.
    peeking: Option<Hwnd>,
    surface: Option<LayeredSurface>,
    cards: Vec<Card>,
    /// How many are in a row.
    columns: usize,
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
            media_glyph: renderer.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            media: None,
            peeking: None,
            renderer,
            mailbox,
            surface: None,
            cards: Vec::new(),
            columns: COLUMNS,
            reply_to: None,
            rect: None,
            over: None,
            visible: false,
            tracking: false,
            frame_pending: false,
        })
    }

    fn panel(&self) -> Rect {
        let n = self.cards.len().max(1);
        let rows = n.div_ceil(self.columns) as f32;
        let n = n.min(self.columns) as f32;
        Rect::new(
            MARGIN,
            MARGIN,
            2.0 * PAD + n * CARD_W + (n - 1.0) * GAP,
            2.0 * PAD
                + rows * self.card_h()
                + (rows - 1.0) * GAP
                + if self.media.is_some() { MEDIA_H } else { 0.0 },
        )
    }

    fn card_h(&self) -> f32 {
        let any = self.cards.iter().any(|c| !c.buttons.is_empty());
        CARD_H + if any { BUTTONS_H } else { 0.0 }
    }

    /// The app's own buttons of card `i`.
    fn buttons(&self, i: usize) -> Vec<Rect> {
        let n = self.cards.get(i).map_or(0, |c| c.buttons.len());
        let c = self.card(i);
        let left = c.x + (c.w - n as f32 * BUTTON) / 2.0;
        let y = c.bottom() - BUTTONS_H + (BUTTONS_H - BUTTON) / 2.0 - 2.0;
        (0..n)
            .map(|k| Rect::new(left + k as f32 * BUTTON, y, BUTTON, BUTTON))
            .collect()
    }

    /// The media buttons, under the cards.
    fn media_rects(&self) -> Vec<Rect> {
        if self.media.is_none() {
            return Vec::new();
        }
        let p = self.panel();
        let (w, h) = MEDIA_BTN;
        let left = p.x + (p.w - 3.0 * w) / 2.0;
        let y = p.bottom() - PAD - h + 2.0;
        (0..MEDIA.len())
            .map(|i| Rect::new(left + i as f32 * w, y, w, h))
            .collect()
    }

    fn card(&self, i: usize) -> Rect {
        let (row, column) = (i / self.columns, i % self.columns);
        Rect::new(
            MARGIN + PAD + column as f32 * (CARD_W + GAP),
            MARGIN + PAD + row as f32 * (self.card_h() + GAP),
            CARD_W,
            self.card_h(),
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
            CARD_H - TITLE_H - THUMB_PAD,
        )
    }

    fn over_at(&self, x: f32, y: f32) -> Option<Over> {
        if let Some(i) = self.media_rects().iter().position(|r| r.contains(x, y)) {
            return Some(Over::Media(i));
        }
        (0..self.cards.len()).find_map(|i| {
            if let Some(k) = self.buttons(i).iter().position(|r| r.contains(x, y)) {
                return Some(Over::Button(i, k));
            }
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
        let d = crow_win32::monitor::dpi_at(req.spot.at.0, req.spot.at.1);
        let work = crow_win32::monitor::containing(req.spot.at.0, req.spot.at.1).map(|m| m.work);
        let (columns, rows) = work.map_or((COLUMNS, 1), |w| {
            room((dpi::to_dips(w.width(), d), dpi::to_dips(w.height(), d)))
        });
        self.columns = columns;
        self.cards = req
            .windows
            .into_iter()
            .take(columns * rows)
            .map(|(hwnd, title, buttons)| Card {
                hwnd,
                title,
                thumb: Thumbnail::register(win.hwnd(), hwnd).ok(),
                buttons,
            })
            .collect();
        self.reply_to = Some(req.reply_to);
        // An app that has buttons of its own has the better ones.
        let own = self.cards.iter().any(|c| !c.buttons.is_empty());
        self.media = req.media.filter(|_| !own);
        self.over = None;
        win.kill_timer(T_PEEK);
        let p = self.panel();
        let d = req.spot.fit(win, p.w, p.h);
        let w = dpi::to_px(p.w + 2.0 * MARGIN, d);
        let h = dpi::to_px(p.h + 2.0 * MARGIN, d);
        self.rect = Some(req.spot.window(w, h, dpi::to_px(MARGIN, d)));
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

    /// Another card is under the pointer: peeks at its window, after a while or at once when
    /// already peeking.
    fn follow_peek(&mut self, win: Win) {
        win.kill_timer(T_PEEK);
        match self.over {
            Some(Over::Card(i)) if self.peeking.is_some() => self.peek(i),
            Some(Over::Card(_)) => win.set_timer(T_PEEK, PEEK_MS),
            _ => self.stop_peek(),
        }
    }

    fn peek(&mut self, i: usize) {
        let Some(h) = self.cards.get(i).map(|c| c.hwnd) else {
            return;
        };
        if self.peeking != Some(h) {
            self.peeking = Some(h);
            if let Some(to) = self.reply_to {
                to.post(PEEK, h.to_param(), 0);
            }
        }
    }

    fn stop_peek(&mut self) {
        if self.peeking.take().is_some()
            && let Some(to) = self.reply_to
        {
            to.post(PEEK, 0, 0);
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.kill_timer(T_PEEK);
            self.stop_peek();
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
            .unwrap_or_else(|| LayeredSurface::new(win));
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("preview draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let p = self.panel();
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        for (i, card) in self.cards.iter().enumerate() {
            let r = self.card(i);
            let hovered = matches!(
                self.over,
                Some(Over::Card(j) | Over::Close(j) | Over::Button(j, _)) if j == i
            );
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
            for (k, (b, at)) in card.buttons.iter().zip(self.buttons(i)).enumerate() {
                if b.enabled && self.over == Some(Over::Button(i, k)) {
                    c.fill_round_rect(at.inset(1.0, 1.0), 8.0, CARD_HOVER);
                }
                let inset = (BUTTON - BUTTON_ICON) / 2.0;
                if let Some(img) = &b.image {
                    let opacity = if b.dim { 0.4 } else { 1.0 };
                    c.photo(img, at.inset(inset, inset), opacity, false);
                }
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
        let playing = self.media.unwrap_or(false);
        let glyphs = [
            '\u{E892}',
            if playing { '\u{E769}' } else { '\u{E768}' },
            '\u{E893}',
        ];
        for (i, (r, g)) in self.media_rects().into_iter().zip(glyphs).enumerate() {
            if self.over == Some(Over::Media(i)) {
                c.fill_round_rect(r.inset(2.0, 1.0), 9.0, CARD_HOVER);
            }
            c.text(&[g as u16], &self.media_glyph, r, TEXT);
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
                    self.follow_peek(win);
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.over = None;
                self.follow_peek(win);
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
                            && !crate::multitask::bring(c.hwnd)
                        {
                            eprintln!("activation refused for {:?}", c.hwnd);
                        }
                        self.hide(win);
                    }
                    Some(Over::Button(i, k)) => {
                        let clicked = self.cards.get(i).and_then(|c| {
                            let b = c.buttons.get(k).filter(|b| b.enabled)?;
                            Some((c.hwnd, b.id, b.dismisses))
                        });
                        if let Some((h, id, dismisses)) = clicked {
                            if let Some(to) = self.reply_to {
                                to.post(THUMB_BUTTON, h.to_param(), id as isize);
                            }
                            if dismisses {
                                self.hide(win);
                            }
                        }
                    }
                    Some(Over::Media(i)) => {
                        // The click pauses what plays; the dock tells when it has.
                        if let (1, Some(p)) = (i, &mut self.media) {
                            *p = !*p;
                        }
                        if let Some(to) = self.reply_to {
                            to.post(MEDIA_BUTTON, i, 0);
                        }
                        self.request_frame(win);
                    }
                    None => {}
                }
                Some(0)
            }
            WM_MBUTTONUP | WM_RBUTTONUP => {
                let (x, y) = self.point(win, &m);
                let card = match self.over_at(x, y) {
                    Some(Over::Card(i) | Over::Close(i)) => self.cards.get(i),
                    _ => None,
                };
                if let Some(h) = card.map(|c| c.hwnd) {
                    if m.id == WM_MBUTTONUP {
                        h.request_close();
                    } else if let Some(to) = self.reply_to {
                        to.post(CONTEXT, h.to_param(), 0);
                    }
                }
                Some(0)
            }
            WM_TIMER if m.wparam == T_PEEK => {
                win.kill_timer(T_PEEK);
                if let Some(Over::Card(i)) = self.over {
                    self.peek(i);
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the previews of two made-up windows with an app's own buttons, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut p = Preview::new(Mailbox::default())?;
    for (title, n) in [("Song of the sea", 3), ("Player", 0)] {
        let buttons = (0..n)
            .map(|i| ThumbButton {
                id: i as u32,
                enabled: i != 2,
                dim: i == 2,
                dismisses: false,
                image: crow_win32::icon::resource("shell32.dll", [246, 137, 138][i], 32)
                    .and_then(|icon| p.renderer.image_from_icon(&icon).ok()),
            })
            .collect();
        p.cards.push(Card {
            hwnd: Hwnd::from_isize(0),
            title: title.encode_utf16().collect(),
            thumb: None,
            buttons,
        });
    }
    p.over = Some(Over::Button(0, 1));
    let d = crate::snapshot_dpi();
    let r = p.panel();
    let (w, h) = (
        dpi::to_px(r.w + 2.0 * MARGIN, d) as u32,
        dpi::to_px(r.h + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("preview snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_windows_as_the_display_has_room_for() {
        assert_eq!(room((2560.0, 1376.0)), (5, 3));
        assert_eq!(room((1080.0, 1860.0)), (4, 3), "a display on its side");
        assert_eq!(room((1280.0, 680.0)), (5, 2));
        assert_eq!(room((100.0, 100.0)), (1, 1));
    }
}
