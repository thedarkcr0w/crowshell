//! A small glass card above the other windows that never takes the focus: what a screenshot
//! became, and the pill of a film that is being made. A [`Face`] says what is on it.

use crow_render::{Canvas, Color, LayeredSurface, Rect, Renderer};
use crow_theme::{BORDER, SURFACE_SOLID};
use crow_ui::app::Styles;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, dpi, monitor};

/// Room around the card for its shadow.
pub const MARGIN: f32 = 18.0;

/// What happened on it.
pub enum What {
    Start,
    /// Something noted with [`Pane::hit`] was clicked.
    Click(u16),
    Timer(usize),
    /// The mouse came onto it, or left.
    Over(bool),
    /// A message of the face's own.
    Posted(u32),
    /// Windows is going down, or the card is.
    End,
}

pub enum Then {
    Nothing,
    Draw,
    Close,
}

/// The card while it is drawn.
pub struct Pane<'a, 'c> {
    pub c: &'a mut Canvas<'c>,
    pub st: &'a Styles,
    pub card: Rect,
    pub hover: Option<u16>,
    hits: &'a mut Vec<(Rect, u16)>,
}

impl Pane<'_, '_> {
    pub fn hit(&mut self, r: Rect, id: u16) {
        self.hits.push((r, id));
    }

    pub fn text(&mut self, s: &str, style: &crow_render::TextStyle, r: Rect, color: Color) {
        let s: Vec<u16> = s.encode_utf16().collect();
        self.c.text(&s, style, r, color);
    }

    /// A button with a picture from the icon font.
    pub fn icon(&mut self, r: Rect, glyph: char, id: u16) {
        let a = if self.hover == Some(id) { 0.16 } else { 0.07 };
        self.c
            .fill_round_rect(r, 8.0, Color::rgba(255, 255, 255, a));
        let st = self.st;
        self.text(&glyph.to_string(), &st.glyph, r, crow_theme::TEXT);
        self.hit(r, id);
    }
}

pub trait Face: 'static {
    /// How large the card is.
    fn size(&self) -> (f32, f32);
    fn draw(&mut self, p: &mut Pane<'_, '_>);
    fn on(&mut self, what: What, win: Win) -> Then;
    /// Whether it can be dragged.
    fn moves(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the bottom right corner.
    Corner,
    /// At the top, in the middle.
    Top,
}

struct Floating<F: Face> {
    face: F,
    r: Renderer,
    st: Styles,
    area: PxRect,
    place: Place,
    surface: Option<LayeredSurface>,
    rect: Option<PxRect>,
    hits: Vec<(Rect, u16)>,
    hover: Option<u16>,
    press: Option<u16>,
    tracking: bool,
    /// Where the mouse and the card were when dragging it began.
    drag: Option<((i32, i32), PxRect)>,
    /// It was dragged somewhere: its middle.
    moved: Option<(i32, i32)>,
    /// Not in a check.
    shown: bool,
}

impl<F: Face> Floating<F> {
    fn rect(&self, d: u32) -> PxRect {
        let (w, h) = self.face.size();
        let px = |v| dpi::to_px(v, d);
        let (w, h) = (px(w + 2.0 * MARGIN), px(h + 2.0 * MARGIN));
        let a = self.area;
        let (left, top) = match (self.moved, self.place) {
            (Some((x, y)), _) => (x - w / 2, y - h / 2),
            (None, Place::Corner) => (
                a.right - w + px(MARGIN - 12.0),
                a.bottom - h + px(MARGIN - 12.0),
            ),
            (None, Place::Top) => ((a.left + a.right - w) / 2, a.top - px(MARGIN - 12.0)),
        };
        PxRect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    /// The display it was on may be gone: then it goes to the nearest there is.
    fn stay_seen(&mut self) {
        let middle = |r: PxRect| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let (x, y) = middle(self.area);
        if let Some(m) = monitor::containing(x, y) {
            self.area = m.work;
        }
        let inside = |(x, y): (i32, i32)| {
            let m = monitor::containing(x, y).map(|m| m.monitor);
            m.is_some_and(|r| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y))
        };
        self.moved = self.moved.filter(|p| inside(*p));
    }

    fn render(&mut self, win: Win) {
        let d = win.dpi();
        let rect = self.rect(d);
        self.rect = Some(rect);
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let Floating {
            face,
            r,
            st,
            hits,
            hover,
            ..
        } = self;
        let drawn = surface.draw(r, rect, d, |c| paint(face, c, st, hits, *hover));
        self.surface = Some(surface);
        if let Err(e) = drawn {
            eprintln!("card: {e}");
        }
        if self.shown {
            win.set_visible(true);
        }
    }

    fn tell(&mut self, win: Win, what: What) {
        match self.face.on(what, win) {
            Then::Nothing => {}
            Then::Draw => self.render(win),
            Then::Close => win.close(),
        }
    }

