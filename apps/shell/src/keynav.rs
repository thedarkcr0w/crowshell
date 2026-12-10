//! The dock by keyboard: Win+T goes to the apps (again: the next one; with Shift, the one
//! before), Win+B to the background apps. Then the arrow keys, Home, End and Tab go along the
//! dock, Enter or Space does what a click does, the menu key (or Shift+F10) what the right
//! button does, and Esc goes back to the window from before.

use crow_win32::msg::*;
use crow_win32::trayhost::Click;
use crow_win32::{Hwnd, Msg, Win};

use crate::App;
use crate::layout::Hit;

const VK_SPACE: u16 = 0x20;
const VK_APPS: u16 = 0x5D;
const VK_F10: u16 = 0x79;

/// The keyboard is on the dock.
#[derive(Default)]
pub struct KeyNav {
    on: bool,
    /// The window in front before.
    back: Option<Hwnd>,
}

/// The stop after this one, or before it, going round.
fn next(stops: &[Hit], at: Option<Hit>, forward: bool) -> Option<Hit> {
    let n = stops.len();
    let i = at.and_then(|h| stops.iter().position(|s| *s == h));
    let i = match (i, forward) {
        (None, true) => 0,
        (None, false) => n.checked_sub(1)?,
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
    };
    stops.get(i).copied()
}

impl App {
    /// Gives the keyboard to the dock, with `start` chosen.
    fn take_keys(&mut self, win: Win, start: Hit) {
        if !self.keynav.on {
            let me = std::process::id();
            self.keynav.back =
                crow_win32::hwnd::foreground().filter(|h| h.process_id() != Some(me));
        }
        self.reveal(win, 0);
        self.keynav.on = win.hwnd().activate();
        if self.keynav.on {
            self.choose(win, start);
        }
    }

    fn choose(&mut self, win: Win, hit: Hit) {
        self.hover_on = None;
        self.set_hover(win, Some(hit));
        self.request_frame(win);
    }

    /// Whether the keyboard is on the dock.
    pub(crate) fn keys_here(&self) -> bool {
        self.keynav.on
    }

    /// Win+T.
    pub(crate) fn keys_to_apps(&mut self, win: Win, forward: bool) {
        let l = self.layout(win);
        let more = (l.more.w > 0.0).then_some(Hit::More);
        let apps: Vec<Hit> = (0..l.apps.len()).map(Hit::App).chain(more).collect();
        let at = self.dock.hover.filter(|_| self.keynav.on);
        let Some(hit) = next(&apps, at, forward) else {
            return;
        };
        if self.keynav.on {
            self.choose(win, hit);
        } else {
            self.take_keys(win, hit);
        }
    }

    /// Win+B.
    pub(crate) fn keys_to_tray(&mut self, win: Win) {
        self.take_keys(win, Hit::Tray);
    }

    /// The dock is not in front any more.
    pub(crate) fn keys_gone(&mut self, win: Win) {
        if core::mem::take(&mut self.keynav.on) {
            self.keynav.back = None;
            self.set_hover(win, None);
            self.linger(win);
        }
    }

    /// Whether the key was for the dock; then does it.
    pub(crate) fn nav_key(&mut self, win: Win, m: &Msg) -> bool {
        if !self.keynav.on {
            return false;
        }
        let stops = self.layout(win).stops();
        let at = self.dock.hover;
        let k = m.vkey();
        let go = |forward| next(&stops, at, forward);
        let to = match k {
            k if k == VK_RIGHT.0 || k == VK_DOWN.0 => go(true),
            k if k == VK_LEFT.0 || k == VK_UP.0 => go(false),
            k if k == VK_TAB.0 => go(!key_down(VK_SHIFT)),
            k if k == VK_HOME.0 => stops.first().copied(),
            k if k == VK_END.0 => stops.last().copied(),
            k if k == VK_ESCAPE.0 => {
                let back = self.keynav.back.take();
                self.keys_gone(win);
                if let Some(h) = back.filter(|h| h.is_window()) {
                    h.activate();
                }
                return true;
            }
            k if k == VK_RETURN.0 || k == VK_SPACE => {
                if let Some(hit) = at {
                    self.hide_preview(win);
                    match hit {
                        Hit::TrayIcon(i) => {
                            let place = self.middle_of(win, hit);
                            self.click_tray_icon(i, Click::Enter, place);
                        }
                        hit => self.press(win, hit),
                    }
                }
                return true;
            }
            k if k == VK_APPS || (k == VK_F10 && key_down(VK_SHIFT)) => {
                if let Some(hit) = at {
                    self.hide_preview(win);
                    match hit {
                        Hit::TrayIcon(i) => {
                            let place = self.middle_of(win, hit);
                            self.click_tray_icon(i, Click::Menu, place);
                        }
                        hit => self.press_right(win, hit),
                    }
                }
                return true;
            }
            _ => return false,
        };
        if let Some(hit) = to {
            self.choose(win, hit);
        }
        true
    }

    /// The middle of a part of the dock, on the screen.
    fn middle_of(&self, win: Win, hit: Hit) -> Option<(i32, i32)> {
        let r = self.layout(win).rect_of(hit)?;
        let at = self.shape.on_screen(self.rect?, r, self.d(win));
        Some(((at.left + at.right) / 2, (at.top + at.bottom) / 2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stops_go_round() {
        let stops = [Hit::Start, Hit::App(0), Hit::Tray];
        assert_eq!(next(&stops, None, true), Some(Hit::Start));
        assert_eq!(next(&stops, None, false), Some(Hit::Tray));
        assert_eq!(next(&stops, Some(Hit::Tray), true), Some(Hit::Start));
        assert_eq!(next(&stops, Some(Hit::Start), false), Some(Hit::Tray));
        // It went (an app was closed): from the start.
        assert_eq!(next(&stops, Some(Hit::App(7)), true), Some(Hit::Start));
        assert_eq!(next(&[], None, false), None);
        assert_eq!(next(&[], None, true), None);
    }
}
