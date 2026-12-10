//! Selecting things the way Explorer does: with the arrow keys (Shift selects up to there,
//! Ctrl only goes there, Ctrl+Space selects or not), and with a box drawn around them.

use std::collections::HashSet;

use crow_render::{Canvas, Rect};
use crow_theme::ACCENT;
use crow_win32::Win;
use crow_win32::msg::{self, *};

use crate::{App, Model, desk};

/// One-shot: the list goes on scrolling while a box is drawn past its edge.
pub const TIMER: usize = 80;
const TIMER_MS: u32 = 40;
const VK_SPACE: u16 = 0x20;

impl Model {
    /// The item that keys go on from.
    pub(crate) fn focus(&self) -> Option<usize> {
        let k = self.selected.or(self.anchor);
        k.filter(|k| *k < self.view.len())
    }

    /// Goes to an item: alone, with everything up to it, or only there.
    pub(crate) fn go_to_item(&mut self, k: usize, ctrl: bool, shift: bool) {
        if shift && self.desktop {
            // There, what comes between two icons is not what lies between them.
            let both: Vec<usize> = [self.focus(), Some(k)].into_iter().flatten().collect();
            for i in both {
                let p = self.path_at(i).cloned();
                self.marked.extend(p);
            }
            self.selected = Some(k);
        } else if shift {
            self.extend_to(k);
        } else if ctrl {
            if self.marked.is_empty() {
                let now = self.selected.and_then(|k| self.path_at(k));
                *self.marked = now.cloned().into_iter().collect();
            }
            self.selected = Some(k);
        } else {
            self.select_only(k);
        }
    }

    /// How many items Page Up and Page Down go over.
    fn page(&self, size: (f32, f32)) -> usize {
        match self.mode.rows() {
            // Headings of groups take room as well: not more than what is seen.
            true => self.visible(size).len().saturating_sub(2).max(1),
            false => {
                let tile = self.mode.tile().1 + crate::TILE_GAP;
                let rows = (self.table(size).h / tile) as usize;
                rows.max(1) * self.grid_cols(size)
            }
        }
    }

    /// Where a key leads to from item `from`.
    fn key_leads(&self, k: u16, from: Option<usize>, size: (f32, f32)) -> Option<usize> {
        let last = self.view.len().checked_sub(1)?;
        let grid = !self.mode.rows();
        let cols = if grid { self.grid_cols(size) } else { 1 };
        let way = match k {
            _ if k == VK_LEFT.0 => Some(desk::Way::Left),
            _ if k == VK_RIGHT.0 => Some(desk::Way::Right),
            _ if k == VK_UP.0 => Some(desk::Way::Up),
            _ if k == VK_DOWN.0 => Some(desk::Way::Down),
            _ => None,
        };
        if let (true, Some(way)) = (self.desktop, way) {
            return match from {
                Some(i) => Some(self.desk.step(i, way).unwrap_or(i)),
                None => Some(0),
            };
        }
        let back = |n: usize| from.map_or(0, |k| k.saturating_sub(n));
        let on = |n: usize| from.map_or(0, |k| (k + n).min(last));
        Some(match way {
            Some(desk::Way::Up) => back(cols),
            Some(desk::Way::Down) => on(cols),
            Some(desk::Way::Left) if grid => back(1),
            Some(desk::Way::Right) if grid => on(1),
            Some(_) => return None,
            _ if k == VK_PRIOR.0 => back(self.page(size)),
            _ if k == VK_NEXT.0 => on(self.page(size)),
            _ if k == VK_HOME.0 => 0,
            _ if k == VK_END.0 => last,
            _ => return None,
        })
    }

    /// Whether a point of a row is beside the name: a drag from there draws a box, as long as
    /// the row isn't selected.
    pub(crate) fn beside_name(&self, k: usize, size: (f32, f32), x: f32) -> bool {
        if self.desktop || !self.mode.rows() || self.is_sel(k) {
            return false;
        }
        let Some(e) = self.view.get(k).map(|&i| &self.entries[i]) else {
            return false;
        };
        x > self.name_right(e, size) + 12.0
    }

    /// Begins to draw a box in the list. `keep` what is selected.
    pub(crate) fn begin_band(&mut self, size: (f32, f32), (x, y): (f32, f32), keep: bool) {
        let kept = match keep {
            true => self.selection().into_iter().collect(),
            false => HashSet::new(),
        };
        let at = (x, y - self.table(size).y + self.scroll);
        let (from, to) = (at, at);
        self.band = Some(desk::Band { from, to, kept });
        self.note = None;
        self.band_to(size, (x, y));
    }

    /// The box goes to a point of the window.
    pub(crate) fn band_to(&mut self, size: (f32, f32), (x, y): (f32, f32)) {
        let t = self.table(size);
        let Some(b) = &mut self.band else { return };
        b.to = (x, y - t.y + self.scroll);
        let r = b.rect();
        let mut marked = b.kept.clone();
        let on_screen = Rect::new(r.x, r.y + t.y - self.scroll, r.w, r.h);
        let mut last = None;
        if r.w + r.h > 1.0 {
            for k in 0..self.view.len() {
                if desk::overlap(self.tile(k, size), on_screen)
                    && let Some(p) = self.path_at(k)
                {
                    marked.insert(p.clone());
                    last = Some(k);
                }
            }
        }
        *self.marked = marked;
        self.selected = last;
        self.anchor = last;
    }

