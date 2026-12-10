//! The keyboard in windows that only know what is at a point: Tab goes through what can be
//! clicked, as it was drawn. [`find`] looks for it, [`next`] and [`toward`] say which one
//! comes next.

use crow_render::{Canvas, Rect};
use crow_theme::TEXT;

/// How close together points are looked at: less than the smallest thing to click.
const STEP: f32 = 8.0;

/// What can be clicked in `view` and where it is, from the top and the left.
pub fn find<T: Copy + PartialEq>(
    view: Rect,
    hit: impl Fn(f32, f32) -> Option<T>,
) -> Vec<(T, Rect)> {
    let mut found: Vec<(T, Rect)> = Vec::new();
    let mut y = view.y + STEP / 2.0;
    while y < view.bottom() {
        let mut x = view.x + STEP / 2.0;
        while x < view.right() {
            if let Some(t) = hit(x, y)
                && !found.iter().any(|f| f.0 == t)
            {
                let same = |x: f32, y: f32| {
                    let inside = x < view.right() && y < view.bottom();
                    x >= view.x && y >= view.y && inside && hit(x, y) == Some(t)
                };
                let left = edge(x, -1.0, |x| same(x, y));
                let right = edge(x, 1.0, |x| same(x, y));
                let mid = (left + right) / 2.0;
                let mid = if same(mid, y) { mid } else { x };
                let top = edge(y, -1.0, |y| same(mid, y));
                let bottom = edge(y, 1.0, |y| same(mid, y));
                found.push((t, Rect::new(left, top, right - left, bottom - top)));
            }
            x += STEP;
        }
        y += STEP;
    }
    found
}

/// How far `same` goes on from `at` in a direction, to half a DIP.
fn edge(at: f32, way: f32, same: impl Fn(f32) -> bool) -> f32 {
    let mut inside = at;
    while same(inside + way * STEP) {
        inside += way * STEP;
    }
    let mut outside = inside + way * STEP;
    while (outside - inside).abs() > 0.5 {
        let mid = (inside + outside) / 2.0;
        match same(mid) {
            true => inside = mid,
            false => outside = mid,
        }
    }
    inside.round()
}

/// The one Tab (or Shift+Tab) goes to from `now`, or from where it was if it is gone; `None`
/// past the last one.
pub fn next<T: Copy + PartialEq>(
    stops: &[(T, Rect)],
    now: Option<(T, Rect)>,
    back: bool,
) -> Option<(T, Rect)> {
    let Some((what, at)) = now else {
        return match back {
            true => stops.last().copied(),
            false => stops.first().copied(),
        };
    };
    if let Some(i) = stops.iter().position(|s| s.0 == what) {
        let i = if back { i.checked_sub(1)? } else { i + 1 };
        return stops.get(i).copied();
    }
    let after = |r: &Rect| match (r.y - at.y).abs() < 1.0 {
        true => r.x >= at.x, // in the same row
        false => r.y > at.y,
    };
    match back {
        true => stops.iter().rev().find(|s| !after(&s.1)).copied(),
        false => stops.iter().find(|s| after(&s.1)).copied(),
    }
}

/// The nearest one above or below.
pub fn toward<T: Copy + PartialEq>(
    stops: &[(T, Rect)],
    now: (T, Rect),
    up: bool,
) -> Option<(T, Rect)> {
    let at = stops.iter().find(|s| s.0 == now.0).map_or(now.1, |s| s.1);
    let gap = |r: &Rect| match up {
        true => at.y - r.bottom(),
        false => r.y - at.bottom(),
    };
    let side = |r: &Rect| (r.x + r.w / 2.0 - at.x - at.w / 2.0).abs();
    let far = |r: &Rect| gap(r).max(0.0) + side(r) / 4.0;
    let there = stops.iter().filter(|s| s.0 != now.0 && gap(&s.1) > -4.0);
    there
        .min_by(|a, b| far(&a.1).total_cmp(&far(&b.1)))
        .copied()
}