    fn at(&self, win: Win, m: &Msg) -> Option<u16> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(x, y));
        hit.map(|(_, id)| *id)
    }

    fn set_hover(&mut self, win: Win, id: Option<u16>) {
        if id != self.hover {
            self.hover = id;
            self.render(win);
        }
    }
}

fn paint<F: Face>(
    face: &mut F,
    c: &mut Canvas<'_>,
    st: &Styles,
    hits: &mut Vec<(Rect, u16)>,
    hover: Option<u16>,
) {
    let (w, h) = face.size();
    let card = Rect::new(MARGIN, MARGIN, w, h);
    let radius = (h / 2.0).min(14.0);
    c.shadow(card, radius, 6.0, 18.0, Color::rgba(0, 0, 0, 0.45));
    c.panel(card, radius, SURFACE_SOLID);
    hits.clear();
    face.draw(&mut Pane {
        c,
        st,
        card,
        hover,
        hits,
    });
    c.stroke_round_rect(card.inset(0.5, 0.5), radius - 0.5, BORDER, 1.0);
}

impl<F: Face> WindowHandler for Floating<F> {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                self.tell(win, What::Start);
                return None;
            }
            WM_PAINT => win.paint(|| ()),
            WM_TIMER => self.tell(win, What::Timer(m.wparam)),
            WM_MOUSEMOVE => {
                if let (Some((from, r)), Some((x, y))) = (self.drag, monitor::cursor()) {
                    let (dx, dy) = (x - from.0, y - from.1);
                    let middle = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                    self.moved = Some((middle.0 + dx, middle.1 + dy));
                    self.render(win);
                    return Some(0);
                }
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                    self.tell(win, What::Over(true));
                }
                let hit = self.at(win, &m);
                self.set_hover(win, hit);
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.set_hover(win, None);
                self.tell(win, What::Over(false));
            }
            WM_LBUTTONDOWN => {
                self.press = self.at(win, &m);
                if self.press.is_none() && self.face.moves() {
                    self.drag = monitor::cursor().zip(self.rect);
                    win.set_capture();
                }
            }
            WM_LBUTTONUP => {
                if self.drag.take().is_some() {
                    win.release_capture();
                }
                let press = self.press.take();
                if let Some(id) = self.at(win, &m).filter(|_| press.is_some())
                    && Some(id) == press
                {
                    self.tell(win, What::Click(id));
                }
            }
            WM_CAPTURECHANGED => self.drag = None,
            WM_DPICHANGED => self.render(win),
            WM_DISPLAYCHANGE => {
                self.stay_seen();
                self.render(win);
            }
            WM_ENDSESSION if m.wparam != 0 => self.tell(win, What::End),
            WM_DESTROY => {
                self.tell(win, What::End);
                post_quit(0);
            }
            id if (WM_APP..0xC000).contains(&id) => self.tell(win, What::Posted(id)),
            _ => return None,
        }
        Some(0)
    }
}

/// Shows the card until it closes. `hidden`: from films and pictures of the screen too.
pub fn run<F: Face>(
    class: &str,
    title: &str,
    place: Place,
    area: PxRect,
    hidden: bool,
    r: Renderer,
    face: F,
) -> crow_win32::Result<()> {
    let test = match monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let shown = test.is_none_or(|a| a.width() > 0);
    let handler = Floating {
        face,
        st: Styles::new(&r)?,
        r,
        area: test.filter(|_| shown).unwrap_or(area),
        place,
        surface: None,
        rect: None,
        hits: Vec::new(),
        hover: None,
        press: None,
        tracking: false,
        drag: None,
        moved: None,
        shown,
    };
    let class = WindowClass::register(class)?;
    let opts = crow_win32::WindowOptions {
        title: title.into(),
        kind: WindowKind::LayeredDock,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    // It takes the scale of the display it will be on.
    let window = Window::create(&class, &opts, Box::new(handler))?;
    let at = PxRect {
        left: area.left,
        top: area.top,
        right: area.left + 1,
        bottom: area.top + 1,
    };
    window.win().place(at, true);
    if hidden {
        window.win().leave_out_of_captures();
    }
    window.win().post(WM_DPICHANGED, 0, 0);
    run_message_loop();
    drop(window);
    Ok(())
}

/// Draws the card into a PNG.
pub fn snapshot<F: Face>(path: &str, r: &Renderer, face: &mut F) -> crow_win32::Result<()> {
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let st = Styles::new(r)?;
    let (w, h) = face.size();
    let px = |v: f32| dpi::to_px(v + 2.0 * MARGIN, d) as u32;
    let mut hits = Vec::new();
    r.snapshot(px(w), px(h), d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        paint(face, c, &st, &mut hits, None);
    })
}
