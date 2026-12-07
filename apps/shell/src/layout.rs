//! Dock geometry, in DIPs. Pure functions so the layout can be unit tested.
//!
//! ```text
//! | PAD | item | GAP | item | ... | SEP | clock | PAD |
//! ```
//!
//! Items share the space between `ITEM_MIN` (icon only) and `ITEM_MAX` (icon and title).
//! When even `ITEM_MIN` does not fit, the trailing items are not shown (no overflow menu yet).

use crow_render::Rect;

pub const DOCK_H: f32 = 52.0;
/// Space between the dock and the edges of its reserved band.
pub const EDGE_GAP: f32 = 6.0;
pub const PAD: f32 = 6.0;
pub const ITEM_H: f32 = 40.0;
pub const ITEM_GAP: f32 = 4.0;
pub const ITEM_MIN: f32 = 44.0;
pub const ITEM_MAX: f32 = 176.0;
/// Items narrower than this show the icon only.
pub const LABEL_MIN: f32 = 100.0;
pub const ICON: f32 = 24.0;
pub const SEP_W: f32 = 13.0;
pub const CLOCK_W: f32 = 88.0;

/// Thickness of the band reserved at the screen edge.
pub const BAND_H: f32 = DOCK_H + 2.0 * EDGE_GAP;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    /// Total dock width.
    pub width: f32,
    /// Number of items that fit.
    pub visible: usize,
    pub item_w: f32,
    pub labels: bool,
}

impl Layout {
    /// Lays out `n` items in a dock at most `max_w` wide.
    pub fn new(n: usize, max_w: f32) -> Self {
        let sep = if n > 0 { SEP_W } else { 0.0 };
        let fixed = 2.0 * PAD + sep + CLOCK_W;
        let avail = (max_w - fixed).max(0.0);
        let fit = ((avail + ITEM_GAP) / (ITEM_MIN + ITEM_GAP)).floor() as usize;
        let visible = n.min(fit);
        let item_w = if visible == 0 {
            0.0
        } else {
            ((avail + ITEM_GAP) / visible as f32 - ITEM_GAP).clamp(ITEM_MIN, ITEM_MAX)
        };
        let items_w = if visible == 0 {
            0.0
        } else {
            visible as f32 * item_w + (visible - 1) as f32 * ITEM_GAP
        };
        let sep = if visible > 0 { SEP_W } else { 0.0 };
        Self {
            width: (2.0 * PAD + items_w + sep + CLOCK_W).min(max_w.max(0.0)),
            visible,
            item_w,
            labels: item_w >= LABEL_MIN,
        }
    }

    pub fn item(&self, i: usize) -> Rect {
        Rect::new(
            PAD + i as f32 * (self.item_w + ITEM_GAP),
            (DOCK_H - ITEM_H) / 2.0,
            self.item_w,
            ITEM_H,
        )
    }

    /// The separator line between the items and the clock, if there are items.
    pub fn separator(&self) -> Option<Rect> {
        (self.visible > 0).then(|| {
            let x = self.width - PAD - CLOCK_W - SEP_W / 2.0;
            Rect::new(x.round(), 14.0, 1.0, DOCK_H - 28.0)
        })
    }

    pub fn clock(&self) -> Rect {
        Rect::new(
            self.width - PAD - CLOCK_W,
            (DOCK_H - ITEM_H) / 2.0,
            CLOCK_W,
            ITEM_H,
        )
    }

    /// Where the icon goes inside an item.
    pub fn icon(&self, item: Rect) -> Rect {
        let x = if self.labels {
            item.x + 10.0
        } else {
            item.x + (item.w - ICON) / 2.0
        };
        Rect::new(x, item.y + (item.h - ICON) / 2.0, ICON, ICON)
    }

    /// Where the title goes inside an item, if labels are shown.
    pub fn label(&self, item: Rect) -> Option<Rect> {
        self.labels.then(|| {
            let x = item.x + 10.0 + ICON + 8.0;
            Rect::new(x, item.y, (item.x + item.w - 10.0 - x).max(0.0), item.h)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_dock_is_just_the_clock() {
        let l = Layout::new(0, 1900.0);
        assert_eq!(l.visible, 0);
        assert_eq!(l.width, 2.0 * PAD + CLOCK_W);
        assert!(l.separator().is_none());
    }

    #[test]
    fn few_windows_get_full_labels() {
        let l = Layout::new(3, 1900.0);
        assert_eq!(l.visible, 3);
        assert_eq!(l.item_w, ITEM_MAX);
        assert!(l.labels);
        let end = l.item(2).x + l.item_w;
        assert!(end <= l.clock().x - SEP_W + 0.01);
    }

    #[test]
    fn many_windows_shrink_to_icons_then_clip() {
        let l = Layout::new(30, 1000.0);
        assert!(!l.labels);
        assert!((ITEM_MIN..LABEL_MIN).contains(&l.item_w));
        assert!(l.visible < 30);
        assert!(l.width <= 1000.0);
        let last = l.item(l.visible - 1);
        assert!(last.x + last.w <= l.clock().x);
    }

    #[test]
    fn tiny_monitor_does_not_go_negative() {
        let l = Layout::new(5, 50.0);
        assert_eq!(l.visible, 0);
        assert!(l.width <= 50.0);
    }
}
