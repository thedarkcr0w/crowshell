//! What the desktop has to say: that something couldn't be opened, renamed or deleted, in a
//! small box under the icon it is about (a window says it at its bottom, which the desktop
//! doesn't have). It goes after a moment, or with the next click. And what is asked while a
//! name is changed, in the same box, or in a list under the name.

use std::hash::{DefaultHasher, Hash, Hasher};

use crow_render::{Canvas, Color, Rect};
use crow_theme::window::BASE_OPAQUE;
use crow_theme::{AMBER, RED, TEXT};
use crow_win32::Win;

use crate::{App, Model, desk, utf16};

/// One-shot: what is said has been there long enough.
pub const TIMER: usize = 76;
const FOR_MS: u32 = 8000;

const WIDEST: f32 = 320.0;
/// Room for the sign before the text.
const SIGN: f32 = 26.0;
const PAD: (f32, f32) = (12.0, 9.0);

impl Model {
    /// What the desktop says now, and whether something went wrong.
    fn said(&self) -> Option<(String, bool)> {
        if !self.desktop {
            return None;
        }
        let asked = self.rename.as_ref().and_then(|r| r.asking());
        if let Some(t) = asked {
            return Some((t, false));
        }
        self.note.clone().filter(|(_, wrong)| *wrong)
    }

    /// Where the box for it is: under the name being changed or the icon that is selected,
    /// above it at the bottom of a display.
    fn said_at(&self, text: &str) -> Rect {
        let t = utf16(text);
        let w = self.renderer.measure(&t, &self.st.said).ceil() + 1.0;
        let w = w.min(WIDEST);
        let h = self.renderer.measure_height(&t, &self.st.said, w).ceil();
        let (w, h) = (w + SIGN + 2.0 * PAD.0, h + 2.0 * PAD.1);
        let about = self.rename_box().map(|b| b.frame).or_else(|| {
            let k = self.selected.filter(|k| *k < self.view.len())?;
            Some(self.desk_item(k, None).around)
        });
        let screens = &self.desk.screens;
        let middle = |r: &Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let screen = about.and_then(|a| {
            let (x, y) = middle(&a);
            screens.iter().find(|s| s.contains(x, y))
        });
        let s = screen.or(screens.first()).copied();
        let s = s.unwrap_or(self.desk_area).inset(8.0, 8.0);
        let (x, y) = match about {
            Some(a) if a.bottom() + 6.0 + h <= s.bottom() => (middle(&a).0, a.bottom() + 6.0),
            Some(a) => (middle(&a).0, a.y - 6.0 - h),
            None => (middle(&s).0, s.bottom() - h),
        };
        let x = (x - w / 2.0).min(s.right() - w).max(s.x);
        Rect::new(x.round(), y.max(s.y).round(), w, h)
    }

    /// For finding out what changed on the desktop since it was drawn last.
    pub(crate) fn said_shown(&self, shown: &mut desk::Shown) {
        let Some(said) = self.said() else { return };
        let mut h = DefaultHasher::new();
        "said".hash(&mut h);
        let key = h.finish();
        said.hash(&mut h);
        let at = self.said_at(&said.0).inset(-1.0, -1.0);
        shown.items.insert(key, (h.finish(), at));
    }

