//! Docks on the other monitors (setting `dock.all_displays`, on by default).
//!
//! Each mirror is its own layered window with its own appbar band and wallpaper glass, drawn by
//! the main dock with the same content. Its handler owns nothing: it forwards the mouse,
//! activation and appbar messages to the main dock as [`INPUT`], which handles them as if they
//! happened on that monitor (popups then open above the mirror the user used).

use crow_render::{Image, LayeredSurface};
use crow_win32::appbar::AppBar;
use crow_win32::monitor::MonitorRects;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, Window, WindowHandler};

use crate::glass::Glass;

/// To the main dock: `wparam` = mirror index | message << 8 | 16 bits of the original
/// `wparam` << 24 (its high word for the wheel delta, its low word otherwise); `lparam` = the
/// original `lparam`.
pub const INPUT: u32 = WM_APP + 10;
/// The appbar callback message of a mirror (forwarded as [`INPUT`]).
pub const APPBAR: u32 = WM_APP + 11;

pub fn encode(idx: usize, m: &Msg) -> usize {
    let half = if m.id == WM_MOUSEWHEEL {
        (m.wparam >> 16) & 0xFFFF
    } else {
        m.wparam & 0xFFFF
    };
    (idx & 0xFF) | ((m.id as usize & 0xFFFF) << 8) | (half << 24)
}

/// (mirror index, the original message with its `wparam` half restored).
pub fn decode(wparam: usize, lparam: isize) -> (usize, Msg) {
    let idx = wparam & 0xFF;
    let id = ((wparam >> 8) & 0xFFFF) as u32;
    let half = (wparam >> 24) & 0xFFFF;
    let wparam = if id == WM_MOUSEWHEEL {
        half << 16
    } else {
        half
    };
    (idx, Msg { id, wparam, lparam })
}

pub struct Handler {
    pub idx: usize,
    pub main: Win,
    tracking: bool,
}

impl Handler {
    pub fn new(idx: usize, main: Win) -> Self {
        Self {
            idx,
            main,
            tracking: false,
        }
    }
}

impl WindowHandler for Handler {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 means the PC, as on the main dock; nothing closes a dock but its Quit.
            _ if m.is_close() => {
                if m.id == WM_SYSCOMMAND {
                    self.main.post(WM_SYSCOMMAND, SC_CLOSE, 0);
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                self.main.post(INPUT, encode(self.idx, &m), m.lparam);
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.main.post(INPUT, encode(self.idx, &m), m.lparam);
                Some(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP | WM_MOUSEWHEEL => {
                self.main.post(INPUT, encode(self.idx, &m), m.lparam);
                Some(0)
            }
            crate::quick::DROP => {
                self.main.post(INPUT, encode(self.idx, &m), m.lparam);
                Some(0)
            }
            APPBAR | WM_ACTIVATE | WM_WINDOWPOSCHANGED => {
                // The appbar wants to hear about these; the main dock owns it.
                self.main.post(INPUT, encode(self.idx, &m), m.lparam);
                None
            }
            WM_DPICHANGED => {
                // This display's scale changed; the dock may be on another one.
                self.main.post(crate::RELAYOUT, 0, 0);
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ()); // layered: contents come from UpdateLayeredWindow
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            _ => None,
        }
    }
}

/// One mirror dock and where it is.
pub struct Mirror {
    /// Declared first: revoked while the window is still there.
    pub drops: crate::quick::Drops,
    pub window: Window,
    pub surface: LayeredSurface,
    pub appbar: Option<AppBar>,
    pub mon: MonitorRects,
    pub band: Option<PxRect>,
    pub rect: Option<PxRect>,
    pub glass: Option<Glass>,
    pub glass_image: Option<(PxRect, Image)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_round_trips() {
        let wheel = Msg {
            id: WM_MOUSEWHEEL,
            wparam: (0xFF88usize) << 16,
            lparam: 0x0010_0020,
        };
        let (i, m) = decode(encode(3, &wheel), wheel.lparam);
        assert_eq!(
            (i, m.id, m.wparam, m.lparam),
            (3, WM_MOUSEWHEEL, 0xFF88 << 16, 0x0010_0020)
        );
        let ab = Msg {
            id: APPBAR,
            wparam: 2,
            lparam: 1,
        };
        let (i, m) = decode(encode(1, &ab), ab.lparam);
        assert_eq!((i, m.id, m.wparam), (1, APPBAR, 2));
    }
}
