//! A title bar of an app's own: Minimize, Maximize and Close drawn in the window's top right
//! corner, and the frame's hit testing (resize edges, dragging, Snap Layouts on Maximize).
//! The window's handler passes its messages to [`Caption::on_message`] first.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_theme::{FONT_ICONS, TEXT};
use crow_win32::msg::{self, WM_CREATE, WM_SYSCOMMAND};
use crow_win32::{Msg, Win, dpi};

const BUTTON_W: f32 = 46.0;
const BUTTON_H: f32 = 36.0;
/// What the buttons take of the window's width.
pub const WIDTH: f32 = 3.0 * BUTTON_W;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    fn all(width: f32) -> [(Rect, Button); 3] {
        let r = |i: f32| Rect::new(width - (3.0 - i) * BUTTON_W, 0.0, BUTTON_W, BUTTON_H);
        [
            (r(0.0), Button::Minimize),
            (r(1.0), Button::Maximize),
            (r(2.0), Button::Close),
        ]
    }

    /// The one a non-client hit code stands for.
    fn of(code: usize) -> Option<Self> {
        match code as isize {
            msg::HTMINBUTTON => Some(Button::Minimize),
            msg::HTMAXBUTTON => Some(Button::Maximize),
            msg::HTCLOSE => Some(Button::Close),
            _ => None,
        }
    }
}

/// Answers a `WM_GETMINMAXINFO`: the window gets no smaller than this (DIPs), or than its
/// display.
pub fn least(win: Win, m: &Msg, (w, h): (f32, f32)) {
    let d = win.dpi();
    let (w, h) = (dpi::to_px(w, d), dpi::to_px(h, d));
    let room = crow_win32::monitor::of_window(win.hwnd());
    let (mw, mh) = room.map_or((w, h), |m| (m.work.width(), m.work.height()));
    m.set_min_size(w.min(mw), h.min(mh));
}

pub struct Caption {
    glyph: TextStyle,
    hover: Option<Button>,
    /// Height of the title bar: the window is dragged by what is free of it.
    height: f32,
}

impl Caption {
    pub fn new(r: &Renderer, height: f32) -> crow_render::Result<Self> {
        Ok(Self {
            glyph: r.text_style(FONT_ICONS, 10.0, WEIGHT_NORMAL, Align::Center)?,
            hover: None,
            height,
        })
    }

    /// Answers the messages that are the title bar's. `control` says whether there is
    /// something to click at a point (DIPs) of it.
    pub fn on_message(
        &mut self,
        win: Win,
        m: &Msg,
        control: impl FnOnce(f32, f32) -> bool,
    ) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                win.set_custom_caption();
                None // the window's own work is still to be done
            }
            msg::WM_NCHITTEST => self.hit_test(win, m, control),
            msg::WM_NCMOUSEMOVE => {
                let h = Button::of(m.wparam);
                if h.is_some() {
                    win.track_mouse_leave_nonclient();
                }
                self.set_hover(win, h);
                h.map(|_| 0)
            }
            msg::WM_NCMOUSELEAVE | msg::WM_MOUSEMOVE => {
                self.set_hover(win, None);
                None
            }
            msg::WM_NCLBUTTONDOWN | msg::WM_NCLBUTTONDBLCLK => Button::of(m.wparam).map(|_| 0),
            msg::WM_NCLBUTTONUP => {
                match Button::of(m.wparam)? {
                    Button::Minimize => win.post(WM_SYSCOMMAND, msg::SC_MINIMIZE, 0),
                    Button::Maximize if win.hwnd().is_maximized() => {
                        win.post(WM_SYSCOMMAND, msg::SC_RESTORE, 0)
                    }
                    Button::Maximize => win.post(WM_SYSCOMMAND, msg::SC_MAXIMIZE, 0),
                    Button::Close => win.close(),
                }
                Some(0)
            }
            _ => None,
        }
    }

    fn set_hover(&mut self, win: Win, h: Option<Button>) {
        if h != self.hover {
            self.hover = h;
            win.invalidate();
        }
    }

    fn hit_test(&self, win: Win, m: &Msg, control: impl FnOnce(f32, f32) -> bool) -> Option<isize> {
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let (w, h) = win.client_size_px();
        if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 {
            return None; // the side and bottom borders: Windows' own
        }
        let d = win.dpi();
        let frame = crow_win32::window::frame_thickness(d);
        if !win.hwnd().is_maximized() && cy < frame {
            return Some(if cx < 2 * frame {
                msg::HTTOPLEFT
            } else if cx >= w as i32 - 2 * frame {
                msg::HTTOPRIGHT
            } else {
                msg::HTTOP
            });
        }
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        let button = Button::all(dpi::to_dips(w as i32, d))
            .into_iter()
            .find(|(r, _)| r.contains(x, y));
        Some(match button {
            Some((_, Button::Minimize)) => msg::HTMINBUTTON,
            Some((_, Button::Maximize)) => msg::HTMAXBUTTON,
            Some((_, Button::Close)) => msg::HTCLOSE,
            None if y >= self.height || control(x, y) => msg::HTCLIENT,
            None => msg::HTCAPTION,
        })
    }

    pub fn draw(&self, c: &mut Canvas<'_>, win: Win) {
        for (r, b) in Button::all(c.size().0) {
            let glyph = match b {
                Button::Minimize => 0xE921u16,
                Button::Maximize if win.hwnd().is_maximized() => 0xE923,
                Button::Maximize => 0xE922,
                Button::Close => 0xE8BB,
            };
            if self.hover == Some(b) {
                let color = match b {
                    Button::Close => Color::rgba(196, 43, 28, 1.0),
                    _ => Color::rgba(255, 255, 255, 0.08),
                };
                c.fill_rect(r, color);
            }
            c.text(&[glyph], &self.glyph, r, TEXT);
        }
    }
}
