//! Flip 3D, as Windows 7 had it: every open window, live, one behind the other into the
//! distance. Tab, the arrows or the wheel bring the next one to the front; Enter or a click
//! goes to it; Esc puts everything back. Win+Shift+Tab opens it, or Win+Tab where the user
//! wants that (`dock.flip3d`).
//!
//! DWM's live thumbnails are upright rectangles, so the windows are not slanted as in Windows
//! 7: they are narrowed a little, as a turned sheet is, and stand along a line to a vanishing
//! point. A thumbnail registered later lies over the earlier ones, so the front is registered
//! last, and every step registers them again in their new order.
//! <https://learn.microsoft.com/en-us/windows/win32/dwm/thumbnail-ovw>

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::{self, Thumbnail};
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 150;
pub const CLOSED: u32 = WM_APP + 151;
pub const HIDE: u32 = WM_APP + 152;
/// The next window to the front (`wparam` 1), or the last one (0).
pub const STEP: u32 = WM_APP + 153;
const FRAME: u32 = WM_APP + 154;

const T_MOVE: usize = 1;
const MOVE_MS: u32 = 10;
const OPENING: Duration = Duration::from_millis(260);
const STEPPING: Duration = Duration::from_millis(200);
/// At most this many windows.
const MAX: usize = 16;
/// How much smaller the next window back is drawn: its distance, where the front's is 1.
const DEPTH: f32 = 0.24;
/// Windows farther back than this have faded away.
const FADED: f32 = 7.0;
/// A turned sheet is narrower than it is.
const TURN: f32 = 0.88;

pub struct Request {
    pub windows: Vec<Hwnd>,
    /// The part of the screen to cover.
    pub area: PxRect,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Item {
    hwnd: Hwnd,
    title: Vec<u16>,
    icon: Option<Image>,
    /// Where the window itself is, in our window's pixels.
    home: Option<PxRect>,
    size: (f32, f32),
    thumb: Option<Thumbnail>,
}

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Still,
    /// From the windows' places to the stack.
    Opening,
    /// Back, then the front one is gone to (`true`) or not.
    Closing(bool),
    /// The front went to the back (`true`), or the back came to the front.
    Step(bool),
}

pub struct Flip {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    hint: TextStyle,
    empty: TextStyle,
    surface: Option<LayeredSurface>,
    /// Front first.
    items: Vec<Item>,
    /// The one that just went past, seen where it was until it is gone.
    ghost: Option<Thumbnail>,
    motion: Motion,
    since: Instant,
    rect: Option<PxRect>,
    reply_to: Option<Win>,
    visible: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Where a window `size` large stands in the stack, `at` places behind the front (which is
/// 0; less is in front of it), on a screen `area` large; and how much of it shows.
fn stand(area: (f32, f32), size: (f32, f32), at: f32) -> (Rect, u8) {
    let (w, h) = area;
    let fit = (0.58 * w / size.0.max(1.0))
        .min(0.62 * h / size.1.max(1.0))
        .min(1.0);
    let far = 1.0 / (1.0 + DEPTH * at.max(-1.0));
    let (sw, sh) = (size.0 * fit * far * TURN, size.1 * fit * far);
    // Its corner is on the line from the front's to the vanishing point, so of every window
    // the title and the left edge show.
    let (front, away) = ((0.36 * w, 0.25 * h), (0.06 * w, 0.02 * h));
    let x = away.0 + (front.0 - away.0) * far;
    let y = away.1 + (front.1 - away.1) * far;
    let seen = if at < 0.0 {
        1.0 + at
    } else {
        (FADED - at) / 2.0
    };
    (
        Rect::new(x, y, sw, sh),
        (seen.clamp(0.0, 1.0) * 255.0) as u8,
    )
}

fn between(a: PxRect, b: Rect, t: f32) -> PxRect {
    let mix = |p: i32, q: f32| (p as f32 + (q - p as f32) * t).round() as i32;
    PxRect {
        left: mix(a.left, b.x),
        top: mix(a.top, b.y),
        right: mix(a.right, b.right()),
        bottom: mix(a.bottom, b.bottom()),
    }
}

fn whole(r: Rect) -> PxRect {
    PxRect {
        left: r.x.round() as i32,
        top: r.y.round() as i32,
        right: r.right().round() as i32,
        bottom: r.bottom().round() as i32,
    }
}

impl Flip {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            title: r.text_style(FONT_DISPLAY, 18.0, S, Align::Center)?,
            hint: r.text_style(FONT, 12.0, N, Align::Center)?,
            empty: r.text_style(FONT, 14.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            items: Vec::new(),
            ghost: None,
            motion: Motion::Still,
            since: Instant::now(),
            rect: None,
            reply_to: None,
            visible: false,
            frame_pending: false,
        })
    }

