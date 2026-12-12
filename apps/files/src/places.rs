//! The Recycle Bin and Recent. Windows' shell is asked for them, and takes its time the first
//! time (Recent: almost two seconds for 300 shortcuts): they are read on a thread. So are
//! folders that are not on a drive of the PC's own: a big one on a NAS takes seconds, a drive
//! that sleeps takes seconds to wake, and of a share that is gone Windows says nothing for 20 s.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use crow_win32::{
    Win,
    files::{self, Known},
};

use crate::listing::Entry;
use crate::{App, Model, PLACE_READY, RECENT_MAX, WINDOW, file_time, is_recent, is_recycle_bin};

/// A place opened is waited for that long: mostly it is there by then, and nothing flickers.
const PATIENCE: Duration = Duration::from_millis(120);

/// What was found.
#[derive(Default)]
pub struct Found {
    entries: Vec<Entry>,
    /// In the Recycle Bin: where each item (by parsing name) was deleted from.
    from: HashMap<PathBuf, String>,
    bytes: Option<u64>,
    /// In Recent: the shortcut behind each entry.
    links: HashMap<PathBuf, PathBuf>,
    /// Of a folder far away: what hears of its changes, started where it was read.
    watch: Option<files::Watch>,
}

type Read = std::io::Result<Found>;

/// The place shown, while it is read.
#[derive(Default)]
pub struct Reading {
    /// It is to be read (again).
    wanted: bool,
    /// It was just opened: what was in it is not known yet.
    new: bool,
    rx: Option<Receiver<Read>>,
    /// One came back to it, from here.
    back_from: Option<PathBuf>,
    /// What is to be selected once it is read: renamed or made while it was read again.
    pub select: Option<PathBuf>,
    /// What hears of a far folder's changes, for the window to keep.
    pub watch: Option<files::Watch>,
}

impl Reading {
    /// One that was just opened.
    pub fn opened() -> Self {
        Self {
            wanted: true,
            new: true,
            ..Default::default()
        }
    }

    /// Whether nothing is known of it yet.
    pub fn is_new(&self) -> bool {
        self.new
    }

    /// Whether it is to be read, or being read.
    pub fn is_read(&self) -> bool {
        self.wanted || self.rx.is_some()
    }

    /// One comes back to it: what was selected there will be when it is read. False when there
    /// is nothing to wait for.
    pub fn comes_back(&mut self, from: &Path) -> bool {
        if self.new {
            self.back_from = Some(from.to_path_buf());
        }
        self.new
    }
}

/// Whether places are read on threads: in the window, not where nobody waits for it (a
/// snapshot), nor in tests unless they ask for it ([`THREADS`]).
fn on_threads() -> bool {
    #[cfg(test)]
    if THREADS.with(std::cell::Cell::get) {
        return true;
    }
    WINDOW.load(Relaxed)
}

