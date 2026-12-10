//! Snapping a window by dragging it to an edge of the screen, with a preview of where it will
//! go. Explorer does this while it runs; the dock uses this only without it. A short timer
//! follows the pointer from the start of a drag (`EVENT_SYSTEM_MOVESIZESTART`) to its end, and
//! only then. Shaking the window (Aero Shake) is noticed with the same timer. As options, the
//! layouts come down at the display's top ([`crate::snap_layouts::Bar`]), and with Shift the
//! window goes into a place the user drew.
//! <https://learn.microsoft.com/en-us/windows/win32/winauto/event-constants>

use std::time::Instant;

use crow_config::zones::Zones;
use crow_render::{LayeredSurface, Rect, Renderer};
use crow_theme::ACCENT;
use crow_win32::msg::{VK_SHIFT, key_held};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
    monitor,
};

use crate::arrange::Part;
use crate::snap_layouts::Bar;
use crate::{snap, theme};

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
    /// A part of a layout, or a place of the user's.
    Exact(PxRect),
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
            Zone::Exact(r) => r,
        }
    }
}

/// What dragging a window can do with it, by the settings.
#[derive(Clone, Copy, Default)]
pub struct Ways {
    /// The edges of the screen.
    pub edges: bool,
    /// The layouts at the top.
    pub bar: bool,
    /// The user's places, with Shift.
    pub zones: bool,
}

/// The places the user drew on a display.
struct Drawn {
    display: PxRect,
    work: PxRect,
    places: Vec<PxRect>,
}

/// The places of every display that has some.
fn drawn() -> Vec<Drawn> {
    let zones = Zones::load();
    if zones.is_empty() {
        return Vec::new();
    }
    let all = monitor::named().into_iter().map(|m| Drawn {
        display: m.rects.monitor,
        work: m.rects.work,
        places: zones
            .of(&m.name)
            .iter()
            .map(|p| Part::from(*p).of(m.rects.work))
            .collect(),
    });
    all.filter(|d| !d.places.is_empty()).collect()
}

