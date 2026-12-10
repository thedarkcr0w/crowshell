//! Dock geometry in DIPs, relative to the bar's top-left corner. Pure, so it is unit tested.
//!
//! ```text
//! | PAD | start | apps ... | GAP | sep | GAP | media | GAP | tray | GAP | status | GAP | hdr | GAP | date | GAP | clock | PAD |
//! ```
//!
//! When the apps do not fit, the trailing ones are not shown (no overflow menu yet).

use crow_render::Rect;

use crate::theme::{BAR_H, GAP, PAD_X, PAD_Y, TILE};

/// Space between app tiles.
pub const APP_GAP: f32 = 2.0;
const SEP_H: f32 = 22.0;
/// Width of the network part at the left of the quick-status card.
pub const NETWORK_W: f32 = 34.0;
/// Width of the background apps chevron.
pub const TRAY_W: f32 = 30.0;
/// Width of the HDR switch card.
pub const HDR_W: f32 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub start: Rect,
    /// Visible app tiles, in app order.
    pub apps: Vec<Rect>,
    pub sep: Rect,
    pub media: Rect,
    /// The chevron that opens the background (tray) apps panel.
    pub tray: Rect,
    /// CPU / RAM / GPU card; zero width when turned off.
    pub pc: Rect,
    /// The quick-status card; `network` is its left part, the rest is volume.
    pub volume: Rect,
    pub network: Rect,
    /// The HDR switch for this dock's monitor; zero width when the monitor has no HDR.
    pub hdr: Rect,
    /// Whether HDR is on; `None` when the switch is hidden.
    pub hdr_on: Option<bool>,
    pub date: Rect,
    pub clock: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Start,
    App(usize),
    Media,
    Tray,
    Pc,
    Network,
    Volume,
    Hdr,
    Date,
    Clock,
}

impl Layout {
    /// Lays out `apps` tiles and the cards in a bar at most `max_w` wide. `hdr` is the HDR
    /// state of the dock's monitor, `None` to leave the switch out.
    #[allow(clippy::too_many_arguments)] // one width per card, read in bar order
    pub fn new(
        apps: usize,
        pc_w: f32,
        media_w: f32,
        volume_w: f32,
        hdr: Option<bool>,
        date_w: f32,
        clock_w: f32,
        max_w: f32,
    ) -> Self {
        let start = Rect::new(PAD_X, PAD_Y, TILE, TILE);
        let first = start.right() + APP_GAP;
        let right = GAP
            + 1.0
            + GAP
            + if media_w > 0.0 { media_w + GAP } else { 0.0 }
            + TRAY_W
            + GAP
            + if pc_w > 0.0 { pc_w + GAP } else { 0.0 }
            + volume_w
            + GAP
            + if hdr.is_some() { HDR_W + GAP } else { 0.0 }
            + date_w
            + GAP
            + clock_w
            + PAD_X;
        let avail = (max_w - first - right).max(0.0);
        let fit = ((avail + APP_GAP) / (TILE + APP_GAP)).floor() as usize;
        let visible = apps.min(fit);
        let tiles: Vec<Rect> = (0..visible)
            .map(|i| Rect::new(first + i as f32 * (TILE + APP_GAP), PAD_Y, TILE, TILE))
            .collect();
        let end = tiles.last().map_or(start.right(), |r| r.right());
        let sep = Rect::new(end + GAP, (BAR_H - SEP_H) / 2.0, 1.0, SEP_H);
        let media = Rect::new(sep.right() + GAP, PAD_Y, media_w, TILE);
        let after_media = if media_w > 0.0 {
            media.right()
        } else {
            sep.right()
        };
        let tray = Rect::new(after_media + GAP, PAD_Y, TRAY_W, TILE);
        let pc = Rect::new(tray.right() + GAP, PAD_Y, pc_w, TILE);
        let after_pc = if pc_w > 0.0 { pc.right() } else { tray.right() };
        let volume = Rect::new(after_pc + GAP, PAD_Y, volume_w, TILE);
        let network = Rect::new(volume.x, volume.y, NETWORK_W.min(volume_w), TILE);
        let hdr_w = if hdr.is_some() { HDR_W } else { 0.0 };
        let hdr_rect = Rect::new(volume.right() + GAP, PAD_Y, hdr_w, TILE);
        let after_hdr = if hdr.is_some() {
            hdr_rect.right()
        } else {
            volume.right()
        };
        let date = Rect::new(after_hdr + GAP, PAD_Y, date_w, TILE);
        let clock = Rect::new(date.right() + GAP, PAD_Y, clock_w, TILE);
        Self {
            width: clock.right() + PAD_X,
            start,
            apps: tiles,
            sep,
            media,
            tray,
            pc,
            volume,
            network,
            hdr: hdr_rect,
            hdr_on: hdr,
            date,
            clock,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.start.contains(x, y) {
            return Some(Hit::Start);
        }
        if let Some(i) = self.apps.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::App(i));
        }
        if self.media.w > 0.0 && self.media.contains(x, y) {
            return Some(Hit::Media);
        }
        if self.tray.contains(x, y) {
            return Some(Hit::Tray);
        }
        if self.pc.w > 0.0 && self.pc.contains(x, y) {
            return Some(Hit::Pc);
        }
        if self.network.contains(x, y) {
            return Some(Hit::Network);
        }
        if self.volume.contains(x, y) {
            return Some(Hit::Volume);
        }
        if self.hdr.w > 0.0 && self.hdr.contains(x, y) {
            return Some(Hit::Hdr);
        }
        if self.date.contains(x, y) {
            return Some(Hit::Date);
        }
        self.clock.contains(x, y).then_some(Hit::Clock)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_apps_is_start_and_cards() {
        let l = Layout::new(0, 0.0, 190.0, 70.0, None, 120.0, 70.0, 2000.0);
        assert!(l.apps.is_empty());
        assert_eq!(l.sep.x, l.start.right() + GAP);
        assert_eq!(l.width, l.clock.right() + PAD_X);
    }

