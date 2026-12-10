//! The bar along the list: where one is in it, and to get somewhere else with the mouse.

use crow_render::{Canvas, Color, Rect};
use crow_win32::Win;

use crate::{App, Hit, Model};

/// Where the bar is taken with the mouse: so wide, right of the list.
const WIDE: f32 = 12.0;

impl Model {
    /// The bar's place, and the part of it that moves. `None` when everything is in sight.
    pub(crate) fn scrollbar(&self, size: (f32, f32)) -> Option<(Rect, Rect)> {
        let most = self.max_scroll(size);
        if self.desktop || self.analysis.is_some() || self.error.is_some() || most < 1.0 {
            return None;
        }
        let t = self.table(size);
        if t.h < 60.0 {
            return None;
        }
        let track = Rect::new(t.right() + 2.0, t.y, WIDE, t.h);
        let h = (t.h * t.h / (t.h + most)).max(36.0);
        let y = t.y + (t.h - h) * (self.scroll / most).clamp(0.0, 1.0);
        Some((track, Rect::new(track.x, y, WIDE, h)))
    }

    pub(crate) fn on_scrollbar(&self, size: (f32, f32), x: f32, y: f32) -> bool {
        self.scrollbar(size).is_some_and(|b| b.0.contains(x, y))
    }

    /// The moving part goes where its top is at `y`.
    fn scroll_bar_to(&mut self, size: (f32, f32), y: f32) {
        if let Some((track, thumb)) = self.scrollbar(size) {
            let room = (track.h - thumb.h).max(1.0);
            let most = self.max_scroll(size);
            self.scroll = ((y - track.y) / room * most).clamp(0.0, most);
        }
    }

    pub(crate) fn draw_scrollbar(&self, c: &mut Canvas<'_>, size: (f32, f32), held: bool) {
        let Some((_, t)) = self.scrollbar(size) else {
            return;
        };
        let wide = held || self.hover == Some(Hit::Scroll);
        let (w, a) = if wide { (8.0, 0.38) } else { (4.0, 0.24) };
        let r = Rect::new(t.right() - 2.0 - w, t.y + 2.0, w, t.h - 4.0);
        c.fill_round_rect(r, w / 2.0, Color::rgba(255, 255, 255, a));
    }
}

impl App {
    /// The button went down on the bar.
    pub(crate) fn press_bar(&mut self, win: Win, y: f32) {
        let size = Self::size(win);
        let m = &mut self.model;
        let Some((_, thumb)) = m.scrollbar(size) else {
            return;
        };
        if (thumb.y..thumb.bottom()).contains(&y) {
            m.bar_held = Some(y - thumb.y);
            win.set_capture();
        } else {
            let page = m.table(size).h * 0.9;
            let by = if y < thumb.y { -page } else { page };
            m.scroll = (m.scroll + by).clamp(0.0, m.max_scroll(size));
        }
        win.invalidate();
    }

    /// The mouse moves with it.
    pub(crate) fn drag_bar(&mut self, win: Win, y: f32) {
        if let Some(from) = self.model.bar_held {
            self.model.scroll_bar_to(Self::size(win), y - from);
            win.invalidate();
        }
    }

    /// Whether it was held.
    pub(crate) fn release_bar(&mut self, win: Win) -> bool {
        let held = self.model.bar_held.take().is_some();
        if held {
            win.release_capture();
            win.invalidate();
        }
        held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Entry;

    #[test]
    fn the_bar_leads_through_the_whole_list() {
        const SIZE: (f32, f32) = (1120.0, 700.0);
        let mut m = Model::empty().unwrap();
        m.options = Default::default();
        m.mode = crate::ViewMode::Details;
        m.cwd = "Z:\\x".into();
        let many = |n: usize| -> Vec<Entry> {
            let one = |i: usize| Entry {
                name: i.to_string(),
                path: format!("Z:\\x\\{i}").into(),
                ..Default::default()
            };
            (0..n).map(one).collect()
        };
        *m.entries = many(5);
        m.refresh_view();
        assert!(m.scrollbar(SIZE).is_none());
        *m.entries = many(5000);
        m.refresh_view();
        let (track, thumb) = m.scrollbar(SIZE).unwrap();
        assert!(thumb.h >= 36.0 && thumb.y == track.y);
        assert!(m.on_scrollbar(SIZE, track.x + 2.0, track.y + 100.0));
        assert_eq!(
            m.hit(SIZE, track.x + 2.0, track.y + 100.0),
            Some(Hit::Scroll)
        );
        m.scroll_bar_to(SIZE, 10_000.0);
        assert_eq!(m.scroll, m.max_scroll(SIZE));
        let (track, thumb) = m.scrollbar(SIZE).unwrap();
        assert!((thumb.bottom() - track.bottom()).abs() < 0.5);
        m.scroll_bar_to(SIZE, 0.0);
        assert_eq!(m.scroll, 0.0);
        // Where the preview pane begins, the bar ends.
        m.preview_on = true;
        let (track, _) = m.scrollbar(SIZE).unwrap();
        assert!(track.right() <= m.preview_rect(SIZE).x + 2.5);
    }
}
