//! Where the dock is on the screen: which edge, floating or along all of it, how large; and
//! where what opens from it goes (toward the middle of the screen). Pure but for asking where
//! the displays are.

use crow_config::{DockAlign, DockSize, DockStyle, Edge, Settings};
use crow_render::Rect;
use crow_win32::appbar::Side;
use crow_win32::{PxRect, Win, dpi, monitor};

use crate::layout::{Room, UPRIGHT_W};
use crate::theme::{BAR_H, EDGE, SHADOW_X};

/// Between the bar and what opens from it, in DIPs.
pub const GAP: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Shape {
    pub edge: Edge,
    /// Along the whole edge, not floating.
    pub bar: bool,
    /// At the start (of a bar: its apps), not in the middle.
    pub start: bool,
    pub size: DockSize,
}

/// How far what opens stays off the display's edge, in pixels.
const AWAY: i32 = 6;

/// The dpi that something `w` x `h` DIPs large is drawn at to fit into so many pixels, at most
/// `dpi`. It never gets too small to read.
pub fn fitting(room: (i32, i32), dpi: u32, w: f32, h: f32) -> u32 {
    let k = |px: i32, dips: f32| {
        (px - 2 * AWAY) as f32 * dpi::BASE_DPI as f32 / (dips.max(1.0) * dpi as f32)
    };
    let k = k(room.0, w).min(k(room.1, h)).clamp(0.5, 1.0);
    (dpi as f32 * k).floor() as u32
}

/// A point beside the dock that something opens from, away from `edge`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    pub at: (i32, i32),
    pub edge: Edge,
}

impl Shape {
    pub fn of(s: &Settings) -> Self {
        Self {
            edge: s.dock_edge,
            bar: s.dock_style == DockStyle::Bar,
            start: s.dock_align == DockAlign::Start,
            size: s.dock_size,
        }
    }

    pub fn side(self) -> Side {
        match self.edge {
            Edge::Bottom => Side::Bottom,
            Edge::Top => Side::Top,
            Edge::Left => Side::Left,
            Edge::Right => Side::Right,
        }
    }

    pub fn upright(self) -> bool {
        self.edge.upright()
    }

    /// What the dock is drawn at on a display of `dpi`: larger for a larger dock.
    pub fn dpi(self, dpi: u32) -> u32 {
        (dpi as f32 * self.size.scale()).round() as u32
    }

    /// From one side of the bar to the other.
    pub fn thick(self) -> f32 {
        if self.upright() { UPRIGHT_W } else { BAR_H }
    }

    /// The bar's top left corner in its window.
    pub fn origin(self) -> (f32, f32) {
        match (self.bar, self.upright()) {
            (true, _) => (0.0, 0.0),
            (false, false) => (SHADOW_X, EDGE),
            (false, true) => (EDGE, SHADOW_X),
        }
    }

    /// What the dock takes off the screen's edge.
    pub fn band(self) -> f32 {
        self.thick() + if self.bar { 0.0 } else { 2.0 * EDGE }
    }

    /// The `px` pixels along the dock's edge of `area`.
    pub fn edge_of(self, area: PxRect, px: i32) -> PxRect {
        match self.edge {
            Edge::Bottom => PxRect {
                top: area.bottom - px,
                ..area
            },
            Edge::Top => PxRect {
                bottom: area.top + px,
                ..area
            },
            Edge::Left => PxRect {
                right: area.left + px,
                ..area
            },
            Edge::Right => PxRect {
                left: area.right - px,
                ..area
            },
        }
    }

    /// What of `area` the `px` pixels along the dock's edge leave.
    pub fn rest_of(self, area: PxRect, px: i32) -> PxRect {
        match self.edge {
            Edge::Bottom => PxRect {
                bottom: area.bottom - px,
                ..area
            },
            Edge::Top => PxRect {
                top: area.top + px,
                ..area
            },
            Edge::Left => PxRect {
                left: area.left + px,
                ..area
            },
            Edge::Right => PxRect {
                right: area.right - px,
                ..area
            },
        }
    }

    /// The room for the bar in `band`, at this dock's own dpi.
    pub fn room(self, band: PxRect, dpi: u32) -> Room {
        let px = if self.upright() {
            band.height()
        } else {
            band.width()
        };
        let room = dpi::to_dips(px, dpi);
        Room {
            len: if self.bar {
                room
            } else {
                room - 2.0 * SHADOW_X
            },
            upright: self.upright(),
            bar: self.bar,
            start: self.start,
            other: false,
        }
    }

