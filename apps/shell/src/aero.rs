//! What the dock does of Windows 7's Aero: peeking at a window or the desktop ([`crate::peek`]),
//! shaking a window to minimize the others ([`crate::drag_snap`]) and Flip 3D
//! ([`crate::flip`]).

use crow_win32::toplevel::{self, Eligibility};
use crow_win32::{Hwnd, Win, monitor};

use crate::{App, FLIP_CLASS, TIMER_DESKTOP, TIMER_PEEK, create_panel, flip, peek};

const FADE_MS: u32 = 10;
/// Resting on the dock's end this long peeks at the desktop.
const REST_MS: u32 = 500;

#[derive(Default)]
pub struct Aero {
    peek: Option<peek::Peek>,
    /// The window that was shaken, and those it minimized.
    shaken: Option<(Hwnd, Vec<Hwnd>)>,
    flip: Option<(crow_win32::Window, crow_win32::WindowClass, flip::Mailbox)>,
    flip_open: bool,
    /// The desktop is being peeked at.
    at_desktop: bool,
}

impl App {
    /// Shows `target` in its place, or the desktop, and glass where the other windows are.
    pub(crate) fn start_peek(&mut self, win: Win, target: Option<Hwnd>) {
        // Hidden windows are measured: nothing is put on the screen.
        if !self.settings.peek || self.measure.is_some() || !self.fullscreen.is_empty() {
            return;
        }
        if let Some(p) = &mut self.aero.peek {
            p.switch(target);
        } else {
            match peek::Peek::start(target) {
                Ok(p) => self.aero.peek = Some(p),
                Err(e) => {
                    eprintln!("peek unavailable: {e}");
                    return;
                }
            }
            win.set_timer(TIMER_PEEK, FADE_MS);
        }
        // The dock and its previews stay above it.
        win.raise_topmost();
        for m in &self.mirrors {
            m.window.win().raise_topmost();
        }
        if let Some((w, _, _)) = &self.preview {
            w.win().raise_topmost();
        }
        if let Some(t) = &self.tooltip {
            t.window.win().raise_topmost();
        }
    }

    /// The pointer came to (or left) the dock's end.
    pub(crate) fn follow_desktop(&mut self, win: Win, there: bool) {
        win.kill_timer(TIMER_DESKTOP);
        if there {
            win.set_timer(TIMER_DESKTOP, REST_MS);
        } else if core::mem::take(&mut self.aero.at_desktop) {
            self.stop_peek(win);
        }
    }

    pub(crate) fn peek_desktop(&mut self, win: Win) {
        self.start_peek(win, None);
        self.aero.at_desktop = self.aero.peek.is_some();
    }

    pub(crate) fn stop_peek(&mut self, win: Win) {
        if self.aero.peek.take().is_some() {
            win.kill_timer(TIMER_PEEK);
        }
    }

    pub(crate) fn fade_peek(&mut self, win: Win) {
        if self.aero.peek.as_mut().is_none_or(peek::Peek::tick) {
            win.kill_timer(TIMER_PEEK);
        }
    }

    /// A window was shaken: the others are minimized, or come back when they were.
    pub(crate) fn shake(&mut self, h: Hwnd) {
        if !self.settings.shake {
            return;
        }
        if let Some((of, others)) = self.aero.shaken.take()
            && of == h
        {
            let mut back = others.into_iter().rev().filter(|o| o.is_minimized());
            if let Some(first) = back.next() {
                first.restore_behind();
                back.for_each(Hwnd::restore_behind);
                h.activate();
                return;
            }
        }
        let others: Vec<Hwnd> = self
            .dock
            .list
            .entries
            .iter()
            .map(|e| e.hwnd)
            .filter(|o| *o != h && !o.is_minimized())
            .collect();
        for o in &others {
            o.minimize();
        }
        if !others.is_empty() {
            self.aero.shaken = Some((h, others));
        }
    }

    /// Opens Flip 3D over the monitor under the cursor, or goes on to the next window in it.
    pub(crate) fn flip(&mut self, win: Win) {
        if self.aero.flip.is_none() {
            match create_panel(FLIP_CLASS, "CrowShell Flip 3D", flip::Flip::new) {
                Ok(f) => self.aero.flip = Some(f),
                Err(e) => {
                    eprintln!("Flip 3D unavailable: {e}");
                    return;
                }
            }
        }
        let Some((w, _, mailbox)) = &self.aero.flip else {
            return;
        };
        if self.aero.flip_open {
            w.win().post(flip::STEP, 1, 0);
            return;
        }
        let me = std::process::id();
        let mut windows: Vec<Hwnd> = toplevel::enumerate()
            .into_iter()
            .filter(|h| toplevel::eligibility(*h) == Eligibility::Listed)
            .filter(|h| h.process_id() != Some(me) && !self.multitask.is_away(*h))
            .collect();
        crate::apps::most_recent_first(&mut windows, crow_win32::hwnd::foreground(), |h| {
            self.dock.apps.last_used(h)
        });
        let Some(m) = monitor::cursor()
            .and_then(|(x, y)| monitor::containing(x, y))
            .or_else(monitor::primary)
        else {
            return;
        };
        *mailbox.borrow_mut() = Some(flip::Request {
            windows,
            area: m.monitor,
            reply_to: win,
        });
        w.win().post(flip::SHOW, 0, 0);
        self.aero.flip_open = true;
        self.hide_preview(win);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    pub(crate) fn flip_closed(&mut self) {
        self.aero.flip_open = false;
        self.aero.flip = None; // it is not wanted often
    }

    pub(crate) fn drop_aero(&mut self) {
        self.aero = Aero::default();
    }
}
