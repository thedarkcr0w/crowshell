//! The calendar behind the dock's date card (replaces Windows' clock flyout): today's date in
//! full, a month grid in the user's language and first day of the week, previous and next
//! month, and a link to the date and time settings.
//!
//! Its own window and handler: the dock posts [`SHOW`] with the anchor in the [`Mailbox`];
//! the panel posts [`CLOSED`] back, and [`PICKED`] for the settings link.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::clock;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

pub const SHOW: u32 = WM_APP + 80;
pub const PICKED: u32 = WM_APP + 81;
pub const CLOSED: u32 = WM_APP + 82;
pub const HIDE: u32 = WM_APP + 83;
const FRAME: u32 = WM_APP + 84;

const W: f32 = 330.0;
const H: f32 = 392.0;
const PAD: f32 = 16.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const CELL: f32 = (W - 2.0 * PAD) / 7.0;
const GRID_Y: f32 = 120.0;

pub struct Request {
    pub bottom_center: (i32, i32),
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Prev,
    Next,
    Today,
    Settings,
}

struct Styles {
    big: TextStyle,
    sub: TextStyle,
    month: TextStyle,
    head: TextStyle,
    day: TextStyle,
    glyph: TextStyle,
    link: TextStyle,
}

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    st: Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    visible: bool,
    hover: Option<Hit>,
    /// The month shown.
    year: u16,
    month: u16,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Panel {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let now = clock::now();
        Ok(Self {
            st: Styles {
                big: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 12.0, N, Align::Leading)?,
                month: r.text_style(FONT, 13.5, S, Align::Leading)?,
                head: r.text_style(FONT, 11.0, S, Align::Center)?,
                day: r.text_style(FONT, 12.5, N, Align::Center)?,
                glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
                link: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
            renderer: r,
            mailbox,
            surface: None,
            appear: Default::default(),
            reply_to: None,
            rect: None,
            visible: false,
            hover: None,
            year: now.year(),
            month: now.month(),
            frame_pending: false,
        })
    }

    fn prev_button() -> Rect {
        Rect::new(
            MARGIN + W - PAD - 2.0 * 30.0 - 4.0,
            MARGIN + 78.0,
            30.0,
            30.0,
        )
    }
    fn next_button() -> Rect {
        Rect::new(MARGIN + W - PAD - 30.0, MARGIN + 78.0, 30.0, 30.0)
    }
    fn today_button() -> Rect {
        Rect::new(
            MARGIN + PAD,
            MARGIN + H - PAD - 34.0,
            (W - 2.0 * PAD - 8.0) / 2.0,
            34.0,
        )
    }
    fn settings_button() -> Rect {
        let t = Self::today_button();
        Rect::new(t.right() + 8.0, t.y, t.w, t.h)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        [
            (Self::prev_button(), Hit::Prev),
            (Self::next_button(), Hit::Next),
            (Self::today_button(), Hit::Today),
            (Self::settings_button(), Hit::Settings),
        ]
        .into_iter()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, h)| h)
    }

    fn step(&mut self, delta: i32) {
        let m = self.month as i32 - 1 + delta;
        self.year = (self.year as i32 + m.div_euclid(12)) as u16;
        self.month = (m.rem_euclid(12) + 1) as u16;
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
        let now = clock::now();
        self.year = now.year();
        self.month = now.month();
        let d = win.dpi();
        let w = dpi::to_px(W + 2.0 * MARGIN, d);
        let h = dpi::to_px(H + 2.0 * MARGIN, d);
        let (cx, bottom) = req.bottom_center;
        let bottom = bottom + dpi::to_px(MARGIN, d);
        self.rect = Some(PxRect {
            left: cx - w / 2,
            top: bottom - h,
            right: cx - w / 2 + w,
            bottom,
        });
        self.visible = true;
        self.hover = None;
        self.appear.begin(win);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("calendar: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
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
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("calendar draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let p = Rect::new(MARGIN, MARGIN, W, H);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        let x = p.x + PAD;
        let w = W - 2.0 * PAD;
        let now = clock::now();

        // Today, in full.
        c.text(
            &now.time_short(),
            &self.st.big,
            Rect::new(x, p.y + 14.0, w, 30.0),
            TEXT,
        );
        c.text(
            &now.date_picture("dddd, MMMM d, yyyy"),
            &self.st.sub,
            Rect::new(x, p.y + 46.0, w, 20.0),
            MUTED,
        );
        c.fill_rect(Rect::new(x, p.y + 72.0, w, 1.0), BORDER);

        // Month and navigation.
        let first = clock::date(self.year, self.month, 1);
        c.text(
            &first.date_picture("MMMM yyyy"),
            &self.st.month,
            Rect::new(x, p.y + 78.0, w - 70.0, 30.0),
            TEXT,
        );
        for (r, g, h) in [
            (Self::prev_button(), "\u{E70E}", Hit::Prev),
            (Self::next_button(), "\u{E70D}", Hit::Next),
        ] {
            if self.hover == Some(h) {
                c.fill_round_rect(r, 8.0, CARD_HOVER);
            }
            c.text(&utf16(g), &self.st.glyph, r, TEXT);
        }

        // Weekday heads in the user's order and language (2026-11-01 is a Sunday).
        let first_dow = clock::first_day_of_week();
        for col in 0..7u32 {
            let dow = (first_dow + col) % 7;
            let name = clock::date(2026, 11, 1 + dow as u16).date_picture("ddd");
            let name: Vec<u16> = name.into_iter().take(2).collect();
            c.text(
                &name,
                &self.st.head,
                Rect::new(x + col as f32 * CELL, p.y + GRID_Y - 8.0, CELL, 20.0),
                FAINT,
            );
        }

        // Days.
        let start = (clock::weekday(self.year, self.month, 1) + 7 - first_dow) % 7;
        let days = clock::days_in_month(self.year, self.month);
        let this_month = now.year() == self.year && now.month() == self.month;
        for d in 1..=days {
            let k = start + d as u32 - 1;
            let (row, col) = (k / 7, k % 7);
            let cell = Rect::new(
                x + col as f32 * CELL,
                p.y + GRID_Y + 16.0 + row as f32 * (CELL - 4.0),
                CELL,
                CELL - 4.0,
            );
            let today = this_month && d == now.day();
            if today {
                let r = (CELL - 8.0).min(cell.h - 4.0) / 2.0;
                c.fill_ellipse(cell.x + cell.w / 2.0, cell.y + cell.h / 2.0, r, r, ACCENT);
            }
            let weekend = matches!(clock::weekday(self.year, self.month, d), 0 | 6);
            c.text(
                &utf16(&d.to_string()),
                &self.st.day,
                cell,
                if today {
                    TEXT
                } else if weekend {
                    MUTED
                } else {
                    TEXT
                },
            );
        }

        // Buttons.
        for (r, label, h) in [
            (Self::today_button(), "Today", Hit::Today),
            (
                Self::settings_button(),
                "Date & time settings",
                Hit::Settings,
            ),
        ] {
            c.fill_round_rect(
                r,
                9.0,
                if self.hover == Some(h) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(label), &self.st.link, r, TEXT);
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
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_ESCAPE.0 {
                    self.hide(win);
                } else if k == VK_LEFT.0 || k == VK_UP.0 {
                    self.step(-1);
                    self.request_frame(win);
                } else if k == VK_RIGHT.0 || k == VK_DOWN.0 {
                    self.step(1);
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                self.step(if m.wheel_delta() > 0 { -1 } else { 1 });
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
                    Some(Hit::Prev) => self.step(-1),
                    Some(Hit::Next) => self.step(1),
                    Some(Hit::Today) => {
                        let now = clock::now();
                        self.year = now.year();
                        self.month = now.month();
                    }
                    Some(Hit::Settings) => {
                        self.hide(win);
                        if let Some(to) = self.reply_to {
                            to.post(PICKED, 0, 0);
                        }
                        return Some(0);
                    }
                    None => {
                        if !Rect::new(MARGIN, MARGIN, W, H).contains(x, y) {
                            self.hide(win);
                        }
                    }
                }
                self.request_frame(win);
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the calendar for this month, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut p = Panel::new(Default::default())?;
    p.hover = Some(Hit::Next);
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (
        dpi::to_px(W + 2.0 * MARGIN, d) as u32,
        dpi::to_px(H + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("calendar snapshot {path}");
    Ok(())
}
