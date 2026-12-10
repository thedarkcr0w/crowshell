//! The strip at the bottom that says more about what is selected (Windows 7's details pane),
//! and the Folder options page.

use crow_render::{Canvas, Color, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_ui::{counted, kit};

use crate::listing::{self, Sort};
use crate::options::SWITCHES;
use crate::{COLS_Y, Hit, M, Model, STATUS_H, utf16};

/// How high one of the Folder options is, with the space below it.
const OPTION: f32 = 58.0;
/// How high the strip is.
pub const HEIGHT: f32 = 96.0;

impl Model {
    pub(crate) fn draw_strip(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        if self.pick.is_some() {
            return;
        }
        let x = self.main_x();
        let y = size.1 - HEIGHT;
        let r = Rect::new(x, y, size.0 - x - M, HEIGHT - 10.0);
        c.fill_round_rect(r, 12.0, CARD);
        c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let pic = Rect::new(r.x + 12.0, r.y + 10.0, 66.0, r.h - 20.0);
        let tx = pic.right() + 14.0;
        let line = |c: &mut Canvas<'_>, t: &str, y: f32| {
            let at = Rect::new(tx, y, r.right() - tx - 10.0, 18.0);
            c.text(&utf16(t), &self.st.status, at, MUTED);
        };
        let several = self.marked.len();
        if several > 1 {
            let chosen = self
                .entries
                .iter()
                .filter(|e| self.marked.contains(&e.path));
            let bytes: u64 = chosen.filter_map(|e| e.size).sum();
            c.text(&utf16("\u{E8B3}"), &self.st.glyph, pic, MUTED);
            let at = Rect::new(tx, r.y + 22.0, 300.0, 22.0);
            let t = utf16(&format!("{several} items selected"));
            c.text(&t, &self.st.cell, at, TEXT);
            return line(c, &listing::size_text(bytes), r.y + 44.0);
        }
        let Some(i) = self.preview.as_ref().filter(|_| self.selected.is_some()) else {
            c.text(&utf16("\u{E8B7}"), &self.st.glyph, pic, MUTED);
            let at = Rect::new(tx, r.y + 22.0, r.w - 120.0, 22.0);
            let name = utf16(&crate::folder_label(&self.cwd));
            c.text(&name, &self.st.cell, at, TEXT);
            let folders = self.entries.iter().filter(|e| e.is_dir).count();
            let files = self.entries.len() - folders;
            let t = format!("{}, {}", counted(folders, "folder"), counted(files, "file"));
            return line(c, &t, r.y + 44.0);
        };
        match (&i.thumb, &i.icon) {
            (Some(img), _) | (None, Some(img)) => kit::fit(c, img, pic),
            _ => c.text(&utf16("\u{E7C3}"), &self.st.glyph, pic, MUTED),
        }
        let at = Rect::new(tx, r.y + 12.0, r.right() - tx - 10.0, 22.0);
        c.text(&utf16(&i.name), &self.st.cell, at, TEXT);
        // In columns of their own, as many as fit.
        let e = self.selected_entry();
        let mut facts: Vec<(&str, String)> = vec![("Type", i.kind.clone())];
        if let Some(n) = i.size {
            facts.push(("Size", listing::size_text(n)));
        }
        if let Some((w, h)) = i.dims {
            facts.push(("Dimensions", format!("{w} × {h}")));
        }
        if let Some((d, f, more)) = i.contents {
            let more = if more { " or more" } else { "" };
            let (d, f) = (counted(d, "folder"), counted(f, "file"));
            facts.push(("Contains", format!("{d}, {f}{more}")));
        }
        if let Some(e) = e {
            for (label, column) in [
                ("Modified", Sort::Modified),
                ("Created", Sort::Created),
                ("Attributes", Sort::Attributes),
            ] {
                let t = self.cell(e, column);
                if !t.is_empty() {
                    facts.push((label, t));
                }
            }
        }
        let mut x = tx;
        for pair in facts.chunks(2) {
            let mut wide: f32 = 0.0;
            for (k, (label, value)) in pair.iter().enumerate() {
                let y = r.y + 38.0 + k as f32 * 19.0;
                let t = utf16(&format!("{label}:"));
                let lw = self.renderer.measure(&t, &self.st.status);
                let v = utf16(value);
                let vw = self.renderer.measure(&v, &self.st.status).min(220.0);
                let w = lw + vw + 8.0;
                if x + w > r.right() - 8.0 {
                    continue;
                }
                c.text(&t, &self.st.status, Rect::new(x, y, lw + 2.0, 18.0), FAINT);
                let at = Rect::new(x + lw + 6.0, y, vw + 2.0, 18.0);
                c.text(&v, &self.st.status, at, MUTED);
                wide = wide.max(w);
            }
            x += wide + 26.0;
        }
    }

    // --- Folder options ---------------------------------------------------------------------

    /// The switches, and where they are.
    fn switches(&self, size: (f32, f32)) -> Vec<(Rect, &'static str, &'static str, bool)> {
        let x = self.main_x();
        let w = (size.0 - x - M).min(680.0);
        let hidden = (
            "Hidden items",
            "Files and folders that are hidden, and Windows' own.",
        );
        SWITCHES
            .iter()
            .copied()
            .chain([hidden])
            .enumerate()
            .map(|(i, (title, sub))| {
                let y = COLS_Y + i as f32 * OPTION - self.scroll;
                let r = Rect::new(x, y, w, OPTION - 6.0);
                let on = match i {
                    i if i == SWITCHES.len() => self.show_hidden,
                    i => self.options.is_on(i),
                };
                (r, title, sub, on)
            })
            .collect()
    }

    pub(crate) fn options_hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if y < COLS_Y {
            return None;
        }
        let all = self.switches(size);
        let i = all.iter().position(|(r, ..)| r.contains(x, y))?;
        (y < size.1 - STATUS_H).then_some(Hit::Switch(i))
    }

    /// How high all of them are.
    pub(crate) fn options_height(&self) -> f32 {
        (SWITCHES.len() + 1) as f32 * OPTION
    }

    pub(crate) fn draw_options(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let page = self.table(size);
        c.clip(page, |c| self.draw_switches(c, size));
    }

    fn draw_switches(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        for (i, (r, title, sub, on)) in self.switches(size).into_iter().enumerate() {
            let hot = self.hover == Some(Hit::Switch(i));
            c.fill_round_rect(r, 12.0, if hot { CARD_HOVER } else { CARD });
            let w = r.w - 90.0;
            let at = Rect::new(r.x + 16.0, r.y + 7.0, w, 20.0);
            c.text(&utf16(title), &self.st.cell, at, TEXT);
            let at = Rect::new(r.x + 16.0, r.y + 27.0, w, 18.0);
            c.text(&utf16(sub), &self.st.status, at, MUTED);
            let sw = Rect::new(r.right() - 56.0, r.y + 16.0, 40.0, 20.0);
            let off = Color::rgba(255, 255, 255, 0.16);
            c.fill_round_rect(sw, 10.0, if on { ACCENT } else { off });
            let kx = if on { sw.right() - 10.0 } else { sw.x + 10.0 };
            c.fill_ellipse(kx, sw.y + 10.0, 7.0, 7.0, TEXT);
        }
    }
}