#[cfg(test)]
thread_local! {
    /// A test of a window on this thread has places read on threads, as the window does.
    pub static THREADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this is the Recycle Bin or Recent.
pub fn is_one(p: &Path) -> bool {
    is_recycle_bin(p) || is_recent(p)
}

/// Whether a folder is not on a drive of the PC's own (a network share, a stick, a drive
/// letter of a share): it is read on a thread.
pub fn is_far(p: &Path) -> bool {
    !files::is_on_fixed_drive(&p.to_string_lossy())
}

impl Model {
    /// One of them is opened.
    pub(crate) fn open_place(&mut self, dir: &Path) -> std::io::Result<Vec<Entry>> {
        if !on_threads() {
            // Nobody is there to wait for it.
            return read(dir, self.show_hidden, None).map(|f| self.know(f));
        }
        self.place = Reading::opened();
        Ok(Vec::new())
    }

    /// Whether the folder `p` is read on a thread, as a place: one far away that is no place
    /// of the shell's, no archive and not the desktop.
    pub(crate) fn reads_far(&self, p: &Path) -> bool {
        !self.desktop
            && !crate::is_virtual(p)
            && crate::archive::split(p).is_none()
            && !crate::pc::is_server(p)
            && is_far(p)
    }

    /// The one shown is to be read again; `None` when that is done by a thread.
    pub(crate) fn read_place_again(&mut self) -> Option<std::io::Result<Vec<Entry>>> {
        if !on_threads() {
            return Some(read(&self.cwd, self.show_hidden, None).map(|f| self.know(f)));
        }
        self.place.wanted = true;
        None
    }

    /// Another tab is shown, which was scrolled that far.
    pub(crate) fn come_back_later(&mut self, scroll: f32, selected: Option<&PathBuf>) {
        if self.place.comes_back(Path::new("")) {
            let place = (scroll, selected.cloned());
            self.trail.insert(self.cwd.clone(), place);
        }
    }

    fn know(&mut self, f: Found) -> Vec<Entry> {
        self.place.watch = f.watch;
        self.recycled_from = f.from;
        self.recycle_bytes = f.bytes;
        self.recent_links = f.links;
        f.entries
    }

    /// It was read.
    pub(crate) fn hear_place(&mut self) {
        let Some(rx) = &self.place.rx else { return };
        let read = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(e) => Err(std::io::Error::other(e)),
        };
        self.heard(read);
    }

    fn heard(&mut self, read: Read) {
        self.place.rx = None;
        let new = std::mem::take(&mut self.place.new);
        match read {
            Ok(f) => {
                let entries = self.know(f);
                self.relist(Ok(entries));
            }
            Err(e) if new => self.error = Some(format!("Can't open this folder: {e}")),
            // A folder far away was deleted while it was shown.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.gone = true,
            // What was read before stays.
            Err(e) => eprintln!("not read again: {e}"),
        }
        if let Some(from) = self.place.back_from.take() {
            self.come_back(&from);
        }
        // What was renamed or made meanwhile, as where the folder is read at once.
        if let Some(p) = self.place.select.take() {
            self.select_path(&p);
            // The new one being named is seen, also where a filter is typed it doesn't fit.
            let naming = self.rename.as_ref().is_some_and(|r| r.path == p);
            if self.selected.is_none() && naming && !self.query.is_empty() {
                self.query.clear();
                self.refresh_view();
                self.select_path(&p);
            }
        }
    }
}

impl App {
    /// The place that is to be shown is read on a thread. One at a time: what changed while
    /// it was read is read after that.
    pub(crate) fn read_place(&mut self, win: Win) {
        // A far folder's changes are heard of by what is started where it is read.
        let unheard = self.watching != self.model.cwd || self.watch.is_none();
        let m = &mut self.model;
        if !m.place.wanted || m.place.rx.is_some() {
            return;
        }
        m.place.wanted = false;
        let (tx, rx) = channel();
        let (dir, hidden) = (m.cwd.clone(), m.show_hidden);
        let watch = (unheard && !is_one(&dir)).then_some(win);
        let spawned = std::thread::Builder::new()
            .name("files-place".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                if tx.send(read(&dir, hidden, watch)).is_ok() {
                    win.post(PLACE_READY, 0, 0);
                }
            });
        if let Err(e) = spawned {
            return m.heard(Err(e));
        }
        if m.place.new
            && let Ok(read) = rx.recv_timeout(PATIENCE)
        {
            m.heard(read);
            return self.keep_place_watch();
        }
        m.place.rx = Some(rx);
    }

    /// What hears of a far folder's changes was started where it was read: it is kept.
    pub(crate) fn keep_place_watch(&mut self) {
        if let Some(w) = self.model.place.watch.take() {
            self.watch = Some(w);
            self.watching = self.model.cwd.clone();
        }
    }
}

/// Reads a place, or a folder far away (`watch`: and has it heard of, by that window).
fn read(dir: &Path, hidden: bool, watch: Option<Win>) -> Read {
    if is_recycle_bin(dir) {
        return recycle_bin();
    }
    if is_recent(dir) {
        return recent();
    }
    // Before it is read: what changes after that is heard of.
    let watch = watch.and_then(|w| files::Watch::start(dir, w, crate::FOLDER_CHANGED).ok());
    Ok(Found {
        entries: crate::listing::read(dir, hidden)?,
        watch,
        ..Default::default()
    })
}

