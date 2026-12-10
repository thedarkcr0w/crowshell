//! Snapping a window by dragging it to an edge of the screen, with a preview of where it will
//! go. Explorer does this while it runs; the dock uses this only without it. A short timer
//! follows the pointer from the start of a drag (`EVENT_SYSTEM_MOVESIZESTART`) to its end, and
//! only then. Shaking the window (Aero Shake) is noticed with the same timer.
//! <https://learn.microsoft.com/en-us/windows/win32/winauto/event-constants>

use std::time::Instant;

use crow_render::{LayeredSurface, Rect, Renderer};
use crow_theme::ACCENT;
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
    monitor,
};

use crate::snap;

const CLASS: &str = "CrowShell.SnapPreview";

/// Where a dragged window goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    Full,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Zone {
    /// The zone for the pointer at `at` on a display.
    pub fn at(at: (i32, i32), display: PxRect) -> Option<Self> {
        const EDGE: i32 = 3;
        let corner = display.height() / 5;
        let (top, bottom) = (at.1 - display.top, display.bottom - 1 - at.1);
        let left = at.0 - display.left < EDGE;
        let right = display.right - 1 - at.0 < EDGE;
        Some(match (left, right) {
            (true, _) if top < corner => Zone::TopLeft,
            (true, _) if bottom < corner => Zone::BottomLeft,
            (true, _) => Zone::Left,
            (_, true) if top < corner => Zone::TopRight,
            (_, true) if bottom < corner => Zone::BottomRight,
            (_, true) => Zone::Right,
            _ if top < EDGE => Zone::Full,
            _ => return None,
        })
    }

    pub fn rect(self, work: PxRect) -> PxRect {
        let mid = work.top + work.height() / 2;
        let half = |s| snap::half(work, s);
        match self {
            Zone::Full => work,
            Zone::Left => half(snap::Side::Left),
            Zone::Right => half(snap::Side::Right),
            Zone::TopLeft => PxRect {
                bottom: mid,
                ..half(snap::Side::Left)
            },
            Zone::BottomLeft => PxRect {
                top: mid,
                ..half(snap::Side::Left)
            },
            Zone::TopRight => PxRect {
                bottom: mid,
                ..half(snap::Side::Right)
            },
            Zone::BottomRight => PxRect {
                top: mid,
                ..half(snap::Side::Right)
            },
        }
    }
}

/// A window being dragged.
pub struct Drag {
    pub hwnd: Hwnd,
    /// Its size when the drag began; `None` when it was maximized (it shrinks as it is torn
    /// off the edge).
    size: Option<(i32, i32)>,
    zone: Option<(Zone, PxRect)>,
    preview: Option<Preview>,
    shake: (Shake, Shake),
    snaps: bool,
    since: Instant,
}

/// Notices the pointer going back and forth quickly, along one axis.
#[derive(Default)]
struct Shake {
    /// Which way it goes, and how far it got that way.
    way: i32,
    far: Option<i32>,
    /// When it turned around, in milliseconds.
    turns: Vec<u64>,
}

impl Shake {
    /// It went at least this far, in pixels, before it turned around,
    const FAR: i32 = 36;
    /// and turned around this often,
    const TURNS: usize = 4;
    /// in this long.
    const WITHIN: u64 = 900;

    /// The pointer is at `at` now; whether that makes it a shake.
    fn feed(&mut self, at: i32, now: u64) -> bool {
        let far = *self.far.get_or_insert(at);
        if self.way == 0 {
            if (at - far).abs() >= Self::FAR {
                (self.way, self.far) = ((at - far).signum(), Some(at));
            }
            return false;
        }
        if (at - far) * self.way > 0 {
            self.far = Some(at);
        } else if (far - at) * self.way >= Self::FAR {
            (self.way, self.far) = (-self.way, Some(at));
            self.turns.push(now);
            self.turns.retain(|t| now - t <= Self::WITHIN);
            if self.turns.len() >= Self::TURNS {
                *self = Self::default();
                return true;
            }
        }
        false
    }
}

impl Drag {
    /// `snaps`: it may go to an edge; otherwise only shaking it means something.
    pub fn begin(hwnd: Hwnd, snaps: bool) -> Self {
        Self {
            snaps,
            size: (!hwnd.is_maximized())
                .then(|| hwnd.rect().map(|r| (r.width(), r.height())))
                .flatten(),
            hwnd,
            zone: None,
            preview: None,
            shake: Default::default(),
            since: Instant::now(),
        }
    }

    /// It is being resized, not moved.
    fn resized(&self) -> bool {
        let now = self.hwnd.rect().map(|r| (r.width(), r.height()));
        self.size.is_some() && now != self.size
    }

