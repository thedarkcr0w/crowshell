//! Changing names in the list and on the desktop, as in Explorer: F2, Tab to the next file,
//! several files at once ("Beach (1).jpg", "Beach (2).jpg"), a click on the name of what is
//! selected already; and the folder one comes back to is as one left it.

use std::path::{Path, PathBuf};

use crow_render::Rect;
use crow_win32::{Win, copying};

use crate::{App, Model, archive, fileops, rename, utf16};

/// One-shot: a name was clicked a second time, and it wasn't a double click.
pub const TIMER: usize = 81;

/// Folders whose place is remembered, for going back.
const TRAIL_MOST: usize = 200;

/// How far a folder was scrolled, and what was selected in it.
pub type Trail = std::collections::HashMap<PathBuf, (f32, Option<PathBuf>)>;

impl Model {
    /// Where one is, for coming back here.
    pub(crate) fn remember_place(&mut self) {
        if self.desktop || self.deep.is_some() || self.cwd.as_os_str().is_empty() {
            return;
        }
        if self.trail.len() >= TRAIL_MOST {
            self.trail.clear();
        }
        let selected = self.selected_entry().map(|e| e.path.clone());
        let now = (self.scroll, selected);
        self.trail.insert(self.cwd.clone(), now);
    }

    /// Back in a folder, from `from`: that is selected if it is in here, or else what was.
    pub(crate) fn come_back(&mut self, from: &Path) {
        if self.place.comes_back(from) {
            return; // when it is read
        }
        let at = |path: &dyn Fn(&Path) -> bool| {
            let mut all = self.view.iter();
            all.position(|&i| path(&self.entries[i].path))
        };
        let (scroll, selected) = self.trail.get(&self.cwd).cloned().unwrap_or_default();
        let here = at(&|p| from.starts_with(p));
        if let Some(k) = here.or_else(|| selected.and_then(|s| at(&|p| p == s))) {
            self.selected = Some(k);
            self.anchor = Some(k);
            self.into_view = true;
        }
        self.scroll = scroll;
    }

    /// The box a name in the list is being changed in, where it was drawn.
    pub(crate) fn rename_frame(&self) -> Option<Rect> {
        self.rename.as_ref()?;
        match self.desktop {
            true => self.rename_box().map(|b| b.frame),
            false => Some(self.rename_at.get()),
        }
    }

    /// The place in the name being changed in the list that is nearest to `x`.
    pub(crate) fn name_caret_at(&self, x: f32) -> usize {
        let Some(r) = &self.rename else { return 0 };
        let e = &r.edit;
        let w = |to: usize| self.renderer.measure(&utf16(&e.text[..to]), &self.st.cell);
        let tr = self.rename_at.get().inset(8.0, 0.0);
        // As it is drawn: scrolled when the caret is far.
        let x = x - tr.x + (w(e.caret) - (tr.w - 6.0)).max(0.0);
        let ends = e.text.char_indices().map(|(i, _)| i);
        let nearest = |a: &usize, b: &usize| {
            let far = |at: usize| (w(at) - x).abs();
            far(*a).total_cmp(&far(*b))
        };
        ends.chain([e.text.len()]).min_by(nearest).unwrap_or(0)
    }
}