    pub(crate) fn draw_said(&self, c: &mut Canvas<'_>, only: Option<Rect>) {
        let Some((text, wrong)) = self.said() else {
            return;
        };
        let r = self.said_at(&text);
        if only.is_some_and(|o| !desk::overlap(o, r)) {
            return;
        }
        let (sign, color) = match wrong {
            true => ("\u{E783}", RED),
            false => ("\u{E7BA}", AMBER),
        };
        c.fill_round_rect(r, 8.0, BASE_OPAQUE);
        let edge = Color::rgba(255, 255, 255, 0.22);
        c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, edge, 1.0);
        let at = Rect::new(r.x + PAD.0, r.y + PAD.1, 16.0, 17.0);
        c.text(&utf16(sign), &self.st.glyph, at, color);
        let x = r.x + PAD.0 + SIGN;
        let at = Rect::new(x, r.y + PAD.1, r.right() - PAD.0 - x, r.h - 2.0 * PAD.1);
        c.text(&utf16(&text), &self.st.said, at, TEXT);
    }

    /// In a list: what is asked about the name being changed, under it.
    pub(crate) fn draw_asked(&self, c: &mut Canvas<'_>, list: Rect) {
        let f = self.rename_at.get();
        let asked = self.rename.as_ref().and_then(|r| r.asking());
        let Some(t) = asked.filter(|_| f.w > 0.0) else {
            return;
        };
        let t = utf16(&t);
        let w = self.renderer.measure(&t, &self.st.cell).ceil() + 2.0;
        let y = match f.bottom() + 4.0 + 28.0 <= list.bottom() {
            true => f.bottom() + 4.0,
            false => f.y - 4.0 - 28.0,
        };
        let r = Rect::new(f.x, y, w + SIGN + 18.0, 28.0);
        c.fill_round_rect(r, 6.0, BASE_OPAQUE);
        c.stroke_round_rect(r.inset(0.5, 0.5), 5.5, AMBER, 1.0);
        let at = Rect::new(r.x + 8.0, r.y, 18.0, r.h);
        c.text(&utf16("\u{E7BA}"), &self.st.glyph, at, AMBER);
        let at = Rect::new(r.x + 8.0 + SIGN, r.y, w, r.h);
        c.text(&t, &self.st.cell, at, TEXT);
    }
}

impl App {
    /// Something else may be said by now, which is there for a moment.
    pub(crate) fn say(&mut self, win: Win) {
        let now = self.model.said();
        if now != self.said {
            win.kill_timer(TIMER);
            if now.as_ref().is_some_and(|s| s.1) {
                win.set_timer(TIMER, FOR_MS);
            }
            self.said = now;
        }
    }

    /// It was read, or clicked away.
    pub(crate) fn said_enough(&mut self, win: Win) {
        if self.model.note.take().is_some() {
            win.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_said_beside_the_icon() {
        let dir = std::env::temp_dir().join(format!("crow-said-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        let mut m = Model::of_desktop(dir.clone(), true).unwrap();
        let screen = Rect::new(0.0, 0.0, 800.0, 600.0);
        m.desk.screens = vec![screen];
        m.set_icons(true, false);
        m.reload();
        let k = (0..m.view.len()).find(|&k| m.path_at(k).is_some_and(|p| p.starts_with(&dir)));
        m.select_only(k.unwrap());
        assert_eq!(m.said(), None);
        m.note = Some(("Copied it".into(), false));
        assert_eq!(m.said(), None, "only what went wrong");
        let before = m.desk_shown();
        m.note = Some(("Can't open a.txt: it isn't there any more".into(), true));
        let now = m.desk_shown();
        let drawn = now.changed_from(&before);
        let around = m.desk_item(k.unwrap(), None).around;
        let at = m.said_at(&m.said().unwrap().0);
        assert!(at.y > around.bottom() && at.x >= screen.x, "{at:?}");
        assert!(drawn.iter().any(|r| r.y < at.y && r.bottom() > at.bottom()));
        // At the bottom of the display it is above the icon, and it stays on the display.
        m.desk.cells[k.unwrap()] = Rect::new(720.0, 500.0, 75.0, 98.0);
        let at = m.said_at(&"It can't be. ".repeat(20));
        assert!(at.bottom() < 500.0 && at.right() <= 800.0, "{at:?}");
        assert!(at.w < 400.0 && at.h > 60.0);
        // Gone, and drawn over.
        m.note = None;
        assert!(!m.desk_shown().changed_from(&now).is_empty());

        // Icons that aren't shown are still there.
        let (all, cells) = (m.view.len(), m.desk.cells.len());
        m.set_icons(false, false);
        assert!(m.view.is_empty() && m.selection().is_empty());
        assert!(m.desk_shown().items.is_empty());
        m.reload();
        m.select_all();
        assert!(m.view.is_empty() && m.selection().is_empty());
        m.note = Some(("No".into(), true));
        assert!(m.said_at("No").bottom() <= 600.0);
        m.set_icons(true, false);
        assert_eq!((m.view.len(), m.desk.cells.len()), (all, cells));
        let _ = std::fs::remove_dir_all(dir);
    }
}
