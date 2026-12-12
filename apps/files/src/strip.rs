//! The strip at the bottom that says more about what is selected (Windows 7's details pane),
//! and the Folder options page. What can be changed of a file is changed there in place
//! ([`crate::fields`]).

use std::path::PathBuf;

use crow_render::{Canvas, Color, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_ui::{counted, kit};
use crow_win32::details::Look;

use crate::fields::{self, Field};
use crate::listing::{self, Sort};
use crate::options::SWITCHES;
use crate::{COLS_Y, Hit, M, Model, STATUS_H, utf16};

/// How high one of the Folder options is, with the space below it.
const OPTION: f32 = 58.0;
/// How high the strip is.
pub const HEIGHT: f32 = 96.0;
/// How wide one star of a rating is.
pub(crate) const STAR: f32 = 15.0;
/// How wide a value is at most.
const VALUE_W: f32 = 220.0;
/// Between the edge of the box a value is typed in and its text.
const FIELD_PAD: f32 = 4.0;
/// How wide a value being typed is at least.
const EDIT_W: f32 = 170.0;

/// One fact in the strip: what it is called, what it is, where they are.
pub(crate) struct Cell {
    label: String,
    value: String,
    label_at: Rect,
    pub(crate) at: Rect,
    /// Of [`fields::Fields::list`].
    pub(crate) field: Option<usize>,
}

impl Model {
    /// Where the strip is.
    fn strip_rect(&self, size: (f32, f32)) -> Rect {
        let x = self.main_x();
        Rect::new(x, size.1 - HEIGHT, size.0 - x - M, HEIGHT - 10.0)
    }

    /// The strip is there.
    fn strip_shown(&self) -> bool {
        self.options.strip && self.pick.is_none() && !self.desktop
    }

    /// Whether changing what the selected files say of themselves is for this folder: not in
    /// an archive, on a phone, in the Recycle Bin or among drives.
    fn fields_here(&self) -> bool {
        self.strip_shown()
            && !self.elsewhere()
            && !crate::is_recycle_bin(&self.cwd)
            && !crate::is_options(&self.cwd)
            && !crate::pc::holds_places(&self.cwd)
    }

    /// Asks for the fields of what is selected when that changed. Called before each frame.
    pub(crate) fn update_fields(&mut self) {
        let stamps = [
            self.marked.stamp(),
            self.view.stamp(),
            self.entries.stamp() ^ self.selected.map_or(u64::MAX, |k| k as u64),
        ];
        let here = self.fields_here();
        if here && self.fields.wanted_from == Some(stamps) {
            return;
        }
        self.fields.wanted_from = here.then_some(stamps);
        let wanted: Vec<PathBuf> = match (here, self.marked.len()) {
            (false, _) => Vec::new(),
            (true, n) if n > fields::MOST => Vec::new(),
            (true, n) if n > 1 => self
                .view
                .iter()
                .map(|&i| &self.entries[i])
                .filter(|e| !e.is_dir && self.marked.contains(&e.path))
                .map(|e| e.path.clone())
                .collect(),
            (true, _) => self
                .selected_entry()
                .filter(|e| !e.is_dir)
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default(),
        };
        // What was typed for the files selected before is written into them.
        if let Some(left) = self.fields.want(wanted)
            && let Err(t) = self.fields.keep(left)
        {
            self.note = Some((t, true));
        }
    }

    /// The fields read for the files the strip is about now.
    fn fields_shown(&self, paths: &[&PathBuf]) -> &[Field] {
        let of = &self.fields.of;
        match of.len() == paths.len() && of.iter().zip(paths).all(|(a, b)| a == *b) {
            true => &self.fields.list,
            false => &[],
        }
    }

    /// The facts of the strip, in columns of two, as many as fit; to the right of `tx`.
    pub(crate) fn strip_cells(&self, size: (f32, f32)) -> Vec<Cell> {
        let r = self.strip_rect(size);
        let pic = Rect::new(r.x + 12.0, r.y + 10.0, 66.0, r.h - 20.0);
        let mut tx = pic.right() + 14.0;
        // (label, value, field)
        let mut facts: Vec<(String, String, Option<usize>)> = Vec::new();
        let fact = |label: &str, value: String| (label.to_string(), value, None);
        let add_fields = |facts: &mut Vec<_>, list: &[Field]| {
            for (i, f) in list.iter().enumerate() {
                let value = match f.d.look {
                    Look::Stars => String::new(),
                    _ => f.shown().to_string(),
                };
                facts.push((f.d.label.clone(), value, Some(i)));
            }
        };
        if self.marked.len() > 1 {
            // Beside the number of items and their size.
            let several = self.marked_sum().0;
            let t = utf16(&format!("{several} items selected"));
            tx += self.renderer.measure(&t, &self.st.cell).max(80.0) + 30.0;
            let paths: Vec<&PathBuf> = self.fields.of.iter().collect();
            add_fields(&mut facts, self.fields_shown(&paths));
        } else if let Some(i) = self.preview.as_ref().filter(|_| self.selected.is_some()) {
            facts.push(fact("Type", i.kind.clone()));
            if let Some(n) = i.size {
                facts.push(fact("Size", listing::size_text(n)));
            }
            if let Some((w, h)) = i.dims {
                facts.push(fact("Dimensions", format!("{w} × {h}")));
            }
            if let Some((d, f, more)) = i.contents {
                let more = if more { " or more" } else { "" };
                let (d, f) = (counted(d, "folder"), counted(f, "file"));
                facts.push(fact("Contains", format!("{d}, {f}{more}")));
            }
            add_fields(&mut facts, self.fields_shown(&[&i.path]));
            if let Some(e) = self.selected_entry() {
                for (label, column) in [
                    ("Modified", Sort::Modified),
                    ("Created", Sort::Created),
                    ("Attributes", Sort::Attributes),
                ] {
                    let t = self.cell(e, column);
                    if !t.is_empty() {
                        facts.push(fact(label, t));
                    }
                }
            }
        }
        let mut cells = Vec::new();
        let mut x = tx;
        for pair in facts.chunks(2) {
            let mut wide: f32 = 0.0;
            for (k, (label, value, field)) in pair.iter().enumerate() {
                let y = r.y + 38.0 + k as f32 * 19.0;
                let t = utf16(&format!("{label}:"));
                let lw = self.renderer.measure(&t, &self.st.status);
                let f = field.and_then(|i| self.fields.list.get(i));
                let shown = match f {
                    // Where there is none: what Windows invites one to add.
                    Some(f) if value.is_empty() && f.d.writable => f.d.invitation.clone(),
                    _ => value.clone(),
                };
                let vw = match f.map(|f| f.d.look) {
                    Some(Look::Stars) => 5.0 * STAR,
                    _ => {
                        let w = self.renderer.measure(&utf16(&shown), &self.st.status);
                        w.min(VALUE_W)
                    }
                };
                let w = lw + vw + 8.0;
                if x + w > r.right() - 8.0 {
                    continue;
                }
                cells.push(Cell {
                    label: label.clone(),
                    value: shown,
                    label_at: Rect::new(x, y, lw + 2.0, 18.0),
                    at: Rect::new(x + lw + 6.0, y, vw + 2.0, 18.0),
                    field: *field,
                });
                wide = wide.max(w);
            }
            x += wide + 26.0;
        }
        cells
    }

    /// What is under the mouse in the strip: `None` outside it.
    pub(crate) fn strip_hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Option<Hit>> {
        if !self.strip_shown() || !self.strip_rect(size).contains(x, y) {
            return None;
        }
        let cells = self.strip_cells(size);
        let found = cells.iter().find_map(|c| {
            let i = c.field?;
            let f = self.fields.list.get(i).filter(|f| f.d.writable)?;
            match f.d.look {
                Look::Stars if c.at.inset(0.0, -1.0).contains(x, y) => {
                    let k = ((x - c.at.x) / STAR).floor().clamp(0.0, 4.0) as u32 + 1;
                    Some(Hit::Star(i, k))
                }
                Look::Stars => None,
                _ => {
                    c.at.inset(-4.0, -1.0)
                        .contains(x, y)
                        .then_some(Hit::Field(i))
                }
            }
        });
        Some(found)
    }

    /// The box a value is typed in, and its field.
    pub(crate) fn field_box(&self, size: (f32, f32)) -> Option<Rect> {
        let e = self.fields.editing.as_ref()?;
        let cells = self.strip_cells(size);
        let c = cells.iter().find(|c| c.field == Some(e.field))?;
        // As far as the next column, where the value is short.
        let next = cells.iter().map(|o| o.label_at.x).filter(|&x| x > c.at.x);
        let end = next.fold(self.strip_rect(size).right(), f32::min) - 8.0;
        let x = c.at.x - 4.0;
        let w = EDIT_W.min(end - x).max(c.at.w + 8.0);
        Some(Rect::new(x, c.at.y - 1.0, w, 20.0))
    }

    /// The byte offset in the value being typed nearest to `x`.
    pub(crate) fn field_caret_at(&self, size: (f32, f32), x: f32) -> usize {
        let (Some(e), Some(f)) = (&self.fields.editing, self.field_box(size)) else {
            return 0;
        };
        let x = x - (f.x + FIELD_PAD);
        let e = &e.edit;
        let mut best = 0;
        for (i, _) in e.text.char_indices().chain([(e.text.len(), ' ')]) {
            let w = self.renderer.measure(&utf16(&e.text[..i]), &self.st.status);
            if w - 3.0 > x {
                break;
            }
            best = i;
        }
        best
    }

    pub(crate) fn draw_strip(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        if self.pick.is_some() {
            return;
        }
        let r = self.strip_rect(size);
        c.fill_round_rect(r, 12.0, CARD);
        c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let pic = Rect::new(r.x + 12.0, r.y + 10.0, 66.0, r.h - 20.0);
        let tx = pic.right() + 14.0;
        let line = |c: &mut Canvas<'_>, t: &str, y: f32| {
            let at = Rect::new(tx, y, r.right() - tx - 10.0, 18.0);
            c.text(&utf16(t), &self.st.status, at, MUTED);
        };
        if self.marked.len() > 1 {
            let (several, bytes) = self.marked_sum();
            c.text(&utf16("\u{E8B3}"), &self.st.glyph, pic, MUTED);
            let at = Rect::new(tx, r.y + 22.0, 300.0, 22.0);
            let t = utf16(&format!("{several} items selected"));
            c.text(&t, &self.st.cell, at, TEXT);
            line(c, &listing::size_text(bytes), r.y + 44.0);
            return self.draw_cells(c, size);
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
        self.draw_cells(c, size);
    }

    /// The facts in their columns, the stars, and the value being typed.
    fn draw_cells(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let editing = self.fields.editing.as_ref();
        for cell in self.strip_cells(size) {
            let t = utf16(&format!("{}:", cell.label));
            c.text(&t, &self.st.status, cell.label_at, FAINT);
            let f = cell.field.and_then(|i| Some((i, self.fields.list.get(i)?)));
            let Some((i, f)) = f else {
                c.text(&utf16(&cell.value), &self.st.status, cell.at, MUTED);
                continue;
            };
            if f.d.look == Look::Stars {
                let lit = match self.hover {
                    Some(Hit::Star(k, n)) if k == i => n,
                    _ => f.stars(),
                };
                for n in 0..5u32 {
                    let at = Rect::new(cell.at.x + n as f32 * STAR, cell.at.y, STAR, 18.0);
                    let (glyph, color) = match n < lit {
                        true => ("\u{E735}", ACCENT),
                        false => ("\u{E734}", if f.d.writable { MUTED } else { FAINT }),
                    };
                    c.text(&utf16(glyph), &self.st.star, at, color);
                }
                continue;
            }
            if editing.is_some_and(|e| e.field == i) {
                continue;
            }
            if self.hover == Some(Hit::Field(i)) {
                c.fill_round_rect(cell.at.inset(-4.0, -1.0), 4.0, CARD_HOVER);
            }
            let color = match f.mixed || f.d.shown.is_empty() {
                true => FAINT,
                false => MUTED,
            };
            c.text(&utf16(&cell.value), &self.st.status, cell.at, color);
        }
        if let (Some(e), Some(b)) = (editing, self.field_box(size)) {
            self.draw_edit(c, b, &e.edit, &self.st.status, FIELD_PAD);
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