/// The Recycle Bin: the original names, the deletion time as the date, and where things came
/// from.
fn recycle_bin() -> Read {
    let items = crow_win32::recycle::list().map_err(|e| std::io::Error::other(e.message()))?;
    let mut found = Found {
        bytes: crow_win32::recycle::totals().map(|(_, bytes)| bytes),
        ..Default::default()
    };
    for r in items {
        let path = PathBuf::from(&r.parsing);
        if let Some(from) = r.from {
            found.from.insert(path.clone(), from);
        }
        found.entries.push(Entry {
            name: r.name,
            path,
            is_dir: r.is_dir,
            size: r.size,
            modified: r.deleted.map(|t| t as u64),
            ..Default::default()
        });
    }
    Ok(found)
}

/// Recent files and folders: Windows' Recent shortcuts, newest first, as entries for the
/// files they point to. Shortcuts to things that are gone are left out; network targets
/// are listed without touching them (they could hang).
fn recent() -> Read {
    let dir = files::known_folder(Known::Recent)
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("Windows did not give the Recent folder"))?;
    let mut links: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)?
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by_key(|l| std::cmp::Reverse(l.0));
    let mut found = Found::default();
    for (used, lnk) in links {
        if found.entries.len() >= RECENT_MAX {
            break;
        }
        let Some(target) = files::link_target(&lnk) else {
            continue;
        };
        if found.links.contains_key(&target) {
            continue;
        }
        let network = target.to_string_lossy().starts_with("\\\\");
        let meta = if network {
            None
        } else {
            std::fs::metadata(&target).ok()
        };
        if !network && meta.is_none() {
            continue; // moved or deleted since
        }
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.to_string_lossy().into_owned());
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        found.entries.push(Entry {
            name,
            path: target.clone(),
            is_dir,
            size: meta.as_ref().filter(|m| m.is_file()).map(|m| m.len()),
            modified: file_time(used),
            ..Default::default()
        });
        found.links.insert(target, lnk);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RECENT, RECYCLE_BIN};

    fn found(names: &[&str]) -> Read {
        let entry = |n: &&str| Entry {
            name: n.to_string(),
            path: PathBuf::from(format!("C:\\x\\{n}")),
            ..Default::default()
        };
        Ok(Found {
            entries: names.iter().map(entry).collect(),
            ..Default::default()
        })
    }

    #[test]
    fn a_place_that_is_read_meanwhile() {
        let _com = crow_win32::com::init_sta().unwrap();
        let mut m = Model::new(std::env::temp_dir()).unwrap();
        m.cwd = RECENT.into();
        m.entries.clear();
        m.place = Reading::opened();
        // Coming back to it, to what was selected there.
        let gone = (40.0, Some(PathBuf::from("C:\\x\\b")));
        m.trail.insert(m.cwd.clone(), gone);
        m.come_back(Path::new("C:\\elsewhere"));
        assert!(m.selected.is_none());
        let (tx, rx) = channel();
        m.place.rx = Some(rx);
        m.hear_place();
        assert!(m.place.is_new(), "nothing was said yet");
        tx.send(found(&["a", "b", "c"])).unwrap();
        m.hear_place();
        assert!(!m.place.is_new() && m.place.rx.is_none());
        assert_eq!(m.selected_entry().map(|e| e.name.as_str()), Some("b"));
        assert_eq!(m.scroll, 40.0);
        // Read again without success: what was there stays.
        m.heard(Err(std::io::Error::other("no")));
        assert_eq!(m.entries.len(), 3);
        assert!(m.error.is_none());
        // Elsewhere, nothing is heard of it any more.
        m.open_dir(std::env::temp_dir(), true);
        assert!(m.place.rx.is_none() && !m.place.wanted);
        // One that can't be read says so; also when its thread died.
        (m.cwd, m.place) = (RECYCLE_BIN.into(), Reading::opened());
        m.place.rx = Some(channel().1);
        m.hear_place();
        assert!(m.error.is_some() && !m.place.is_new());
    }
}