    /// Our window's size in pixels.
    fn area(&self) -> (f32, f32) {
        self.rect
            .map_or((1.0, 1.0), |r| (r.width() as f32, r.height() as f32))
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        if self.visible {
            return;
        }
        self.reply_to = Some(req.reply_to);
        win.go_to_display((req.area.left, req.area.top));
        let px = dpi::to_px(24.0, win.dpi()).max(16) as u32;
        let area = req.area;
        self.items = req
            .windows
            .into_iter()
            .take(MAX)
            .map(|h| {
                let frame = if h.is_minimized() {
                    None
                } else {
                    dwm::frame_bounds(h).or_else(|| h.rect())
                };
                let icon = crow_win32::icon::window_icon(h, 30).or_else(|| {
                    let exe = crow_win32::process::image_path(h.process_id()?).ok()?;
                    crow_win32::icon::file_icon_sized(&exe, px)
                });
                let size = frame
                    .or_else(|| Some(h.restored_rect()?.0))
                    .map_or((1280.0, 800.0), |r| (r.width() as f32, r.height() as f32));
                Item {
                    hwnd: h,
                    title: utf16(&h.title()),
                    icon: icon.and_then(|i| self.renderer.image_from_icon(&i).ok()),
                    home: frame.map(|r| PxRect {
                        left: r.left - area.left,
                        top: r.top - area.top,
                        right: r.right - area.left,
                        bottom: r.bottom - area.top,
                    }),
                    size,
                    thumb: None,
                }
            })
            .collect();
        self.rect = Some(area);
        self.visible = true;
        self.render(win);
        self.register(win);
        self.start(win, Motion::Opening);
        if !win.show_and_activate() {
            eprintln!("flip: activation refused");
        }
    }

    /// Registers the windows' pictures again, the back first, so the front lies over all.
    fn register(&mut self, win: Win) {
        let to = win.hwnd();
        let mut old = Vec::new();
        for i in self.items.iter_mut().rev() {
            let new = Thumbnail::register(to, i.hwnd).ok();
            old.extend(core::mem::replace(&mut i.thumb, new));
        }
        self.place();
        drop(old); // only now, so there is always one of each
    }

    fn start(&mut self, win: Win, m: Motion) {
        self.motion = m;
        self.since = Instant::now();
        if crow_win32::access::animations() {
            win.set_timer(T_MOVE, MOVE_MS);
            self.place();
        } else {
            self.settle(win);
        }
    }

    /// How far the motion is, 0 to 1.
    fn progress(&self) -> f32 {
        let of = match self.motion {
            Motion::Still => return 1.0,
            Motion::Opening | Motion::Closing(_) => OPENING,
            Motion::Step(_) => STEPPING,
        };
        (self.since.elapsed().as_secs_f32() / of.as_secs_f32()).min(1.0)
    }