    pub(crate) fn draw_band(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let Some(b) = &self.band else { return };
        let r = b.rect();
        let t = self.table(size);
        let r = Rect::new(r.x, r.y + t.y - self.scroll, r.w, r.h);
        c.clip(t, |c| {
            c.fill_rect(r, ACCENT.with_alpha(0.18));
            c.stroke_round_rect(r.inset(0.5, 0.5), 0.0, ACCENT, 1.0);
        });
    }
}

impl App {
    /// A key that goes through the list: whether it was one.
    pub(crate) fn move_key(&mut self, win: Win, k: u16) -> bool {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        let size = Self::size(win);
        let m = &mut self.model;
        if ctrl && k == VK_SPACE {
            if let Some(k) = m.focus() {
                m.toggle(k);
                win.invalidate();
            }
            return true;
        }
        let Some(to) = m.key_leads(k, m.focus(), size) else {
            return false;
        };
        m.go_to_item(to, ctrl, shift);
        if !m.desktop {
            m.scroll_to(to, size);
        }
        win.invalidate();
        true
    }

    /// The mouse goes on drawing a box: where it is now.
    pub(crate) fn drag_band(&mut self, win: Win, to: (f32, f32)) {
        self.band_at = to;
        let size = Self::size(win);
        self.model.band_to(size, to);
        let t = self.model.table(size);
        if to.1 < t.y || to.1 > t.bottom() {
            win.set_timer(TIMER, TIMER_MS);
        }
        win.invalidate();
    }

    /// The box is past an edge: the list scrolls.
    pub(crate) fn scroll_band(&mut self, win: Win) {
        win.kill_timer(TIMER);
        if self.model.band.is_none() {
            return;
        }
        let size = Self::size(win);
        let t = self.model.table(size);
        let y = self.band_at.1;
        let past = (y - t.bottom()).max(0.0) + (y - t.y).min(0.0);
        let most = self.model.max_scroll(size);
        let scroll = (self.model.scroll + past.clamp(-60.0, 60.0) * 0.6).clamp(0.0, most);
        // At an end: the next move of the mouse begins again.
        if scroll != self.model.scroll {
            self.model.scroll = scroll;
            self.drag_band(win, self.band_at);
        }
    }

    /// The box is drawn, or given up.
    pub(crate) fn end_band(&mut self, win: Win) {
        if self.model.band.take().is_some() {
            win.kill_timer(TIMER);
            win.release_capture();
            win.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ViewMode;
    use crate::listing::Entry;

    const SIZE: (f32, f32) = (1120.0, 700.0);

    /// A folder with files "00" to "39".
    fn model() -> Model {
        let mut m = Model::empty().unwrap();
        m.mode = ViewMode::Details;
        m.options = Default::default();
        *m.entries = (0..40)
            .map(|i| Entry {
                name: format!("{i:02}"),
                path: format!("Z:\\x\\{i:02}").into(),
                ..Default::default()
            })
            .collect();
        m.cwd = "Z:\\x".into();
        m.refresh_view();
        m
    }

    fn names(m: &Model) -> Vec<String> {
        let all = m.selection();
        all.iter().map(|p| crate::fileops::file_name(p)).collect()
    }

    #[test]
    fn shift_selects_up_to_there_and_ctrl_only_goes() {
        let mut m = model();
        m.select_path(std::path::Path::new("Z:\\x\\05"));
        for k in [6, 7, 8] {
            m.go_to_item(k, false, true);
        }
        assert_eq!(names(&m), ["05", "06", "07", "08"]);
        // Back: less of it.
        m.go_to_item(6, false, true);
        assert_eq!(names(&m), ["05", "06"]);
        m.go_to_item(10, true, false);
        assert_eq!(names(&m), ["05", "06"]);
        m.toggle(10);
        assert_eq!(names(&m), ["05", "06", "10"]);
        m.go_to_item(3, false, false);
        assert_eq!(names(&m), ["03"]);
    }

    #[test]
    fn keys_lead_where_they_should() {
        let mut m = model();
        let to = |k: u16, from| m.key_leads(k, from, SIZE);
        assert_eq!(to(VK_DOWN.0, None), Some(0));
        assert_eq!(to(VK_DOWN.0, Some(39)), Some(39));
        assert_eq!(to(VK_END.0, Some(3)), Some(39));
        assert_eq!(to(VK_RIGHT.0, Some(3)), None);
        let page = m.page(SIZE);
        assert!((5..30).contains(&page), "{page}");
        assert_eq!(to(VK_NEXT.0, Some(0)), Some(page));
        m.view.clear();
        assert_eq!(m.key_leads(VK_DOWN.0, None, SIZE), None);
    }

    #[test]
    fn a_box_selects_what_it_touches_also_what_was_scrolled_away() {
        let mut m = model();
        let t = m.table(SIZE);
        m.begin_band(SIZE, (t.x + 300.0, t.y + 40.0), false);
        m.band_to(SIZE, (t.x + 320.0, t.y + 100.0));
        assert_eq!(names(&m), ["01", "02", "03"]);
        // The wheel turns, the box stays where it began.
        m.scroll = 320.0;
        m.band_to(SIZE, (t.x + 320.0, t.y + 10.0));
        assert_eq!(names(&m).len(), 10);
        assert_eq!(names(&m)[0], "01");
        // With Ctrl, what was selected stays.
        m.band = None;
        m.begin_band(SIZE, (t.x + 300.0, t.y + 40.0), true);
        assert_eq!(names(&m).len(), 10);
    }
}
