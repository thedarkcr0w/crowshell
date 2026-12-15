//! What Settings > USB screens' editor does with the gadgets on a screen, without drawing
//! anything (pure, tested): where a gadget goes when it is dragged (snapped to the screen's
//! edges and middle and to the other gadgets), how large when its corner is dragged (as wide
//! as tall as it is), where a new one goes (a free spot), and what Undo goes back to.
//!
//! Places are parts of the screen ([`Place`]); what is close enough to snap to is said in
//! pixels of the preview, which the page turns into parts of the screen.

use crow_config::usbscreen::{LEAST_PART, MOST_GADGETS, Place, Screen};

/// A line a gadget snapped to, for the preview to show while it is dragged: along the
/// screen's width (`Across`: at that part of its height) or its height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Guide {
    /// A line from top to bottom at this part of the width.
    Down(f32),
    /// A line from left to right at this part of the height.
    Across(f32),
}

/// What a dragged gadget's box may snap to, along one side of the screen: where its start
/// may go, for each line, and the line itself.
fn candidates(size: f32, others: impl Iterator<Item = (f32, f32)>) -> Vec<(f32, f32)> {
    // (where its start goes, where the line is)
    let mut v = vec![(0.0, 0.0), (1.0 - size, 1.0), (0.5 - size / 2.0, 0.5)];
    for (start, len) in others {
        let end = start + len;
        let middle = start + len / 2.0;
        v.extend([
            (start, start),
            (end - size, end),
            (end, end),
            (start - size, start),
            (middle - size / 2.0, middle),
        ]);
    }
    v
}

/// The nearest within `near` of `at`.
fn nearest(at: f32, near: f32, list: &[(f32, f32)]) -> Option<(f32, f32)> {
    list.iter()
        .filter(|(to, _)| (to - at).abs() <= near)
        .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()))
        .copied()
}

/// Where a box dragged to `p` goes: snapped to the screen's edges and middle and to the other
/// boxes' edges and middles where one of them is within `near` (parts of the width and of the
/// height), kept within the screen; and the lines it snapped to.
pub fn snap(p: Place, others: &[Place], near: (f32, f32)) -> (Place, Vec<Guide>) {
    let xs = candidates(p.w, others.iter().map(|o| (o.x, o.w)));
    let ys = candidates(p.h, others.iter().map(|o| (o.y, o.h)));
    let mut out = p;
    let mut guides = Vec::new();
    if let Some((x, line)) = nearest(p.x, near.0, &xs) {
        out.x = x;
        guides.push(Guide::Down(line));
    }
    if let Some((y, line)) = nearest(p.y, near.1, &ys) {
        out.y = y;
        guides.push(Guide::Across(line));
    }
    out.x = out.x.clamp(0.0, (1.0 - out.w).max(0.0));
    out.y = out.y.clamp(0.0, (1.0 - out.h).max(0.0));
    (out, guides)
}

/// The box of a gadget whose bottom right corner is dragged to `(x, y)` (parts of the screen):
/// as wide for its height as it was (`p`), no smaller than [`LEAST_PART`], within the screen.
pub fn resize(p: Place, (x, y): (f32, f32)) -> Place {
    let ratio = p.h / p.w.max(1e-6);
    // As far as the pointer went, the larger way.
    let mut w = (x - p.x).max((y - p.y) / ratio.max(1e-6));
    // Within the screen, and not too small either way.
    w = w.min(1.0 - p.x).min((1.0 - p.y) / ratio.max(1e-6));
    w = w.max(LEAST_PART).max(LEAST_PART / ratio.max(1e-6));
    Place {
        w,
        h: w * ratio,
        ..p
    }
    .kept_in()
    .unwrap_or(p)
}