/// The names that files get when several are given one: "name (1).ext" and so on, with the
/// numbers that are free. (Pure but for `taken`; unit tested.)
fn numbered(items: &[PathBuf], stem: &str, taken: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut n = 0;
    let mut out = Vec::new();
    for p in items {
        let ext = p.extension().filter(|_| !p.is_dir());
        let ext = ext.map(|e| format!(".{}", e.to_string_lossy()));
        let ext = ext.unwrap_or_default();
        loop {
            n += 1;
            let to = p.with_file_name(format!("{stem} ({n}){ext}"));
            // Its own name is free, and so are those of the ones before it.
            let own = items.iter().any(|i| same(i, &to));
            if own || !taken(&to) {
                out.push(to);
                break;
            }
        }
    }
    out
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

impl App {
    /// Ends an in-place rename; `commit` renames, otherwise the old name stays. False when it
    /// goes on: the file would get another ending, and that is asked first. (Only Enter says
    /// yes to that.)
    pub(crate) fn end_rename(&mut self, win: Win, commit: bool) -> bool {
        let asking = |r: &rename::Rename| r.asking().is_some();
        let asked = self.model.rename.as_ref().is_some_and(asking);
        let left = self.try_rename(win, commit && !asked);
        self.model.rename = left.filter(asking);
        self.model.rename.is_none()
    }

    /// Enter: a name that can't be isn't lost, it can be put right.
    pub(crate) fn commit_rename(&mut self, win: Win) {
        self.model.rename = self.try_rename(win, true);
    }

    /// Tab: this one's name is taken, and the next one's (or the one's before it) is changed.
    pub(crate) fn rename_next(&mut self, win: Win, back: bool) {
        let n = self.model.view.len();
        let m = &self.model;
        let now = m.rename.as_ref();
        let k = now.and_then(|r| (0..n).find(|&k| m.path_at(k).is_some_and(|p| r.is(p))));
        let by = if back { n.saturating_sub(1) } else { 1 };
        let next = k.and_then(|k| m.path_at((k + by) % n.max(1)).cloned());
        self.commit_rename(win);
        if let (None, Some(p)) = (&self.model.rename, next) {
            self.model.marked.clear();
            self.model.select_path(&p);
            self.start_rename(win);
        }
    }

    /// What is given back is a name that couldn't be.
    fn try_rename(&mut self, win: Win, commit: bool) -> Option<rename::Rename> {
        let mut edited = self.model.rename.take()?;
        if std::mem::take(&mut self.selecting_text) {
            win.release_capture();
        }
        win.invalidate();
        let mut name = edited.name();
        let from = edited.path.clone();
        // A typed name without an extension keeps the file's (Explorer selects only the part
        // before it, so typing never drops it there either).
        let inside = self.model.archive_shown().is_some();
        let dir = match inside {
            true => self
                .model
                .entries
                .iter()
                .any(|e| e.path == from && e.is_dir),
            false => from.is_dir(),
        };
        if !name.is_empty()
            && !name.contains('.')
            && !dir
            && let Some(ext) = from.extension()
        {
            name = format!("{name}.{}", ext.to_string_lossy());
        }
        if !commit || name == fileops::file_name(&from) {
            return None;
        }
        if let Some(why) = fileops::bad_name(&name) {
            self.model.note = Some((why.into(), true));
            return Some(edited).filter(|r| !r.name().is_empty());
        }
        if !dir && !edited.sure() {
            return Some(edited);
        }
        // As Windows does.
        name.truncate(name.trim_end_matches([' ', '.']).len());
        let to = from.with_file_name(&name);
        if inside {
            let taken = |e: &crate::Entry| e.path != from && e.name.eq_ignore_ascii_case(&name);
            if self.model.entries.iter().any(taken) {
                let t = format!("\u{201C}{name}\u{201D} already exists here");
                self.model.note = Some((t, true));
                return Some(edited);
            }
            self.submit(win, fileops::Op::RenameIn, vec![from], Some(to), false);
            return None;
        }
        if !edited.others.is_empty() {
            let stem = match to.file_stem().filter(|_| !dir && to.extension().is_some()) {
                Some(s) => s.to_string_lossy().into_owned(),
                None => name,
            };
            self.rename_all(edited, &stem);
            return None;
        }
        self.let_go_of(std::slice::from_ref(&from));
        match fileops::rename(&from, &to) {
            Ok(()) => {
                self.model.undo.push(fileops::Undo::Rename {
                    from: from.clone(),
                    to: to.clone(),
                });
                self.model.desk.renamed(&from, &to);
                self.model.reload();
                self.model.select_path(&to);
                self.model.note = Some((format!("Renamed to {name}"), false));
                None
            }
            Err(e) => {
                let t = match copying::exists(&e) {
                    true => format!("\u{201C}{name}\u{201D} already exists here"),
                    false => format!(
                        "Can't rename {}: {}",
                        fileops::file_name(&from),
                        copying::words(&e)
                    ),
                };
                self.model.note = Some((t, true));
                Some(edited)
            }
        }
    }

    /// Several files get one name, with numbers.
    fn rename_all(&mut self, edited: rename::Rename, stem: &str) {
        let mut items = vec![edited.path];
        items.extend(edited.others);
        self.let_go_of(&items);
        let names = numbered(&items, stem, |p| p.exists());
        let mut done = Vec::new();
        let mut failed = None;
        // One may have a name now that another one is to get: they go out of the way first.
        let mut way: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
        for (i, (from, to)) in items.into_iter().zip(names).enumerate() {
            if from == to {
                continue;
            }
            let aside = from.with_file_name(format!("{i}.{}.renaming", std::process::id()));
            match to.exists() && !same(&from, &to) {
                true => match fileops::rename(&from, &aside) {
                    Ok(()) => way.push((from, aside, to)),
                    Err(e) => failed = Some(e),
                },
                false => match fileops::rename(&from, &to) {
                    Ok(()) => done.push((from, to)),
                    Err(e) => failed = Some(e),
                },
            }
        }
        for (from, aside, to) in way {
            match fileops::rename(&aside, &to) {
                Ok(()) => done.push((from, to)),
                Err(e) => {
                    failed = Some(e);
                    let _ = fileops::rename(&aside, &from);
                }
            }
        }
        for (from, to) in &done {
            self.model.desk.renamed(from, to);
        }
        self.model.reload();
        *self.model.marked = done.iter().map(|d| d.1.clone()).collect();
        if let Some((_, first)) = done.first().cloned() {
            self.model.select_path(&first);
        }
        self.model.note = Some(match failed {
            Some(e) => (
                format!("Not all of them were renamed: {}", copying::words(&e)),
                true,
            ),
            None => (format!("Renamed {} items", done.len()), false),
        });
        if !done.is_empty() {
            self.model.undo.push(fileops::Undo::Renames(done));
        }
    }

    /// Takes back what [`App::rename_all`] did.
    pub(crate) fn undo_renames(&mut self, done: Vec<(PathBuf, PathBuf)>) -> (String, bool) {
        let n = done.len();
        let mut failed = None;
        // The last first: its name may be free only then.
        for (from, to) in done.into_iter().rev() {
            match fileops::rename(&to, &from) {
                Ok(()) => self.model.desk.renamed(&to, &from),
                Err(e) => failed = Some(e),
            }
        }
        self.model.reload();
        match failed {
            Some(e) => (
                format!(
                    "Not all of them have their old names: {}",
                    copying::words(&e)
                ),
                true,
            ),
            None => (format!("{n} items have their old names again"), false),
        }
    }

    /// Whether a click on item `k` at a point (DIPs) is the second one on its name, not so
    /// fast that it would open it.
    pub(crate) fn on_name_again(&self, win: Win, k: usize, (x, y): (f32, f32)) -> bool {
        let m = &self.model;
        let alone = m.selected == Some(k) && m.is_sel(k) && m.marked.len() <= 1;
        if !alone || m.options.single_click || m.pick.is_some() || m.rename.is_some() {
            return false;
        }
        let special = crate::is_virtual(&m.cwd) && !m.archive_changes() || m.deep.is_some();
        let Some(e) = m.view.get(k).map(|&i| &m.entries[i]).filter(|_| !special) else {
            return false;
        };
        if crate::desk::is_special(&e.path) || archive::inside(&e.path) && !m.archive_changes() {
            // (An archive itself can be renamed.)
            let itself = archive::split(&e.path).is_some_and(|s| s.1.is_empty());
            if !itself {
                return false;
            }
        }
        let size = Self::size(win);
        let r = m.tile(k, size);
        if m.desktop {
            return m.desk_item(k, None).label.contains(x, y);
        }
        if m.mode.rows() {
            let right = m.name_right(e, size);
            let left = right.min(r.x + 40.0);
            return (left..right).contains(&x);
        }
        // Under the picture, or beside it.
        match m.mode {
            crate::ViewMode::List | crate::ViewMode::Tiles => x > r.x + m.mode.thumb() + 16.0,
            _ => y > r.bottom() - 34.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_names_with_numbers() {
        let items = ["b.jpg", "a (2).png", "c.jpg"].map(|n| Path::new("Z:\\x").join(n));
        let got = numbered(&items, "a", |p| p.ends_with("a (1).jpg"));
        let got: Vec<_> = got.iter().map(|p| fileops::file_name(p)).collect();
        // "a (1).jpg" is somebody else's.
        assert_eq!(got, ["a (2).jpg", "a (3).png", "a (4).jpg"]);
        // One of them has the name that is wanted, which is its own to give.
        let items = ["x.txt", "y (1).txt"].map(|n| Path::new("Z:\\x").join(n));
        let got = numbered(&items, "y", |p| p.ends_with("y (1).txt"));
        let got: Vec<_> = got.iter().map(|p| fileops::file_name(p)).collect();
        assert_eq!(got, ["y (1).txt", "y (2).txt"]);
    }
}