/// How far a page scrolled by `scroll` is scrolled for `at` (where it is now) to be seen whole
/// in `view`.
pub fn scrolled(scroll: f32, at: Rect, view: Rect) -> f32 {
    const ROOM: f32 = 12.0;
    let least = scroll + (at.bottom() + ROOM - view.bottom());
    let most = scroll + (at.y - ROOM - view.y);
    scroll.max(least).min(most.max(0.0)).max(0.0)
}

/// The frame around what Enter would click.
pub fn draw(c: &mut Canvas<'_>, at: Rect) {
    let r = at.inset(-2.0, -2.0);
    c.stroke_round_rect(r, 9.0_f32.min(r.h / 2.0), TEXT, 2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rect = Rect::new(100.0, 50.0, 400.0, 300.0);

    fn three() -> [(u8, Rect); 3] {
        [
            (1, Rect::new(120.0, 60.0, 80.0, 32.0)),
            (2, Rect::new(300.0, 60.0, 100.0, 32.0)),
            (3, Rect::new(120.0, 200.0, 280.0, 64.0)),
        ]
    }

    #[test]
    fn finds_what_is_drawn() {
        let at = |x: f32, y: f32| {
            let i = three().into_iter().find(|(_, r)| r.contains(x, y));
            i.map(|i| i.0)
        };
        let found = find(VIEW, at);
        assert_eq!(found.len(), 3);
        for (f, t) in found.iter().zip(three()) {
            assert_eq!(f.0, t.0);
            let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
            let (a, b) = (f.1, t.1);
            assert!(near(a.x, b.x) && near(a.y, b.y), "{a:?} {b:?}");
            assert!(near(a.w, b.w) && near(a.h, b.h), "{a:?} {b:?}");
        }
        assert!(find(VIEW, |_, _| None::<u8>).is_empty());
        // All of it one thing: no further than the view.
        let all = find(VIEW, |_, _| Some(7));
        assert_eq!(all.len(), 1);
        assert!(all[0].1.w <= VIEW.w && all[0].1.w > VIEW.w - 4.0);
    }

    #[test]
    fn tab_goes_through() {
        let s = three();
        let what = |s: Option<(u8, Rect)>| s.map(|s| s.0);
        assert_eq!(what(next(&s, None, false)), Some(1));
        assert_eq!(what(next(&s, None, true)), Some(3));
        assert_eq!(what(next(&s, Some(s[0]), false)), Some(2));
        assert_eq!(what(next(&s, Some(s[2]), false)), None);
        assert_eq!(what(next(&s, Some(s[0]), true)), None);
        // What it was at is gone.
        let gone = (9, Rect::new(250.0, 60.0, 10.0, 32.0));
        assert_eq!(what(next(&s, Some(gone), false)), Some(2));
        assert_eq!(what(next(&s, Some(gone), true)), Some(1));
        assert_eq!(what(next::<u8>(&[], None, false)), None);
    }

    #[test]
    fn arrows_go_up_and_down() {
        let s = three();
        assert_eq!(toward(&s, s[0], false).map(|s| s.0), Some(3));
        assert_eq!(toward(&s, s[2], true).map(|s| s.0), Some(2));
        assert_eq!(toward(&s, s[0], true), None);
    }

    #[test]
    fn scrolls_to_it() {
        let at = |y: f32| Rect::new(120.0, y, 80.0, 32.0);
        assert_eq!(scrolled(40.0, at(100.0), VIEW), 40.0);
        assert_eq!(scrolled(40.0, at(340.0), VIEW), 74.0);
        assert_eq!(scrolled(40.0, at(40.0), VIEW), 18.0);
        assert_eq!(scrolled(0.0, at(50.0), VIEW), 0.0);
        // Higher than the view: its top.
        let tall = Rect::new(120.0, 100.0, 80.0, 900.0);
        assert_eq!(scrolled(0.0, tall, VIEW), 38.0);
    }
}