/// A box `by` times as large about its middle, as wide for its height, within the screen.
pub fn scaled(p: Place, by: f32) -> Place {
    let ratio = p.h / p.w.max(1e-6);
    let most = (1.0f32).min(1.0 / ratio.max(1e-6));
    let w = (p.w * by).clamp(LEAST_PART.max(LEAST_PART / ratio.max(1e-6)), most);
    let h = w * ratio;
    Place {
        x: p.x + (p.w - w) / 2.0,
        y: p.y + (p.h - h) / 2.0,
        w,
        h,
    }
    .kept_in()
    .unwrap_or(p)
}

fn overlap(a: &Place, b: &Place) -> bool {
    a.x < b.x + b.w - 1e-4
        && b.x < a.x + a.w - 1e-4
        && a.y < b.y + b.h - 1e-4
        && b.y < a.y + a.h - 1e-4
}

/// Where a new box of `(w, h)` goes: the first spot, from the top left, along each row, where
/// it covers none of the others; the middle when there is none.
pub fn free_spot((w, h): (f32, f32), others: &[Place]) -> Place {
    let (w, h) = (w.clamp(LEAST_PART, 1.0), h.clamp(LEAST_PART, 1.0));
    const STEPS: usize = 50;
    for row in 0..=STEPS {
        let y = (1.0 - h) * row as f32 / STEPS as f32;
        for col in 0..=STEPS {
            let x = (1.0 - w) * col as f32 / STEPS as f32;
            let p = Place { x, y, w, h };
            if !others.iter().any(|o| overlap(o, &p)) {
                return p;
            }
        }
    }
    Place {
        x: (1.0 - w) / 2.0,
        y: (1.0 - h) / 2.0,
        w,
        h,
    }
}

/// The size of a new gadget's box on a screen of `screen` pixels: as large as fits in a third
/// of its long side and most of its short one.
pub fn new_size(natural: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    let (nw, nh) = (natural.0.max(1.0), natural.1.max(1.0));
    let (sw, sh) = (screen.0.max(1.0), screen.1.max(1.0));
    let (room_w, room_h) = if sw >= sh {
        (sw / 3.0, sh * 0.8)
    } else {
        (sw * 0.8, sh / 3.0)
    };
    let k = (room_w / nw).min(room_h / nh);
    (nw * k / sw, nh * k / sh)
}

/// What the gadgets of a screen were, to go back to.
#[derive(Clone, PartialEq, Debug)]
pub struct Was {
    gadgets: Vec<String>,
    places: Vec<Place>,
}

/// The steps Undo goes back through.
#[derive(Default, Debug)]
pub struct Undo {
    steps: Vec<(String, Was)>,
}

/// How many steps are kept.
const STEPS: usize = 50;

impl Undo {
    /// Before a change of `cfg`'s gadgets.
    pub fn keep(&mut self, cfg: &Screen) {
        let was = Was {
            gadgets: cfg.gadgets.clone(),
            places: cfg.places.clone(),
        };
        // A change that changed nothing (a click on a gadget) is not a step.
        if self
            .steps
            .last()
            .is_some_and(|(s, w)| *s == cfg.serial && *w == was)
        {
            return;
        }
        self.steps.push((cfg.serial.clone(), was));
        if self.steps.len() > STEPS {
            self.steps.remove(0);
        }
    }

    /// Forgets the last step when it was kept for nothing.
    pub fn unless_changed(&mut self, cfg: &Screen) {
        if self.steps.last().is_some_and(|(s, w)| {
            *s == cfg.serial && w.gadgets == cfg.gadgets && w.places == cfg.places
        }) {
            self.steps.pop();
        }
    }

    pub fn can(&self, serial: &str) -> bool {
        self.steps.iter().any(|(s, _)| s == serial)
    }

    /// Puts `cfg`'s gadgets back as they were before the last change; whether there was one.
    pub fn back(&mut self, cfg: &mut Screen) -> bool {
        let Some(i) = self.steps.iter().rposition(|(s, _)| *s == cfg.serial) else {
            return false;
        };
        let (_, was) = self.steps.remove(i);
        cfg.gadgets = was.gadgets;
        cfg.places = was.places;
        true
    }
}