    fn place(&self) {
        let area = self.area();
        let t = ease(self.progress());
        let n = self.items.len();
        for (i, item) in self.items.iter().enumerate() {
            let Some(th) = &item.thumb else { continue };
            let at = i as f32;
            let (r, seen) = match self.motion {
                Motion::Still => {
                    let (r, seen) = stand(area, item.size, at);
                    (whole(r), seen)
                }
                Motion::Opening | Motion::Closing(_) => {
                    let (r, seen) = stand(area, item.size, at);
                    let t = if self.motion == Motion::Opening {
                        t
                    } else {
                        1.0 - t
                    };
                    match item.home {
                        Some(home) => (between(home, r, t), seen),
                        None => (whole(r), (f32::from(seen) * t) as u8),
                    }
                }
                Motion::Step(forward) => {
                    let came = if forward { i + 1 == n } else { i == 0 };
                    let from = if forward { at + 1.0 } else { at - 1.0 };
                    let (r, seen) = stand(area, item.size, from + (at - from) * t);
                    if came && forward {
                        let (r, seen) = stand(area, item.size, at);
                        (whole(r), (f32::from(seen) * t) as u8)
                    } else {
                        (whole(r), seen)
                    }
                }
            };
            let _ = th.place_faded(r, seen);
        }
        if let (Some(g), Motion::Step(forward)) = (&self.ghost, self.motion) {
            let moved = if forward {
                self.items.last()
            } else {
                self.items.first()
            };
            if let Some(m) = moved {
                let at = if forward { -t } else { n as f32 - 1.0 };
                let (r, seen) = stand(area, m.size, at);
                let seen = if forward {
                    seen
                } else {
                    (f32::from(seen) * (1.0 - t)) as u8
                };
                let _ = g.place_faded(whole(r), seen);
            }
        }
    }

    fn step(&mut self, win: Win, forward: bool) {
        if !self.visible || self.items.len() < 2 || matches!(self.motion, Motion::Closing(_)) {
            return;
        }
        // The ghost of one that goes back is in front of all, of one that comes is behind.
        let moved = if forward {
            self.items.rotate_left(1);
            self.items.last()
        } else {
            self.items.rotate_right(1);
            self.items.first()
        };
        let moved = moved.map(|m| m.hwnd);
        let ghost = |win: Win| moved.and_then(|h| Thumbnail::register(win.hwnd(), h).ok());
        self.motion = Motion::Step(forward);
        self.since = Instant::now();
        if forward {
            self.register(win);
            self.ghost = ghost(win);
        } else {
            self.ghost = ghost(win);
            self.register(win);
        }
        self.start(win, Motion::Step(forward));
        self.request_frame(win);
    }

    /// The motion is over.
    fn settle(&mut self, win: Win) {
        win.kill_timer(T_MOVE);
        let was = core::mem::replace(&mut self.motion, Motion::Still);
        self.ghost = None;
        self.place();
        if let Motion::Closing(go) = was {
            let front = self.items.first().map(|i| i.hwnd);
            self.hide(win);
            if let (true, Some(h)) = (go, front) {
                h.activate();
            }
        }
    }

    fn close(&mut self, win: Win, go: bool) {
        if self.visible && !matches!(self.motion, Motion::Closing(_)) {
            self.ghost = None;
            self.start(win, Motion::Closing(go));
        }
    }

    fn hide(&mut self, win: Win) {
        if self.visible {
            self.visible = false;
            win.kill_timer(T_MOVE);
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.ghost = None;
            self.items.clear(); // unregisters the thumbnails
            self.motion = Motion::Still;
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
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
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c, false));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("flip draw failed: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, sketch: bool) {
        let (w, h) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(6, 8, 14, 0.66));
        c.fill_round_rect_vgradient(
            Rect::new(0.0, h * 0.5, w, h * 0.5),
            0.0,
            Color::rgba(20, 50, 90, 0.0),
            Color::rgba(20, 50, 90, 0.35),
        );
        let Some(front) = self.items.first() else {
            c.text(
                &utf16("No open windows"),
                &self.empty,
                Rect::new(0.0, h / 2.0 - 20.0, w, 40.0),
                MUTED,
            );
            return;
        };
        if sketch {
            for (i, item) in self.items.iter().enumerate().rev() {
                let (r, seen) = stand((w, h), item.size, i as f32);
                let a = f32::from(seen) / 255.0;
                c.shadow(r, 8.0, 8.0, 24.0, Color::rgba(0, 0, 0, 0.5 * a));
                c.fill_round_rect(r, 8.0, Color::rgba(70, 84, 104, a));
                c.stroke_round_rect(r, 8.0, Color::rgba(255, 255, 255, 0.3 * a), 1.0);
                c.text(&item.title, &self.hint, r, TEXT.with_alpha(a));
            }
        }
        let tw = self.renderer.measure(&front.title, &self.title).min(700.0);
        let iw = if front.icon.is_some() { 34.0 } else { 0.0 };
        let chip = Rect::new((w - tw - iw) / 2.0 - 22.0, h - 92.0, tw + iw + 44.0, 48.0);
        c.fill_round_rect(chip, 16.0, Color::rgba(28, 28, 32, 0.9));
        c.stroke_round_rect(chip.inset(0.5, 0.5), 15.5, BORDER, 1.0);
        if let Some(img) = &front.icon {
            let at = Rect::new(chip.x + 20.0, chip.y + 12.0, 24.0, 24.0);
            c.image(img, at, 1.0);
        }
        let at = Rect::new(chip.x + 22.0 + iw - 6.0, chip.y, tw + 12.0, chip.h);
        c.text(&front.title, &self.title, at, TEXT);
        c.text(
            &utf16("Tab or the wheel for the next one  ·  Enter to go there"),
            &self.hint,
            Rect::new(0.0, h - 38.0, w, 20.0),
            FAINT,
        );
    }

    /// The window under a point of ours, the front ones first.
    fn at(&self, p: (i32, i32)) -> Option<usize> {
        let (x, y) = (p.0 as f32, p.1 as f32);
        self.items.iter().enumerate().position(|(i, item)| {
            let (r, seen) = stand(self.area(), item.size, i as f32);
            seen > 40 && r.contains(x, y)
        })
    }
}

