//! A dock that hides (`dock.autohide`): the docks take no room from the screen and are not
//! there until the pointer comes to their edge, where a strip two pixels thick waits for it
//! (a window, so nothing is ever polled). The dock goes again a moment after the pointer left
//! it, unless something of it is open.

use std::time::{Duration, Instant};

use crow_config::Edge;
use crow_render::{Color, LayeredSurface, Rect};
use crow_win32::msg::*;
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi, monitor,
};

use crate::{App, TIMER_HIDE, TIMER_SLIDE};

/// To the dock: the pointer is at the edge where the dock of this number (`wparam`) is.
pub const TOUCHED: u32 = WM_APP + 160;

const CLASS: &str = "CrowShell.DockEdge";
/// How thick the strip is, in pixels.
const THICK: i32 = 2;
/// After the pointer left.
const LINGER_MS: u32 = 450;
const SLIDE: Duration = Duration::from_millis(150);
const SLIDE_MS: u32 = 10;
/// How far the dock comes up, in DIPs.
const RISE: f32 = 14.0;

struct Strip {
    window: Window,
    surface: LayeredSurface,
    at: PxRect,
}

struct Handler {
    number: usize,
    dock: Win,
}

impl WindowHandler for Handler {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // The dock's edge goes only with the dock.
            _ if m.is_close() => Some(0),
            WM_MOUSEMOVE => {
                self.dock.post(TOUCHED, self.number, 0);
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct AutoHide {
    on: bool,
    /// The dock that is out: 0 is the main one, the next the mirrors.
    out: Option<usize>,
    /// When it began to come (`true`) or go.
    slide: Option<(Instant, bool)>,
    strips: Vec<Strip>,
    class: Option<WindowClass>,
}

/// The dock that was out is under an app that fills its display: it is in again, as if the
/// pointer had left it (pure; unit tested).
fn gone_under(out: Option<usize>, covered: impl Fn(usize) -> bool) -> bool {
    out.is_some_and(covered)
}

impl App {
    /// Whether the docks hide at all.
    pub(crate) fn hides(&self) -> bool {
        self.settings.autohide && self.measure.is_none()
    }

    /// Whether an app fills the display of the dock of this number.
    fn dock_covered(&self, number: usize) -> bool {
        let mon = match number {
            0 => self.mon,
            n => self.mirrors.get(n - 1).map(|m| m.mon),
        };
        self.is_covered(mon.map(|m| m.monitor))
    }

    /// Whether the dock of this number is not on the screen now.
    pub(crate) fn is_away(&self, number: usize) -> bool {
        self.dock_covered(number) || (self.hides() && self.hide.out != Some(number))
    }

    /// Shows the docks that are to be on the screen and hides the others; puts the strips
    /// at the edges of the displays.
    pub(crate) fn show_docks(&mut self, win: Win) {
        let on = self.hides();
        if on != self.hide.on {
            self.hide.on = on;
            self.hide.out = None;
            self.hide.slide = None;
            win.kill_timer(TIMER_HIDE);
            win.kill_timer(TIMER_SLIDE);
            self.present(255, 0);
        }
        if gone_under(self.hide.out, |n| self.dock_covered(n)) {
            // Nothing looks every moment whether a dock under a game is still used.
            self.hide.out = None;
            self.hide.slide = None;
            win.kill_timer(TIMER_HIDE);
            win.kill_timer(TIMER_SLIDE);
            self.present(255, 0);
        }
        win.set_visible(!self.is_away(0));
        for (i, m) in self.mirrors.iter().enumerate() {
            m.window.win().set_visible(!self.is_away(i + 1));
        }
        self.place_strips(win);
        self.docks_back(win);
    }

    fn place_strips(&mut self, win: Win) {
        let displays: Vec<PxRect> = if self.hides() {
            let mirrors = self.mirrors.iter().map(|m| m.mon.monitor);
            self.mon
                .map(|m| m.monitor)
                .into_iter()
                .chain(mirrors)
                .collect()
        } else {
            Vec::new()
        };
        self.hide.strips.truncate(displays.len());
        if displays.is_empty() {
            return;
        }
        if self.hide.class.is_none() {
            self.hide.class = WindowClass::register(CLASS).ok();
        }
        for (number, display) in displays.into_iter().enumerate() {
            let at = self.shape.edge_of(display, THICK);
            let covered = self.is_covered(Some(display));
            if self.hide.strips.len() <= number {
                let Some(class) = &self.hide.class else {
                    return;
                };
                let opts = WindowOptions {
                    title: String::new(),
                    kind: WindowKind::LayeredDock,
                    width_dips: 1.0,
                    height_dips: 1.0,
                    no_redirection_bitmap: false,
                };
                let Ok(window) =
                    Window::create(class, &opts, Box::new(Handler { number, dock: win }))
                else {
                    return;
                };
                self.hide.strips.push(Strip {
                    surface: LayeredSurface::new(window.win()),
                    window,
                    at: PxRect::default(),
                });
            }
            let s = &mut self.hide.strips[number];
            if s.at != at {
                s.at = at;
                // As good as invisible, but there for the pointer.
                let drawn = s.surface.draw(&self.dock.renderer, at, 96, |c| {
                    let (w, h) = c.size();
                    c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0, 0, 0, 0.012));
                });
                if let Err(e) = drawn {
                    eprintln!("dock edge: {e}");
                }
            }
            s.window.win().set_visible(!covered);
        }
    }