/// Adds a gadget to a screen: at the end of its list, and, when its gadgets are where the user
/// put them, at a free spot (`size` its box). Whether it was added (there is room for one).
pub fn add(cfg: &mut Screen, key: &str, size: (f32, f32), at: Option<(f32, f32)>) -> bool {
    if cfg.gadgets.len() >= MOST_GADGETS {
        return false;
    }
    let by_hand = cfg.placed_by_hand();
    cfg.gadgets.push(key.into());
    if by_hand {
        let p = match at {
            // Dropped there: its middle where it was let go of.
            Some((x, y)) => Place {
                x: x - size.0 / 2.0,
                y: y - size.1 / 2.0,
                w: size.0,
                h: size.1,
            }
            .kept_in()
            .unwrap_or_else(|| free_spot(size, &cfg.places)),
            None => free_spot(size, &cfg.places),
        };
        cfg.places.push(p);
    }
    true
}

/// Takes gadget `i` off a screen, and its place.
pub fn remove(cfg: &mut Screen, i: usize) {
    if i < cfg.gadgets.len() {
        cfg.gadgets.remove(i);
        if i < cfg.places.len() {
            cfg.places.remove(i);
        }
    }
}

/// Swaps gadgets `i` and `j` in the list (the automatic layout's order), with their places.
pub fn swap(cfg: &mut Screen, i: usize, j: usize) {
    let n = cfg.gadgets.len();
    if i < n && j < n {
        cfg.gadgets.swap(i, j);
        if cfg.places.len() == n {
            cfg.places.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32) -> Place {
        Place { x, y, w, h }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn boxes_snap_to_edges_middles_and_each_other() {
        let near = (0.01, 0.03);
        // Near the left edge and the top: on them.
        let (p, g) = snap(at(0.006, 0.02, 0.2, 0.5), &[], near);
        assert!(close(p.x, 0.0) && close(p.y, 0.0));
        assert_eq!(g, [Guide::Down(0.0), Guide::Across(0.0)]);
        // Near the middle: in it.
        let (p, g) = snap(at(0.405, 0.3, 0.2, 0.5), &[], near);
        assert!(close(p.x, 0.4) && g.contains(&Guide::Down(0.5)));
        // Beside another, and its top in line with the other's.
        let other = at(0.1, 0.2, 0.2, 0.6);
        let (p, g) = snap(at(0.305, 0.21, 0.1, 0.3), &[other], near);
        assert!(close(p.x, 0.3) && close(p.y, 0.2), "{p:?}");
        assert!(g.contains(&Guide::Down(0.3)) && g.contains(&Guide::Across(0.2)));
        // Far from everything: where it was let go of, kept within the screen.
        let (p, g) = snap(at(0.66, 0.4, 0.1, 0.2), &[other], near);
        assert!(close(p.x, 0.66) && g.iter().all(|g| !matches!(g, Guide::Down(_))));
        let (p, _) = snap(at(1.3, -0.5, 0.3, 0.3), &[], near);
        assert!(close(p.x, 0.7) && close(p.y, 0.0));
    }

    #[test]
    fn corners_keep_the_shape() {
        let p = at(0.1, 0.1, 0.2, 0.4);
        let r = resize(p, (0.5, 0.2));
        assert!(
            close(r.x, 0.1) && close(r.w, 0.4) && close(r.h, 0.8),
            "{r:?}"
        );
        // Not past the screen's bottom: as large as fits.
        let r = resize(p, (0.9, 0.9));
        assert!(r.y + r.h <= 1.0001 && close(r.h / r.w, 2.0), "{r:?}");
        // Not smaller than the least, either way.
        let r = resize(p, (0.0, 0.0));
        assert!(r.w >= LEAST_PART - 1e-6 && r.h >= LEAST_PART - 1e-6);
        // Size steps, about the middle.
        let s = scaled(p, 1.5);
        assert!(close(s.w, 0.3) && close(s.h, 0.6) && close(s.x, 0.05) && close(s.y, 0.0));
        let s = scaled(at(0.0, 0.0, 0.5, 1.0), 2.0);
        assert!(close(s.h, 1.0) && close(s.w, 0.5));
    }

    #[test]
    fn new_ones_go_where_there_is_room() {
        let taken = [at(0.0, 0.0, 0.3, 1.0), at(0.3, 0.0, 0.3, 0.5)];
        let p = free_spot((0.2, 0.5), &taken);
        assert!(taken.iter().all(|o| !overlap(o, &p)), "{p:?}");
        assert!(close(p.y, 0.0) && p.x >= 0.6 - 1e-4);
        // No room: the middle.
        let p = free_spot((0.5, 0.5), &[at(0.0, 0.0, 1.0, 1.0)]);
        assert!(close(p.x, 0.25) && close(p.y, 0.25));
        // As large as fits a third of a bar, most of its height.
        let (w, h) = new_size((200.0, 100.0), (1920.0, 462.0));
        assert!(close(h, 0.8) || close(w, 1.0 / 3.0));
        assert!(w <= 1.0 / 3.0 + 1e-4 && h <= 0.8 + 1e-4);
    }

    #[test]
    fn undo_goes_back_step_by_step() {
        let mut cfg = Screen::new("A");
        cfg.gadgets = vec!["cpu".into(), "gpu".into()];
        cfg.places = vec![at(0.0, 0.0, 0.5, 1.0), at(0.5, 0.0, 0.5, 1.0)];
        let mut u = Undo::default();
        assert!(!u.can("A"));
        u.keep(&cfg);
        cfg.places[0].x = 0.1;
        u.keep(&cfg);
        // A click that changed nothing is no step.
        u.keep(&cfg);
        u.unless_changed(&cfg);
        u.keep(&cfg);
        assert!(add(&mut cfg, "memory", (0.2, 0.5), None));
        assert_eq!(cfg.places.len(), 3);
        assert!(u.back(&mut cfg));
        assert_eq!(cfg.gadgets.len(), 2);
        assert!(close(cfg.places[0].x, 0.1));
        assert!(u.back(&mut cfg));
        assert!(close(cfg.places[0].x, 0.0));
        assert!(!u.back(&mut cfg));
        // Another screen's steps are its own.
        let mut other = Screen::new("B");
        u.keep(&cfg);
        assert!(!u.back(&mut other) && u.can("A"));
    }

    #[test]
    fn adding_removing_and_swapping_keep_places_with_their_gadgets() {
        let mut cfg = Screen::new("A");
        cfg.gadgets = vec!["cpu".into()];
        // Laid out by itself: only the list changes.
        assert!(add(&mut cfg, "gpu", (0.2, 0.5), None));
        assert!(cfg.places.is_empty() && cfg.gadgets.len() == 2);
        cfg.places = vec![at(0.0, 0.0, 0.3, 1.0), at(0.4, 0.0, 0.3, 1.0)];
        // Dropped onto the screen: its middle where it was let go of.
        assert!(add(&mut cfg, "memory", (0.2, 0.4), Some((0.9, 0.5))));
        assert!(close(cfg.places[2].x, 0.8) && close(cfg.places[2].y, 0.3));
        swap(&mut cfg, 0, 2);
        assert_eq!(cfg.gadgets[0], "memory");
        assert!(close(cfg.places[0].x, 0.8));
        remove(&mut cfg, 0);
        assert_eq!(cfg.gadgets, ["gpu", "cpu"]);
        assert!(cfg.placed_by_hand());
        remove(&mut cfg, 9);
        while cfg.gadgets.len() < MOST_GADGETS {
            assert!(add(&mut cfg, "clock", (0.1, 0.1), None));
        }
        assert!(!add(&mut cfg, "clock", (0.1, 0.1), None));
    }
}