impl WindowHandler for Flip {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => self.close(win, false),
            SHOW => self.show(win),
            HIDE => self.close(win, false),
            STEP => self.step(win, m.wparam == 1),
            FRAME => self.render(win),
            WM_PAINT => win.paint(|| ()),
            WM_TIMER if m.wparam == T_MOVE => {
                if self.progress() >= 1.0 {
                    self.settle(win);
                } else {
                    self.place();
                }
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                return None;
            }
            WM_MOUSEWHEEL => self.step(win, m.wheel_delta() < 0),
            WM_LBUTTONUP => match self.at(m.point()) {
                Some(i) => {
                    self.items.rotate_left(i);
                    if i > 0 {
                        self.register(win);
                    }
                    self.close(win, true);
                }
                None => self.close(win, false),
            },
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_TAB.0 {
                    self.step(win, !key_down(VK_SHIFT));
                } else if k == VK_DOWN.0 || k == VK_RIGHT.0 {
                    self.step(win, true);
                } else if k == VK_UP.0 || k == VK_LEFT.0 {
                    self.step(win, false);
                } else if k == VK_RETURN.0 {
                    self.close(win, true);
                } else if k == VK_ESCAPE.0 {
                    self.close(win, false);
                } else {
                    return None;
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Renders the stack with plain sheets for the windows (DWM draws the pictures), for design
/// review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut f = Flip::new(Default::default())?;
    let titles = [
        "Inbox",
        "Holiday.docx",
        "Pictures",
        "CrowShell",
        "Music",
        "Calculator",
    ];
    let sizes = [
        (1600.0, 900.0),
        (900.0, 1000.0),
        (1280.0, 800.0),
        (1900.0, 1060.0),
        (800.0, 600.0),
        (400.0, 600.0),
    ];
    f.items = titles
        .iter()
        .zip(sizes)
        .map(|(t, size)| Item {
            hwnd: Hwnd::default(),
            title: utf16(t),
            icon: None,
            home: None,
            size,
            thumb: None,
        })
        .collect();
    f.renderer.snapshot(1920, 1080, 96, path, |c| {
        c.clear(Color::rgba(70, 110, 150, 1.0));
        f.draw(c, true);
    })?;
    println!("flip snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_stand_smaller_and_fainter_the_farther_back() {
        let area = (1920.0, 1080.0);
        let (a, sa) = stand(area, (1000.0, 700.0), 0.0);
        let (b, sb) = stand(area, (1000.0, 700.0), 1.0);
        assert!(b.w < a.w && b.x < a.x && b.y < a.y);
        assert!(sa == 255 && sb == 255);
        assert_eq!(stand(area, (1000.0, 700.0), 7.0).1, 0);
        // One that flies past the viewer is gone when it is a place in front.
        assert_eq!(stand(area, (1000.0, 700.0), -1.0).1, 0);
        // Everything is on the screen.
        assert!(a.x >= 0.0 && a.right() <= area.0 && a.bottom() <= area.1);
    }
}
