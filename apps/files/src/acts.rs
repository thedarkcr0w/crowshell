//! What is done with what is selected: opening all of it, as an administrator, making
//! shortcuts to it; and what happens to files dropped on a program, a ZIP file or the desktop's
//! Recycle Bin.

use std::path::{Path, PathBuf};

use crow_win32::msg;
use crow_win32::{Hwnd, Win, dpi, files, shell};

use crate::{App, BIN, Entry, LINK, Model, RECYCLE_BIN, desk, desktop, fileops};
use crate::{opens_here, sendto};

/// More files are not opened at once: somebody meant something else.
const OPEN_MOST: usize = 15;

/// What can be started, and what files can be dropped on.
fn is_program(ext: &str) -> bool {
    ["exe", "com", "bat", "cmd"].contains(&ext)
}

/// Whether a file can be run as an administrator, as far as its name says.
pub fn can_run_as(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_some_and(|e| is_program(&e) || e == "lnk")
}

/// What isn't a folder, but takes files that are dropped on it.
pub fn takes_files(p: &Path) -> bool {
    can_run_as(p) && p.is_file()
}

/// Runs a program as an administrator. Windows asks first, so it waits on a thread.
pub fn run_as(p: &Path) {
    let p = p.to_string_lossy().into_owned();
    let spawned = std::thread::Builder::new()
        .name("files-admin".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            if let Err(e) = shell::run_as(&p, "") {
                eprintln!("{p}: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("not started: {e}");
    }
}

/// Starts Files on a folder, in a window of its own.
pub fn open_window(dir: &Path) -> crow_win32::Result<()> {
    let exe = std::env::current_exe().map_err(|_| crow_win32::Error::empty())?;
    let dir = dir.to_string_lossy();
    // A trailing backslash ("C:\") would escape the closing quote: double it.
    let arg = match dir.ends_with('\\') {
        true => format!("\"{dir}\\\""),
        false => format!("\"{dir}\""),
    };
    shell::run(&exe.to_string_lossy(), &arg)
}

/// Tells the desktop that something went to the Recycle Bin, or left it: its icon shows that.
pub fn bin_changed() {
    if let Some(h) = Hwnd::find_by_class(desktop::CLASS) {
        h.post(BIN, 0, 0);
    }
}

/// Files as the arguments of a program.
fn arguments(items: &[PathBuf]) -> String {
    let all = items.iter().map(|p| format!("\"{}\"", p.display()));
    all.collect::<Vec<_>>().join(" ")
}

/// What files are opened with that are dropped on this: a program, or what a shortcut to one
/// starts, with its own arguments.
fn program_of(p: &Path) -> Option<(String, String)> {
    let ext = |p: &Path| p.extension().map(|e| e.to_string_lossy().to_lowercase());
    match ext(p)?.as_str() {
        "lnk" => {
            let s = crow_win32::shortcut::read(p).ok()?;
            let runs = ext(Path::new(&s.target)).is_some_and(|e| is_program(&e));
            runs.then_some((s.target, s.args))
        }
        e => is_program(e).then(|| (p.to_string_lossy().into_owned(), String::new())),
    }
}

impl Model {
    /// Where files go that are dropped on an item: the item itself, if anything is done with
    /// them there.
    pub(crate) fn takes_drops(&self, e: &Entry) -> Option<PathBuf> {
        if desk::is_special(&e.path) {
            return desk::is_recycle_bin(&e.path).then(|| RECYCLE_BIN.into());
        }
        let ext = e.ext();
        // In a list the rows are close together: a file let go too soon starts no batch file.
        let script = ["bat", "cmd", "com"].contains(&ext.as_str());
        let program = is_program(&ext) && (self.desktop || !script) || ext == "lnk";
        let file = || program || crate::archive::can_change(&e.path);
        let here = e.is_dir || !self.elsewhere() && !self.in_recycle_bin() && file();
        here.then(|| e.path.clone())
    }

    /// A file that no folder of ours shows, with its program. What went wrong, if it did.
    pub(crate) fn open_file(&self, e: &Entry) -> Option<String> {
        let opened = match crate::nothing_opens(&e.path) {
            true => crow_win32::filesapp::open_with(&e.path).map_err(|e| e.to_string()),
            false => {
                shell::open(&e.path.to_string_lossy()).map_err(|e| e.message().trim().to_string())
            }
        };
        let err = opened.err()?;
        Some(format!("Can't open {}: {err}", e.name))
    }

    /// The folder a shortcut leads to.
    pub(crate) fn folder_behind(&self, e: &Entry) -> Option<PathBuf> {
        if e.ext() != "lnk" || self.desktop {
            return None;
        }
        files::link_target(&e.path).filter(|t| t.is_dir())
    }
}

impl App {
    /// Opens what is selected: all of it.
    pub(crate) fn open_selected(&mut self, win: Win) {
        let m = &self.model;
        let items = m.selection();
        let one = items.len() < 2 || m.in_recycle_bin() || m.pick.is_some() || m.elsewhere();
        let mut note = None;
        if one {
            self.navigate(win, |m| note = m.activate());
            self.pick_done(win);
        } else if items.len() > OPEN_MOST {
            note = Some(format!("{OPEN_MOST} at the most are opened at once"));
        } else {
            let all = m.entries.iter().filter(|e| items.contains(&e.path));
            for e in all.cloned().collect::<Vec<_>>() {
                let folder = match e.is_dir || opens_here(&e.path) {
                    true => Some(e.path.clone()),
                    false => self.model.folder_behind(&e),
                };
                match folder {
                    Some(d) if self.model.desktop => {
                        let r = open_window(&d).err();
                        note = r.map(|r| format!("Can't open {}: {}", e.name, r.message()));
                    }
                    Some(d) => self.model.new_tab(d, false),
                    None => note = self.model.open_file(&e).or(note),
                }
            }
        }
        if let Some(n) = note {
            self.model.note = Some((n, true));
        }
        win.invalidate();
    }

    /// Opens the folders that are selected in windows of their own, or the one shown.
    pub(crate) fn open_windows(&mut self, folder: Option<&Path>) {
        let dirs: Vec<PathBuf> = match folder {
            Some(p) => vec![p.to_path_buf()],
            None => {
                let m = &self.model;
                let some = m.entries.iter().filter(|e| e.is_dir);
                let items = m.selection();
                let some = some.filter(|e| items.contains(&e.path));
                some.map(|e| e.path.clone()).take(OPEN_MOST).collect()
            }
        };
        for d in dirs {
            if let Err(e) = open_window(&d) {
                let t = format!("Couldn't open a new window: {}", e.message());
                self.model.note = Some((t, true));
            }
        }
    }

    /// Makes shortcuts to files in a folder.
    pub(crate) fn make_shortcuts(&mut self, win: Win, items: &[PathBuf], dir: &Path) {
        match sendto::shortcuts(items, dir) {
            Ok(made) => {
                self.model.reload();
                if let Some(first) = made.first() {
                    self.model.marked.clear();
                    self.model.select_path(first);
                }
                self.model.undo.push(fileops::Undo::Copied(made));
            }
            Err(e) => self.model.note = Some((format!("Can't make a shortcut: {e}"), true)),
        }
        win.invalidate();
    }

    /// New, Shortcut: asks what it is to lead to.
    pub(crate) fn choose_link(&mut self, win: Win, dir: PathBuf) {
        if crate::is_virtual(&dir) {
            return;
        }
        let picker = crow_win32::filesapp::Picker {
            what: crow_win32::filesapp::Pick::File,
            title: "What the shortcut opens".into(),
            ..Default::default()
        };
        let tx = self.links.0.clone();
        let spawned = std::thread::Builder::new()
            .name("files-link".into())
            .spawn(move || {
                let chosen = crow_win32::filesapp::pick(&picker).unwrap_or_default();
                if let Some(p) = chosen.into_iter().next()
                    && tx.send((p, dir)).is_ok()
                {
                    win.post(LINK, 0, 0);
                }
            });
        if let Err(e) = spawned {
            self.model.note = Some((format!("Can't make a shortcut: {e}"), true));
        }
    }

    /// It was chosen: the shortcut is made, ready to be named.
    pub(crate) fn make_link(&mut self, win: Win, to: &Path, dir: &Path) {
        let name = to.file_stem().map(|s| s.to_string_lossy().into_owned());
        match sendto::shortcut(to, dir, &name.unwrap_or("Shortcut".into())) {
            Ok(made) => {
                let m = &mut self.model;
                m.undo.push(fileops::Undo::Created(made.clone()));
                if m.cwd == dir && m.deep.is_none() {
                    m.reload();
                    m.marked.clear();
                    m.select_path(&made);
                    m.rename = Some(m.renaming(made, false));
                    m.into_view = !m.desktop;
                    self.land_selected();
                    if self.model.desktop {
                        win.hwnd().activate();
                    }
                }
            }
            Err(e) => {
                self.model.note = Some((format!("Can't make a shortcut: {e}"), true));
            }
        }
        win.invalidate();
    }

    /// Files were dropped on an item that is no folder: whether something was done.
    pub(crate) fn dropped_on(&mut self, win: Win, on: &Path, d: &Dropped) -> bool {
        let Some((program, args)) = program_of(on) else {
            // A shortcut to a folder.
            let dir = files::link_target(on).filter(|t| t.is_dir());
            let Some(dir) = dir else {
                return false;
            };
            self.submit(win, d.op, d.paths.clone(), Some(dir), true);
            return true;
        };
        let args = format!("{args} {}", arguments(&d.paths));
        if let Err(e) = shell::run(&program, args.trim()) {
            let t = format!("Can't open {program}: {}", e.message());
            self.model.note = Some((t, true));
        }
        true
    }

    /// The menu key: the menu of what is selected, or of the folder.
    pub(crate) fn menu_by_key(&mut self, win: Win) {
        let size = Self::size(win);
        let m = &mut self.model;
        let k = m.selected.filter(|&k| k < m.view.len() && m.is_sel(k));
        let at = match k {
            Some(k) => {
                if !m.desktop {
                    m.scroll_to(k, size);
                }
                let r = m.tile(k, size);
                (r.x + (r.w / 2.0).min(60.0), r.y + r.h * 0.6)
            }
            None => {
                let t = m.table(size);
                (t.x + 40.0, t.y + 40.0)
            }
        };
        let target = k.and_then(|k| m.path_at(k).cloned());
        let d = win.dpi();
        let at = (dpi::to_px(at.0, d), dpi::to_px(at.1, d));
        win.invalidate();
        self.open_menu(win, at, target);
    }

    /// Desktop mode: the Recycle Bin's icon shows whether anything is in it.
    pub(crate) fn look_at_bin(&mut self, win: Win) {
        let Some(t) = self.thumbs.as_ref().filter(|_| self.model.desktop) else {
            return;
        };
        let px = dpi::to_px(self.model.desk.icon, win.dpi()).max(32) as u32;
        let bin = self.model.entries.iter();
        for e in bin.filter(|e| desk::is_recycle_bin(&e.path)) {
            let path = e.path.to_string_lossy().into_owned();
            if self.model.pending.insert(path.clone()) {
                t.request(path, px, false);
            }
        }
    }

    /// Ctrl+Enter: folders in windows of their own.
    pub(crate) fn ctrl_enter(&mut self, win: Win) {
        if msg::key_down(msg::VK_SHIFT) || self.model.pick.is_some() {
            return self.open_selected(win);
        }
        let dir = self.model.selected_entry().is_some_and(|e| e.is_dir);
        match dir && !self.model.elsewhere() && !self.model.in_recycle_bin() {
            true => self.open_windows(None),
            false => self.open_selected(win),
        }
        win.invalidate();
    }
}

/// Files that were dropped on an item.
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    pub op: files::FileOp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_dropped_where_something_is_done_with_them() {
        let mut m = Model::empty().unwrap();
        m.cwd = "Z:\\x".into();
        let e = |name: &str, is_dir| Entry {
            name: name.into(),
            path: Path::new("Z:\\x").join(name),
            is_dir,
            ..Default::default()
        };
        assert!(m.takes_drops(&e("folder", true)).is_some());
        assert!(m.takes_drops(&e("a.exe", false)).is_some());
        assert!(m.takes_drops(&e("a.txt", false)).is_none());
        assert!(m.takes_drops(&e("a.bat", false)).is_none());
        let bin = Entry {
            path: desk::RECYCLE_BIN.into(),
            ..Default::default()
        };
        assert_eq!(m.takes_drops(&bin), Some(RECYCLE_BIN.into()));
        assert_eq!(
            arguments(&["C:\\a b.txt".into(), "D:\\c".into()]),
            "\"C:\\a b.txt\" \"D:\\c\""
        );
        assert_eq!(
            program_of(Path::new("C:\\x.BAT")),
            Some(("C:\\x.BAT".into(), String::new()))
        );
        assert_eq!(program_of(Path::new("C:\\x.txt")), None);
    }
}