    /// The dock's window in `band`, for a bar `len` long.
    pub fn window(self, band: PxRect, len: f32, dpi: u32) -> PxRect {
        if self.bar {
            return band;
        }
        let px = dpi::to_px(len + 2.0 * SHADOW_X, dpi);
        let from = |start: i32, room: i32| {
            if self.start {
                start
            } else {
                start + (room - px) / 2
            }
        };
        if self.upright() {
            let top = from(band.top, band.height());
            PxRect {
                top,
                bottom: top + px,
                ..band
            }
        } else {
            let left = from(band.left, band.width());
            PxRect {
                left,
                right: left + px,
                ..band
            }
        }
    }

    /// Where a part of the bar (in its DIPs) is on the screen, for a dock whose window is at
    /// `window`.
    pub fn on_screen(self, window: PxRect, part: Rect, dpi: u32) -> PxRect {
        let (ox, oy) = self.origin();
        let px = |v: f32| dpi::to_px(v, dpi);
        PxRect {
            left: window.left + px(ox + part.x),
            top: window.top + px(oy + part.y),
            right: window.left + px(ox + part.right()),
            bottom: window.top + px(oy + part.bottom()),
        }
    }

    /// Where what belongs to a part of the bar opens.
    pub fn spot(self, window: PxRect, part: Rect, dpi: u32) -> Spot {
        let p = self.on_screen(window, part, dpi);
        let (ox, oy) = self.origin();
        let px = |v: f32| dpi::to_px(v, dpi);
        let middle = ((p.left + p.right) / 2, (p.top + p.bottom) / 2);
        let at = match self.edge {
            Edge::Bottom => (middle.0, window.top + px(oy - GAP)),
            Edge::Top => (middle.0, window.top + px(oy + self.thick() + GAP)),
            Edge::Left => (window.left + px(ox + self.thick() + GAP), middle.1),
            Edge::Right => (window.left + px(ox - GAP), middle.1),
        };
        Spot {
            at,
            edge: self.edge,
        }
    }
}

impl Spot {
    /// The rectangle of a window `w` x `h` pixels, of which `margin` on every side is only
    /// its shadow, that opens here. It stays on the display.
    pub fn window(self, w: i32, h: i32, margin: i32) -> PxRect {
        let work = monitor::containing(self.at.0, self.at.1).map(|m| m.work);
        self.window_in(w, h, margin, work)
    }

    /// What a panel of `w` x `h` DIPs that opens here is drawn at: the dpi of the display it
    /// opens on, or less where it has no room there.
    pub fn fit(self, win: Win, w: f32, h: f32) -> u32 {
        let (x, y) = self.at;
        let d = match monitor::containing(x, y) {
            Some(m) => self.dpi_in(m.work, monitor::dpi_at(x, y), w, h),
            None => return win.dpi(),
        };
        win.draw_at(d);
        d
    }

    fn dpi_in(self, work: PxRect, dpi: u32, w: f32, h: f32) -> u32 {
        let (x, y) = self.at;
        let (across, along) = match self.edge {
            Edge::Bottom => (work.width(), y - work.top),
            Edge::Top => (work.width(), work.bottom - y),
            Edge::Left => (work.right - x, work.height()),
            Edge::Right => (x - work.left, work.height()),
        };
        fitting((across, along), dpi, w, h)
    }

