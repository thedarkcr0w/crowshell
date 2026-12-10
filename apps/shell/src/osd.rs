//! The volume and media pop-up (replaces Windows' flyout for the volume and media keys): a
//! small glass card above the dock with the level, or with the track that is playing. It never
//! takes the focus and hides itself 1.6 s after the last key (a one-shot timer, killed when it
//! fires or the window goes).

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 95;
const TIMER_HIDE: usize = 1;
const HIDE_MS: u32 = 1600;

const W: f32 = 300.0;
const H: f32 = 64.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;

#[derive(Clone)]
pub enum Content {
    /// Level 0..=1 and mute; `None` without an output device.
    Volume(Option<(f32, bool)>),
    /// (title, artist, playing, what happened: "Next track" ...)
    Media(String, String, bool, &'static str),
    /// A short confirmation (screenshot taken): glyph, title, detail.
    Notice(char, String, String),
}

pub struct Request {
    pub content: Content,
    pub bottom_center: (i32, i32),
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Osd {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    sub: TextStyle,
    value: TextStyle,
    glyph: TextStyle,
    surface: Option<LayeredSurface>,
    content: Option<Content>,
    rect: Option<PxRect>,
    visible: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Osd {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            title: r.text_style(FONT, 12.5, S, Align::Leading)?,
            sub: r.text_style(FONT, 11.0, N, Align::Leading)?,
            value: r.text_style(FONT, 13.0, S, Align::Trailing)?,
            glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            content: None,
            rect: None,
            visible: false,
        })
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        self.content = Some(req.content);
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
        self.render(win);
        win.set_visible(true);
        win.kill_timer(TIMER_HIDE);
        win.set_timer(TIMER_HIDE, HIDE_MS);
    }

    fn render(&mut self, win: Win) {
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
            eprintln!("osd draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let p = Rect::new(MARGIN, MARGIN, W, H);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.fill_round_rect(p, RADIUS, MENU);
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        let gr = Rect::new(p.x + 14.0, p.y + (H - 36.0) / 2.0, 36.0, 36.0);
        match &self.content {
            Some(Content::Volume(v)) => {
                let (level, muted) = v.unwrap_or((0.0, true));
                let glyph = if v.is_none() || muted || level == 0.0 {
                    "\u{E74F}"
                } else if level < 0.34 {
                    "\u{E993}"
                } else if level < 0.67 {
                    "\u{E994}"
                } else {
                    "\u{E995}"
                };
                c.text(
                    &utf16(glyph),
                    &self.glyph,
                    gr,
                    if muted { RED } else { TEXT },
                );
                let bar = Rect::new(
                    gr.right() + 12.0,
                    p.y + H / 2.0 - 3.0,
                    W - 36.0 - 14.0 - 12.0 - 64.0,
                    6.0,
                );
                c.fill_round_rect(bar, 3.0, BORDER);
                let color = if muted { FAINT } else { ACCENT };
                c.fill_round_rect(Rect::new(bar.x, bar.y, bar.w * level, bar.h), 3.0, color);
                let text = if v.is_none() {
                    "—".to_string()
                } else if muted {
                    "Muted".to_string()
                } else {
                    format!("{:.0}", level * 100.0)
                };
                c.text(
                    &utf16(&text),
                    &self.value,
                    Rect::new(bar.right(), p.y, p.right() - 16.0 - bar.right(), H),
                    if muted { FAINT } else { TEXT },
                );
            }
            Some(Content::Media(title, artist, playing, what)) => {
                let glyph = match *what {
                    "Next track" => "\u{E893}",
                    "Previous track" => "\u{E892}",
                    _ if *playing => "\u{E768}",
                    _ => "\u{E769}",
                };
                c.text(&utf16(glyph), &self.glyph, gr, ACCENT);
                let tx = gr.right() + 12.0;
                let tw = p.right() - tx - 14.0;
                let title = if title.is_empty() {
                    "Nothing playing"
                } else {
                    title
                };
                c.text(
                    &utf16(title),
                    &self.title,
                    Rect::new(tx, p.y + 12.0, tw, 20.0),
                    TEXT,
                );
                let sub = if artist.is_empty() {
                    what.to_string()
                } else {
                    format!("{artist}  ·  {what}")
                };
                c.text(
                    &utf16(&sub),
                    &self.sub,
                    Rect::new(tx, p.y + 33.0, tw, 18.0),
                    MUTED,
                );
            }
            Some(Content::Notice(glyph, title, detail)) => {
                c.text(&utf16(&glyph.to_string()), &self.glyph, gr, ACCENT);
                let tx = gr.right() + 12.0;
                let tw = p.right() - tx - 14.0;
                c.text(
                    &utf16(title),
                    &self.title,
                    Rect::new(tx, p.y + 12.0, tw, 20.0),
                    TEXT,
                );
                c.text(
                    &utf16(detail),
                    &self.sub,
                    Rect::new(tx, p.y + 33.0, tw, 18.0),
                    MUTED,
                );
            }
            None => {}
        }
    }
}

impl WindowHandler for Osd {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            SHOW => {
                self.show(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_HIDE => {
                win.kill_timer(TIMER_HIDE);
                self.visible = false;
                win.set_visible(false);
                if let Some(s) = self.surface.take() {
                    s.put_away();
                }
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_HIDE);
                None
            }
            _ => None,
        }
    }
}

/// Renders the pop-up with `content`, for design review.
pub fn snapshot(path: &str, content: Content) -> crow_win32::Result<()> {
    let mut o = Osd::new(Default::default())?;
    o.content = Some(content);
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (
        dpi::to_px(W + 2.0 * MARGIN, d) as u32,
        dpi::to_px(H + 2.0 * MARGIN, d) as u32,
    );
    o.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        o.draw(c);
    })?;
    println!("osd snapshot {path}");
    Ok(())
}