    #[test]
    fn apps_sit_between_start_and_separator() {
        let l = Layout::new(5, 0.0, 190.0, 70.0, None, 120.0, 70.0, 2000.0);
        assert_eq!(l.apps.len(), 5);
        // Start and the apps are one evenly spaced row.
        assert_eq!(l.apps[0].x - l.start.x, l.apps[1].x - l.apps[0].x);
        assert!(l.apps[4].right() < l.sep.x);
        assert_eq!(l.hit(l.apps[2].x + 1.0, 20.0), Some(Hit::App(2)));
        assert_eq!(l.hit(l.clock.x + 1.0, 20.0), Some(Hit::Clock));
        assert_eq!(l.hit(l.sep.x, 2.0), None);
    }

    #[test]
    fn too_many_apps_are_cut_to_fit() {
        let l = Layout::new(80, 0.0, 190.0, 70.0, None, 120.0, 70.0, 1000.0);
        assert!(l.apps.len() < 80);
        assert!(l.width <= 1000.0);
    }

    #[test]
    fn hdr_switch_sits_before_the_date_only_when_present() {
        let without = Layout::new(2, 0.0, 190.0, 70.0, None, 120.0, 70.0, 2000.0);
        assert_eq!(without.hdr.w, 0.0);
        assert_eq!(without.date.x, without.volume.right() + GAP);
        assert_eq!(without.hit(without.volume.right() + 1.0, 20.0), None);

        let with = Layout::new(2, 0.0, 190.0, 70.0, Some(true), 120.0, 70.0, 2000.0);
        assert_eq!(with.hdr_on, Some(true));
        assert_eq!(with.hdr.x, with.volume.right() + GAP);
        assert_eq!(with.date.x, with.hdr.right() + GAP);
        assert_eq!(with.width, without.width + HDR_W + GAP);
        assert_eq!(with.hit(with.hdr.x + 2.0, 20.0), Some(Hit::Hdr));
        assert_eq!(with.hit(with.date.x + 2.0, 20.0), Some(Hit::Date));
    }

    #[test]
    fn tiny_width_shows_no_apps() {
        let l = Layout::new(3, 0.0, 190.0, 70.0, None, 120.0, 70.0, 100.0);
        assert!(l.apps.is_empty());
    }
}