    fn window_in(self, w: i32, h: i32, margin: i32, work: Option<PxRect>) -> PxRect {
        let (x, y) = self.at;
        let (mut left, mut top) = match self.edge {
            Edge::Bottom => (x - w / 2, y + margin - h),
            Edge::Top => (x - w / 2, y - margin),
            Edge::Left => (x - margin, y - h / 2),
            Edge::Right => (x + margin - w, y - h / 2),
        };
        if let Some(a) = work {
            // Off the display's edge, as far as what opens is smaller than it.
            let keep = |at: i32, len: i32, from: i32, to: i32| {
                let (lo, hi) = (from + AWAY - margin, to - AWAY + margin - len);
                if lo <= hi { at.clamp(lo, hi) } else { at }
            };
            if self.edge.upright() {
                top = keep(top, h, a.top, a.bottom);
            } else {
                left = keep(left, w, a.left, a.right);
            }
        }
        PxRect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: PxRect = PxRect {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };

    #[test]
    fn what_opens_gets_smaller_on_a_small_display() {
        let work = |w, h| PxRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let spot = |x, y, edge| Spot { at: (x, y), edge };
        // Room enough.
        let s = spot(1280, 1360, Edge::Bottom);
        assert_eq!(s.dpi_in(work(2560, 1440), 96, 460.0, 700.0), 96);
        assert_eq!(s.dpi_in(work(2560, 1440), 144, 460.0, 700.0), 144);
        // 1280x720 at 125 %: 640 pixels above the dock, for something of 700 DIPs.
        let s = spot(640, 640, Edge::Bottom);
        let d = s.dpi_in(work(1280, 720), 120, 460.0, 700.0);
        assert!(dpi::to_px(700.0, d) <= 640 - 2 * AWAY && d > 80, "{d}");
        // Beside a dock on the left, the display's height counts.
        let s = spot(90, 300, Edge::Left);
        let d = s.dpi_in(work(1366, 768), 96, 460.0, 900.0);
        assert!(dpi::to_px(900.0, d) <= 768 - 2 * AWAY, "{d}");
        // It stays readable.
        assert_eq!(fitting((100, 100), 96, 460.0, 900.0), 48);
        assert_eq!(fitting((-5, 100), 96, 460.0, 0.0), 48);
    }

    fn shape(edge: Edge, bar: bool) -> Shape {
        Shape {
            edge,
            bar,
            ..Default::default()
        }
    }

    #[test]
    fn the_band_and_the_rest_are_the_screen() {
        for edge in Edge::ALL {
            let s = shape(*edge, false);
            let (band, rest) = (s.edge_of(SCREEN, 64), s.rest_of(SCREEN, 64));
            let area = |r: PxRect| r.width() * r.height();
            assert_eq!(area(band) + area(rest), area(SCREEN), "{edge:?}");
        }
    }

    #[test]
    fn a_floating_dock_is_in_the_middle_and_a_bar_is_all_of_it() {
        let s = shape(Edge::Bottom, false);
        let band = s.edge_of(SCREEN, 64);
        let w = s.window(band, 800.0, 96);
        assert_eq!((w.left + w.right) / 2, 1280);
        assert_eq!((w.top, w.bottom), (1376, 1440));
        assert_eq!(s.room(band, 96).len, 2560.0 - 2.0 * SHADOW_X);
        let s = shape(Edge::Left, true);
        let band = s.edge_of(SCREEN, 70);
        assert_eq!(s.window(band, 800.0, 96), band);
        assert_eq!(s.room(band, 96).len, 1440.0);
    }

    #[test]
    fn things_open_toward_the_middle() {
        for edge in Edge::ALL {
            let s = shape(*edge, false);
            let d = 96;
            let band = s.edge_of(SCREEN, s.band() as i32);
            let window = s.window(band, 800.0, d);
            let spot = s.spot(window, Rect::new(5.0, 5.0, 38.0, 38.0), d);
            let r = spot.window_in(300, 200, 20, Some(s.rest_of(SCREEN, s.band() as i32)));
            // The shadow may lie over the dock; what it is of does not, and is on the screen.
            let panel = PxRect {
                left: r.left + 20,
                top: r.top + 20,
                right: r.right - 20,
                bottom: r.bottom - 20,
            };
            let apart = panel.bottom <= band.top + EDGE as i32
                || panel.top >= band.bottom - EDGE as i32
                || panel.left >= band.right - EDGE as i32
                || panel.right <= band.left + EDGE as i32;
            assert!(apart, "{edge:?} {panel:?} {band:?}");
            assert!(panel.left >= 0 && panel.right <= 2560, "{edge:?}");
            assert!(panel.top >= 0 && panel.bottom <= 1440, "{edge:?}");
        }
    }

    #[test]
    fn what_opens_at_a_corner_stays_on_the_screen() {
        let spot = Spot {
            at: (30, 1370),
            edge: Edge::Bottom,
        };
        let r = spot.window_in(400, 300, 20, Some(SCREEN));
        assert_eq!(r.left + 20, 6);
        assert_eq!(r.bottom, 1390);
    }
}