    /// Follows the pointer: shows where the window would go. Returns whether it was shaken.
    pub fn follow(&mut self) -> bool {
        let at = monitor::cursor().filter(|_| !self.resized());
        let now = self.since.elapsed().as_millis() as u64;
        let shaken = at.is_some_and(|(x, y)| {
            let (a, b) = &mut self.shake;
            a.feed(x, now) | b.feed(y, now)
        });
        let zone = at.filter(|_| self.snaps).and_then(|at| {
            let m = monitor::containing(at.0, at.1)?;
            Some((Zone::at(at, m.monitor)?, m.work))
        });
        if zone == self.zone {
            return shaken;
        }
        self.zone = zone;
        match zone {
            Some((z, work)) => {
                if self.preview.is_none() {
                    self.preview = Preview::new().ok();
                }
                if let Some(p) = &mut self.preview {
                    p.show(z.rect(work));
                }
            }
            None => {
                if let Some(p) = &self.preview {
                    p.window.win().set_visible(false);
                }
            }
        }
        shaken
    }

    /// The drag ended: where the window goes, and the display's work area.
    pub fn end(mut self) -> Option<(Hwnd, Zone, PxRect)> {
        self.follow();
        let (zone, work) = self.zone?;
        Some((self.hwnd, zone, work))
    }
}

/// The translucent card over the place.
struct Preview {
    window: Window,
    _class: WindowClass,
    renderer: Renderer,
    surface: LayeredSurface,
}

struct Passive;

impl WindowHandler for Passive {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == crow_win32::msg::WM_PAINT {
            win.paint(|| ());
            return Some(0);
        }
        None
    }
}

impl Preview {
    fn new() -> crow_win32::Result<Self> {
        let class = WindowClass::register(CLASS)?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Overlay,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Passive))?;
        Ok(Self {
            surface: LayeredSurface::new(window.win()),
            renderer: Renderer::new()?,
            window,
            _class: class,
        })
    }

    fn show(&mut self, at: PxRect) {
        let d = self.window.win().dpi();
        let size = (dpi::to_dips(at.width(), d), dpi::to_dips(at.height(), d));
        let r = self.surface.draw(&self.renderer, at, d, |c| {
            let card = Rect::new(8.0, 8.0, size.0 - 16.0, size.1 - 16.0);
            c.fill_round_rect(card, 12.0, ACCENT.with_alpha(0.22));
            c.stroke_round_rect(card.inset(1.0, 1.0), 11.0, ACCENT.with_alpha(0.75), 2.0);
        });
        match r {
            Ok(_) => self.window.win().set_visible(true),
            Err(e) => eprintln!("snap preview: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: PxRect = PxRect {
        left: 2560,
        top: 0,
        right: 5120,
        bottom: 1440,
    };
    const WORK: PxRect = PxRect { bottom: 1376, ..D };

    #[test]
    fn edges_and_corners() {
        assert_eq!(Zone::at((3800, 0), D), Some(Zone::Full));
        assert_eq!(Zone::at((2560, 700), D), Some(Zone::Left));
        assert_eq!(Zone::at((5119, 700), D), Some(Zone::Right));
        assert_eq!(Zone::at((2561, 10), D), Some(Zone::TopLeft));
        assert_eq!(Zone::at((5119, 1439), D), Some(Zone::BottomRight));
        assert_eq!(Zone::at((3800, 700), D), None);
        // The bottom edge is the dock's: nothing happens there.
        assert_eq!(Zone::at((3800, 1439), D), None);
    }

    #[test]
    fn a_shake_is_many_quick_turns() {
        let shaken = |path: &[i32], step: u64| {
            let mut s = Shake::default();
            path.iter()
                .enumerate()
                .filter(|(i, x)| s.feed(**x, *i as u64 * step))
                .count()
        };
        let path = [0, 80, 0, 80, 0, 80, 0];
        assert_eq!(shaken(&path, 100), 1);
        // Slowly, it is moving about.
        assert_eq!(shaken(&path, 400), 0);
        // Once there and back is not a shake, nor is a trembling hand.
        assert_eq!(shaken(&[0, 300, 600, 300, 0], 50), 0);
        assert_eq!(shaken(&[0, 9, 0, 9, 0, 9, 0, 9], 20), 0);
    }

    #[test]
    fn quarters_tile_the_work_area() {
        let q = Zone::BottomRight.rect(WORK);
        assert_eq!((q.left, q.top), (3840, 688));
        assert_eq!((q.right, q.bottom), (5120, 1376));
        assert_eq!(Zone::TopLeft.rect(WORK).bottom, q.top);
        assert_eq!(Zone::Full.rect(WORK), WORK);
    }
}