/// The place under the pointer; of several the smallest.
fn place_at(places: &[PxRect], (x, y): (i32, i32)) -> Option<PxRect> {
    let under = places
        .iter()
        .filter(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
    under
        .min_by_key(|r| i64::from(r.width()) * i64::from(r.height()))
        .copied()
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
    since: Instant,
    ways: Ways,
    drawn: Vec<Drawn>,
    bar: Option<Bar>,
    /// Its visible frame when the drag began.
    frame: Option<PxRect>,
    /// Where it was before, not maximized.
    before: Option<PxRect>,
    /// It can be put into a part of the screen, and all over it.
    fits: (bool, bool),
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
    pub fn begin(hwnd: Hwnd, ways: Ways) -> Self {
        Self {
            size: (!hwnd.is_maximized())
                .then(|| hwnd.rect().map(|r| (r.width(), r.height())))
                .flatten(),
            hwnd,
            zone: None,
            preview: None,
            shake: Default::default(),
            since: Instant::now(),
            ways,
            drawn: if ways.zones { drawn() } else { Vec::new() },
            bar: None,
            frame: (!hwnd.is_maximized())
                .then(|| crow_win32::dwm::frame_bounds(hwnd))
                .flatten(),
            before: match hwnd.is_maximized() {
                true => hwnd.restored_rect().map(|r| r.0),
                false => hwnd.rect(),
            },
            fits: (hwnd.can_resize(), hwnd.can_maximize()),
        }
    }

    /// Where the window was before the drag.
    pub fn before(&self) -> Option<PxRect> {
        self.before
    }

    /// The visible frame it had before it was moved; `None` when it was resized, or maximized.
    pub fn moved_from(&self) -> Option<PxRect> {
        self.frame.filter(|_| !self.resized())
    }

    /// The visible frame it had before it was resized; `None` when it was moved.
    pub fn resized_from(&self) -> Option<PxRect> {
        self.frame.filter(|_| self.resized())
    }

    /// Where the window would go from here.
    fn zone_at(&mut self, at: (i32, i32)) -> Option<(Zone, PxRect)> {
        let (part, whole) = self.fits;
        let m = monitor::containing(at.0, at.1)?;
        if key_held(VK_SHIFT)
            && part
            && let Some(d) = self.drawn.iter().find(|d| d.display == m.monitor)
        {
            self.bar = None;
            return Some((Zone::Exact(place_at(&d.places, at)?), d.work));
        }
        if self.ways.bar && part {
            let near = Bar::near(at, m);
            match &mut self.bar {
                Some(b) if !near || b.display() != m.monitor => self.bar = None,
                None if near => self.bar = Bar::new(m).ok(),
                _ => {}
            }
            if let Some(r) = self.bar.as_mut().and_then(|b| b.follow(at)) {
                return Some((Zone::Exact(r), m.work));
            }
        }
        let zone = self.ways.edges.then(|| Zone::at(at, m.monitor)).flatten()?;
        let fits = if zone == Zone::Full { whole } else { part };
        fits.then_some((zone, m.work))
    }

    /// The places to show while Shift is held.
    fn places(&self, at: Option<(i32, i32)>) -> Option<&Drawn> {
        let (x, y) = at.filter(|_| !self.drawn.is_empty() && key_held(VK_SHIFT))?;
        let d = monitor::containing(x, y)?.monitor;
        self.drawn.iter().find(|z| z.display == d)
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
        let zone = at.and_then(|at| self.zone_at(at));
        let places = self.places(at).map(|d| (d.work, d.places.clone()));
        let all = places.is_some();
        if zone == self.zone && all == self.preview.as_ref().is_some_and(|p| p.all) {
            return shaken;
        }
        self.zone = zone;
        let here = zone.map(|(z, work)| z.rect(work));
        if self.preview.is_none() && (all || here.is_some()) {
            self.preview = Preview::new().ok();
        }
        match (here, places, &mut self.preview) {
            (here, Some((work, places)), Some(p)) => p.show_all(work, &places, here),
            (Some(r), _, Some(p)) => {
                p.show(r);
                if let Some(b) = &self.bar {
                    b.raise();
                }
            }
            _ => {
                if let Some(p) = &mut self.preview {
                    p.all = false;
                    p.window.win().set_visible(false);
                }
            }
        }
        shaken
    }

    /// The drag ended: where the window goes, the display's work area, and the other parts
    /// of the layout.
    pub fn end(mut self) -> Option<(Hwnd, Zone, PxRect, Vec<PxRect>)> {
        self.follow();
        let (zone, work) = self.zone?;
        let rest = self.bar.as_ref().map(Bar::rest).unwrap_or_default();
        Some((self.hwnd, zone, work, rest))
    }
}

/// The translucent card over the place.
struct Preview {
    window: Window,
    _class: WindowClass,
    renderer: Renderer,
    surface: LayeredSurface,
    /// It shows all places of the user's.
    all: bool,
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
            all: false,
        })
    }

    /// The user's places on a display, and the one the window would go to.
    fn show_all(&mut self, work: PxRect, places: &[PxRect], here: Option<PxRect>) {
        self.all = true;
        let d = self.window.win().dpi();
        let dip = |px: i32| dpi::to_dips(px, d);
        let rects: Vec<(Rect, bool)> = places
            .iter()
            .map(|r| {
                let (x, y) = (dip(r.left - work.left), dip(r.top - work.top));
                let card = Rect::new(x, y, dip(r.width()), dip(r.height()));
                (card.inset(6.0, 6.0), here == Some(*r))
            })
            .collect();
        let r = self.surface.draw(&self.renderer, work, d, |c| {
            for (card, on) in &rects {
                let (fill, edge) = match on {
                    true => (ACCENT.with_alpha(0.3), ACCENT.with_alpha(0.85)),
                    false => (theme::MENU.with_alpha(0.35), theme::TEXT.with_alpha(0.3)),
                };
                c.fill_round_rect(*card, 12.0, fill);
                c.stroke_round_rect(card.inset(1.0, 1.0), 11.0, edge, 2.0);
            }
        });
        match r {
            Ok(_) => self.window.win().set_visible(true),
            Err(e) => eprintln!("snap preview: {e}"),
        }
    }

    fn show(&mut self, at: PxRect) {
        self.all = false;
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
    fn the_smallest_place_under_the_pointer() {
        let (all, half) = (WORK, Zone::Left.rect(WORK));
        assert_eq!(place_at(&[all, half], (2600, 10)), Some(half));
        assert_eq!(place_at(&[all, half], (5000, 10)), Some(all));
        assert_eq!(place_at(&[half], (5000, 10)), None);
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