    /// The pointer came to the edge of this dock, or something of it opens.
    pub(crate) fn reveal(&mut self, win: Win, number: usize) {
        if !self.hides() {
            return;
        }
        win.kill_timer(TIMER_HIDE);
        let going = matches!(self.hide.slide, Some((_, false)));
        if self.hide.out == Some(number) && !going {
            // It may not be under the pointer, and so not hear it leave.
            win.set_timer(TIMER_HIDE, LINGER_MS);
            return;
        }
        self.hide.out = Some(number);
        self.present(0, 0); // what it last showed stays unseen until it is drawn anew
        self.stale = false;
        self.numbers_due(win); // not read while nobody saw them
        self.render(win, crate::Part::All);
        self.slide(win, true);
        self.show_docks(win);
        win.set_timer(TIMER_HIDE, LINGER_MS * 2);
    }

    /// The pointer left a dock.
    pub(crate) fn linger(&self, win: Win) {
        if self.hide.out.is_some() && self.hides() {
            win.set_timer(TIMER_HIDE, LINGER_MS);
        }
    }

    /// The dock was left a moment ago: it goes, unless it is still in use.
    pub(crate) fn tuck(&mut self, win: Win) {
        if !self.hides() || self.hide.out.is_none() {
            win.kill_timer(TIMER_HIDE);
            return;
        }
        let rect = match self.hide.out {
            Some(n) if n > 0 => self.mirrors.get(n - 1).and_then(|m| m.rect),
            _ => self.rect,
        };
        let over = |r: Option<PxRect>| {
            monitor::cursor()
                .zip(r)
                .is_some_and(|((x, y), r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
        };
        if over(rect) || self.drag.is_some() || self.something_open() || self.keys_here() {
            return; // the timer goes on until then
        }
        win.kill_timer(TIMER_HIDE);
        self.slide(win, false);
    }

    /// Whether a panel or menu of the dock is on the screen.
    fn something_open(&self) -> bool {
        let seen = |w: Option<&Window>| w.is_some_and(|w| w.win().hwnd().is_visible());
        seen(self.launcher.as_ref().map(|p| &p.0))
            || seen(self.menu.as_ref().map(|p| &p.0))
            || seen(self.preview.as_ref().map(|p| &p.0))
            || seen(self.quick.as_ref().map(|p| &p.0))
            || seen(self.calendar.as_ref().map(|p| &p.0))
            || seen(self.clip_panel.as_ref().map(|p| &p.0))
            || seen(self.emoji.as_ref().map(|p| &p.0))
            || seen(self.monitor.as_ref().map(|p| &p.0))
            || seen(self.tray_panel.as_ref().map(|p| &p.0))
            || seen(self.classic.as_ref().map(|p| &p.0))
            || seen(self.run_box.as_ref().map(|p| &p.0))
    }

    fn slide(&mut self, win: Win, come: bool) {
        self.hide.slide = Some((Instant::now(), come));
        win.set_timer(TIMER_SLIDE, SLIDE_MS);
    }

    /// One step of coming or going.
    pub(crate) fn slide_step(&mut self, win: Win) {
        let Some((since, come)) = self.hide.slide else {
            win.kill_timer(TIMER_SLIDE);
            return;
        };
        let t = since.elapsed().as_secs_f32() / SLIDE.as_secs_f32();
        let t = if crow_win32::access::animations() {
            t.min(1.0)
        } else {
            1.0
        };
        let there = if come { t } else { 1.0 - t };
        let eased = 1.0 - (1.0 - there).powi(3);
        let down = match self.shape.edge {
            Edge::Bottom => 1.0,
            Edge::Top => -1.0,
            Edge::Left | Edge::Right => 0.0,
        };
        let dy = dpi::to_px(RISE * (1.0 - eased), win.dpi()) as f32 * down;
        self.present((eased * 255.0) as u8, dy as i32);
        if t >= 1.0 {
            self.hide.slide = None;
            win.kill_timer(TIMER_SLIDE);
            if !come {
                self.hide.out = None;
                self.hide_preview(win);
                if let Some(t) = self.tooltip.as_mut() {
                    t.hide();
                }
                self.show_docks(win);
                self.present(255, 0);
            }
        }
    }

    /// How see-through the docks are, and how far from their place.
    fn present(&mut self, alpha: u8, dy: i32) {
        let mirrors = self.mirrors.iter_mut().map(|m| &mut m.surface);
        for s in self.surface.iter_mut().chain(mirrors) {
            s.set_presentation(alpha, dy);
            if let Err(e) = s.present() {
                eprintln!("dock: {e}");
            }
        }
    }

    pub(crate) fn drop_strips(&mut self) {
        self.hide.strips.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dock_out_under_a_game_goes_in() {
        let game_on = |d: usize| move |n: usize| n == d;
        assert!(gone_under(Some(0), game_on(0)));
        assert!(gone_under(Some(2), game_on(2)));
        // A game on another display, or no dock out: nothing changes.
        assert!(!gone_under(Some(1), game_on(0)));
        assert!(!gone_under(None, game_on(0)));
    }
}
